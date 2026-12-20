//! Optional LLM enrichment of chunks and their elements.
//!
//! Each `[enrichment.TARGET]` table names a `[models.NAME]` chat endpoint. The `context` target
//! writes one note per chunk that situates it in its document ([`Chunk::enrichment`]); the
//! `equations`, `figures` and `tables` targets write one description per element of their kind
//! ([`Element::description`]), which the element's point and its chunk (`element_descriptions`)
//! both use. Bibliography chunks and their elements are never enriched, and front-matter chunks get
//! no context note.
//!
//! One `POST {base_url}/chat/completions` per output (temperature 0, the model's
//! `reasoning_effort` when set, bearer key only when configured). A figure described by a `vision`
//! model carries its image crop from the result ZIP as an `image_url` content part with a data
//! URL. Every output is cached on disk as `<cache_dir>/enrichment/<sha256>.json`, keyed by target,
//! base URL, model, reasoning effort, the target's prompt version, window and prompt input (with
//! the hash of the image sent), so a re-index with unchanged chunks sends no request and a model
//! change regenerates only its targets. The chunker stays pure: sync calls [`Enricher::enrich`]
//! between chunking and embedding, and a failed request fails the attachment. At most
//! `[models.NAME].concurrency` requests are in flight per model, shared by every attachment; a
//! retry keeps its slot.
//!
//! Cache file I/O is synchronous and runs on the blocking executor. A cache entry keeps the usage
//! of the request that produced it, so a hit still tells what the output cost to make; entries
//! written without usage are not read.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{StreamExt as _, TryStreamExt as _, stream};
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::retry::{MODEL_RETRY, RetryPolicy, Verdict, retry_after_header, retrying};
use crate::semantic::mineru::chunker::{
    Block, Chunk, Element, SectionBlocks, UNIT_SEPARATOR, clip, element_range, sentences,
};
use crate::semantic::mineru::references::RefKind;
use crate::semantic::progress::{Lane, Progress, TargetId};
use crate::semantic::usage::{EnrichmentUsage, Kind, Prices, Reported, Tally};
use crate::text::safe_text;

pub(crate) mod legacy;

const CONTEXT_SYSTEM_PROMPT: &str = "You write short retrieval annotations for passages of scientific documents. \
Answer with at most three plain sentences: no preamble, no list, no Markdown and no LaTeX.";

const ELEMENT_SYSTEM_PROMPT: &str = "You describe the equations, figures and tables of scientific documents for a \
search index. Answer in plain sentences: no preamble, no list, no Markdown and no LaTeX.";

/// What to generate: a chunk's context note or the descriptions of one element kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Target {
    /// Situates each chunk in its document.
    Context,
    /// Describes each display-equation run.
    Equations,
    /// Describes each figure, from its image with a `vision` model.
    Figures,
    /// Describes each table.
    Tables,
}

impl Target {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Equations => "equations",
            Self::Figures => "figures",
            Self::Tables => "tables",
        }
    }

    /// The version of the target's prompts. Bumped whenever they change, so cached outputs and
    /// fingerprints of that target alone are invalidated.
    pub(crate) const fn prompt_version(self) -> &'static str {
        match self {
            Self::Context => "3",
            Self::Equations | Self::Figures | Self::Tables => "6",
        }
    }

    /// The target describing elements of `kind`.
    pub(crate) const fn of(kind: RefKind) -> Self {
        match kind {
            RefKind::Equation => Self::Equations,
            RefKind::Figure => Self::Figures,
            RefKind::Table => Self::Tables,
        }
    }
}

/// Resolved `[models.NAME]`: an OpenAI-compatible chat endpoint and model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatModel {
    /// The `[models.NAME]` name.
    pub(crate) name: String,
    pub(crate) base_url: Url,
    pub(crate) model: String,
    /// `model.cache_as`: the model's name in the cache key and fingerprint when set.
    pub(crate) cache_as: Option<String>,
    pub(crate) api_key_env: Option<String>,
    /// Whether the model reads images.
    pub(crate) vision: bool,
    /// Sent as `reasoning_effort` when set.
    pub(crate) reasoning_effort: Option<String>,
    /// Sent as `max_tokens`. An answer that reaches it (a model repeating itself) is dropped, its
    /// cache entry too; not a cache key or fingerprint input, since answers below it don't change.
    pub(crate) max_output_tokens: u64,
    /// Requests in flight (scheduling only; not a fingerprint input).
    pub(crate) concurrency: usize,
    pub(crate) timeout: Duration,
    /// `price` (reporting only).
    pub(crate) prices: Prices,
}

impl ChatModel {
    /// The name that identifies the model in cache keys and fingerprints: `cache_as`, else the
    /// model ID. The provider is not part of it, so the same model elsewhere shares the cache.
    pub(crate) fn cache_model(&self) -> &str {
        self.cache_as.as_deref().unwrap_or(&self.model)
    }
}

/// Resolved `[enrichment.TARGET]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetConfig {
    pub(crate) model: ChatModel,
    /// Characters of the surrounding section text sent with the region or element.
    pub(crate) window_chars: usize,
    /// Characters of section text one context note covers; unused by element targets.
    pub(crate) region_chars: usize,
}

impl TargetConfig {
    /// Whether the target sends images: figures to a vision model.
    fn sends_images(&self, target: Target) -> bool {
        target == Target::Figures && self.model.vision
    }
}

/// Resolved `[enrichment.*]`: the enabled targets, at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrichmentConfig {
    pub(crate) targets: BTreeMap<Target, TargetConfig>,
}

impl EnrichmentConfig {
    /// The part of the attachment fingerprint that depends on enrichment: per enabled target its
    /// model's cache name, reasoning effort, window, prompt version and, for figures, whether the
    /// image is sent.
    pub(crate) fn fingerprint_value(&self) -> Value {
        let targets: serde_json::Map<String, Value> = self
            .targets
            .iter()
            .map(|(target, config)| {
                let mut value = json!({
                    "model": config.model.cache_model(),
                    "prompt_version": target.prompt_version(),
                    "window_chars": config.window_chars,
                });
                if let Some(effort) = &config.model.reasoning_effort {
                    value["reasoning_effort"] = json!(effort);
                }
                if *target == Target::Context {
                    value["region_chars"] = json!(config.region_chars);
                }
                if *target == Target::Figures {
                    value["image"] = json!(config.sends_images(*target));
                }
                (target.as_str().to_owned(), value)
            })
            .collect();
        Value::Object(targets)
    }

    /// The distinct models the targets use, by `[models.NAME]` name.
    pub(crate) fn models(&self) -> BTreeMap<&str, &ChatModel> {
        self.targets.values().map(|config| (config.model.name.as_str(), &config.model)).collect()
    }

    /// Whether a target needs the attachment's images.
    pub(crate) fn needs_images(&self) -> bool {
        self.targets.iter().any(|(target, config)| config.sends_images(*target))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EnrichError {
    #[error("enrichment request failed: {0}")]
    Transport(String),
    #[error("enrichment endpoint returned HTTP {status}: {body}")]
    Status {
        status: u16,
        body: String,
        /// The response's `Retry-After`.
        retry_after: Option<Duration>,
    },
    #[error("enrichment response is invalid: {0}")]
    Response(String),
    #[error("enrichment cache task failed: {0}")]
    Task(String),
    /// A cache-only call missed the cache; no request was sent.
    #[error("enrichment outputs are not cached")]
    Deferred,
}

/// Requests and cache hits of one [`Enricher::enrich`] call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnrichStats {
    pub(crate) requests: usize,
    pub(crate) cache_hits: usize,
}

/// What [`Enricher::enrich`] did: its counts, what each chunk's enrichment cost to make by target
/// (from the request or the cache entry; a chunk's element descriptions count for it), and what
/// its requests spent by target.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Enriched {
    pub(crate) stats: EnrichStats,
    /// Aligned with the chunks; empty for a chunk without outputs.
    pub(crate) usage: Vec<BTreeMap<Target, EnrichmentUsage>>,
    pub(crate) spent: BTreeMap<Target, Tally>,
    /// What lost its output to `max_output_tokens`: `context note of chunk N` or the element's
    /// heading.
    pub(crate) dropped: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Enricher {
    config: EnrichmentConfig,
    /// One client per model, by `[models.NAME]` name.
    clients: BTreeMap<String, ChatClient>,
    cache: EnrichmentCache,
}

/// One chat model's HTTP client and its request limit, shared by every attachment.
#[derive(Debug)]
struct ChatClient {
    http: reqwest::Client,
    endpoint: String,
    model: ChatModel,
    api_key: Option<SecretString>,
    retry: RetryPolicy,
    requests: Semaphore,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    content: Option<String>,
}

/// One output to produce: a chunk's context note, or a description of element `element` of chunk
/// `chunk`.
#[derive(Debug, Clone, Copy)]
enum Item {
    /// An index into the paper's context regions.
    Region(usize),
    Element {
        chunk: usize,
        element: usize,
        target: Target,
    },
}

impl Item {
    const fn target(self) -> Target {
        match self {
            Self::Region(_) => Target::Context,
            Self::Element {
                target,
                ..
            } => target,
        }
    }
}

/// An image sent with a prompt: its bytes (hashed into the cache key) and its data URL.
#[derive(Debug, Clone)]
struct Image<'a> {
    bytes: &'a [u8],
    url: String,
}

impl Enricher {
    /// One client per model the targets use; `api_keys` holds the resolved keys by model name.
    pub(crate) fn new(
        config: &EnrichmentConfig,
        api_keys: &BTreeMap<String, SecretString>,
        cache_dir: &Path,
    ) -> Result<Self, EnrichError> {
        let clients = config
            .models()
            .into_values()
            .map(|model| {
                let http = reqwest::Client::builder()
                    .timeout(model.timeout)
                    .build()
                    .map_err(|error| EnrichError::Transport(error.without_url().to_string()))?;
                let client = ChatClient {
                    http,
                    endpoint: format!("{}/chat/completions", model.base_url.as_str().trim_end_matches('/')),
                    model: model.clone(),
                    api_key: api_keys.get(&model.name).cloned(),
                    retry: MODEL_RETRY,
                    requests: Semaphore::new(model.concurrency.max(1)),
                };
                Ok((model.name.clone(), client))
            })
            .collect::<Result<_, EnrichError>>()?;
        Ok(Self {
            config: config.clone(),
            clients,
            cache: EnrichmentCache::new(cache_dir),
        })
    }

    /// Requests in flight per attachment: the models' limits together.
    fn in_flight(&self) -> usize {
        self.clients.values().map(|client| client.model.concurrency.max(1)).sum()
    }

    /// Sets `enrichment` on every chunk outside the bibliography and the front matter with the
    /// `context` target and `description` on every element of a non-bibliography chunk whose kind
    /// has a target.
    /// `images` holds the result ZIP's images by entry name; a figure whose image is missing is
    /// described from its caption. Requests run concurrently within each model's shared limit.
    /// `progress` sees one [`Lane::Enrich`] unit per output: [`Progress::working`] and
    /// [`Progress::advance`] around a request, [`Progress::reused`] for a cache hit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn enrich(
        &self,
        title: &str,
        chunks: &mut [Chunk],
        sections: &[SectionBlocks],
        images: &BTreeMap<String, Vec<u8>>,
        id: TargetId,
        progress: &dyn Progress,
        cache_only: bool,
    ) -> Result<Enriched, EnrichError> {
        let (regions, requests) = self.config.requests(title, chunks, sections, images);
        progress.queued(id, Lane::Enrich, requests.len() as u64);
        // `Some` when the output was requested: what the request reported; and whether the answer
        // reached `max_output_tokens`.
        let results: Vec<(Item, Cached, Option<Reported>, bool)> = stream::iter(requests)
            .map(|request| async move {
                let target = request.item.target();
                let config = self
                    .config
                    .targets
                    .get(&target)
                    .ok_or_else(|| EnrichError::Task(format!("target {} is not configured", target.as_str())))?;
                let client = self
                    .clients
                    .get(&config.model.name)
                    .ok_or_else(|| EnrichError::Task(format!("model {:?} has no client", config.model.name)))?;
                let Request {
                    item,
                    input,
                    image,
                    key,
                } = request;
                let (cached, reported) = match self.cache.get(&key).await? {
                    Some(cached) => {
                        progress.reused(id, Lane::Enrich, 1);
                        (cached, None)
                    }
                    None if cache_only => return Err(EnrichError::Deferred),
                    None => {
                        let (output, reported, cut) = client
                            .complete(target, &input, image.as_ref(), &|| progress.working(id, Lane::Enrich, 1))
                            .await?;
                        let cached = Cached {
                            output,
                            usage: EnrichmentUsage::of(&reported),
                            cut,
                            migrated: false,
                        };
                        self.cache.put(&key, &cached).await?;
                        progress.advance(id, Lane::Enrich, 1);
                        (cached, Some(reported))
                    }
                };
                let runaway = config.runaway(&cached);
                Ok::<_, EnrichError>((item, cached, reported, runaway))
            })
            .buffered(self.in_flight())
            .try_collect()
            .await?;
        let mut enriched = Enriched {
            usage: vec![BTreeMap::new(); chunks.len()],
            ..Enriched::default()
        };
        for (item, cached, reported, runaway) in results {
            let target = item.target();
            match reported {
                Some(reported) => {
                    enriched.stats.requests += 1;
                    enriched.spent.entry(target).or_default().add(&Tally::of(Kind::Enrichment, &reported));
                }
                None => enriched.stats.cache_hits += 1,
            }
            let owner = apply(chunks, &regions, item, &cached.output, runaway, &mut enriched.dropped);
            // An answer is one request, also one cached before requests were counted.
            let usage = EnrichmentUsage {
                requests: 1,
                ..cached.usage
            };
            enriched.usage[owner].entry(target).and_modify(|summed| *summed = summed.plus(&usage)).or_insert(usage);
        }
        Ok(enriched)
    }
}

/// One enrichment request of a paper: what it describes, its prompt and image, and its cache key.
struct Request<'a> {
    item: Item,
    input: String,
    image: Option<Image<'a>>,
    key: String,
}

impl EnrichmentConfig {
    /// A paper's context regions and its requests: one per region, then one per element of an
    /// enabled target outside bibliography chunks.
    fn requests<'a>(
        &self,
        title: &str,
        chunks: &[Chunk],
        sections: &[SectionBlocks],
        images: &'a BTreeMap<String, Vec<u8>>,
    ) -> (Vec<Region>, Vec<Request<'a>>) {
        let regions = match self.targets.get(&Target::Context) {
            Some(config) => regions(chunks, sections, config.region_chars),
            None => Vec::new(),
        };
        let mut requests = Vec::new();
        if let Some(config) = self.targets.get(&Target::Context) {
            for (index, region) in regions.iter().enumerate() {
                let input = region_prompt(title, sections, region, config.window_chars);
                requests.push(Request {
                    item: Item::Region(index),
                    key: cache_key(Target::Context, config, &input, None),
                    input,
                    image: None,
                });
            }
        }
        for (index, chunk) in chunks.iter().enumerate().filter(|(_, chunk)| !chunk.bibliography) {
            for (position, element) in chunk.elements.iter().enumerate() {
                let target = Target::of(element.kind);
                let Some(config) = self.targets.get(&target) else {
                    continue;
                };
                let image = config.sends_images(target).then(|| image_of(element, images)).flatten();
                let input =
                    element_prompt(title, chunks, sections, index, position, config.window_chars, image.is_some());
                requests.push(Request {
                    item: Item::Element {
                        chunk: index,
                        element: position,
                        target,
                    },
                    key: cache_key(target, config, &input, image.as_ref()),
                    input,
                    image,
                });
            }
        }
        (regions, requests)
    }
}

impl TargetConfig {
    /// Whether an answer reached `max_output_tokens`: such answers are dropped, not used.
    fn runaway(&self, cached: &Cached) -> bool {
        cached.cut || cached.usage.output_tokens.is_some_and(|tokens| tokens >= self.model.max_output_tokens)
    }
}

/// Puts an answer where it belongs: a region's note on the chunks that take it, a description on
/// its element; a `runaway` answer is named in `dropped` instead. Returns the chunk its usage is
/// recorded on, so each request counts once.
fn apply(
    chunks: &mut [Chunk],
    regions: &[Region],
    item: Item,
    output: &str,
    runaway: bool,
    dropped: &mut Vec<String>,
) -> usize {
    match item {
        Item::Region(region) => {
            let owner = regions[region].owner.unwrap_or_default();
            if runaway {
                dropped.push(format!("context note of chunk {owner}"));
            } else {
                for &chunk in &regions[region].chunks {
                    chunks[chunk].enrichment = Some(output.to_owned());
                }
            }
            owner
        }
        Item::Element {
            chunk,
            element,
            ..
        } => {
            if let Some(element) = chunks[chunk].elements.get_mut(element) {
                if runaway {
                    dropped.push(element.heading());
                } else {
                    element.description = Some(output.to_owned());
                }
            }
            chunk
        }
    }
}

/// Fills `chunks` with the cached answers to their enrichment requests, sending none, and counts
/// per target the requests without an answer. Blocking file reads.
pub(crate) fn fill_from_cache(
    config: &EnrichmentConfig,
    cache_dir: &Path,
    title: &str,
    chunks: &mut [Chunk],
    sections: &[SectionBlocks],
    images: &BTreeMap<String, Vec<u8>>,
) -> BTreeMap<Target, usize> {
    let cache = EnrichmentCache::new(cache_dir);
    let (regions, requests) = config.requests(title, chunks, sections, images);
    let mut missing: BTreeMap<Target, usize> = BTreeMap::new();
    for request in requests {
        let target = request.item.target();
        let count = missing.entry(target).or_default();
        match (cache.read(&request.key), config.targets.get(&target)) {
            (Some(cached), Some(config)) => {
                apply(chunks, &regions, request.item, &cached.output, config.runaway(&cached), &mut Vec::new());
            }
            _ => *count += 1,
        }
    }
    missing
}

/// The cache key of one output. Field order is the canonical JSON order (alphabetical); the
/// optional fields are absent when unset.
fn cache_key(target: Target, config: &TargetConfig, input: &str, image: Option<&Image<'_>>) -> String {
    keyed(target, target.prompt_version(), config, input, image)
}

/// [`cache_key`] with an explicit prompt version, so the migration can key the old prompts.
fn keyed(target: Target, version: &str, config: &TargetConfig, input: &str, image: Option<&Image<'_>>) -> String {
    let mut canonical = json!({
        "input": input,
        "model": config.model.cache_model(),
        "prompt_version": version,
        "target": target.as_str(),
        "window_chars": config.window_chars,
    });
    if let Some(image) = image {
        canonical["image"] = json!(hex::encode(Sha256::digest(image.bytes)));
    }
    if let Some(effort) = &config.model.reasoning_effort {
        canonical["reasoning_effort"] = json!(effort);
    }
    hex::encode(Sha256::digest(canonical.to_string().as_bytes()))
}

/// The image of a figure or table, when the result ZIP holds it in a format chat endpoints read.
fn image_of<'a>(element: &Element, images: &'a BTreeMap<String, Vec<u8>>) -> Option<Image<'a>> {
    let name = element.image.as_deref()?;
    let bytes = images.get(name)?;
    Some(Image {
        bytes,
        url: crate::semantic::cache::image_data_url(name, bytes)?,
    })
}

impl ChatClient {
    /// One chat completion, retried like embedding requests on transport errors, 429 and 5xx,
    /// inside one slot of the model's request limit; `sent` is called once the slot is taken.
    async fn complete(
        &self,
        target: Target,
        input: &str,
        image: Option<&Image<'_>>,
        sent: &(dyn Fn() + Sync),
    ) -> Result<(String, Reported, bool), EnrichError> {
        let _slot = self
            .requests
            .acquire()
            .await
            .map_err(|error| EnrichError::Transport(format!("request limit closed: {error}")))?;
        sent();
        let body = self.body(target, input, image);
        retrying(&self.retry, || self.request(&body), verdict).await
    }

    fn body(&self, target: Target, input: &str, image: Option<&Image<'_>>) -> Value {
        let system = match target {
            Target::Context => CONTEXT_SYSTEM_PROMPT,
            Target::Equations | Target::Figures | Target::Tables => ELEMENT_SYSTEM_PROMPT,
        };
        let user = match image {
            None => json!(input),
            Some(image) => json!([
                {"type": "text", "text": input},
                {"type": "image_url", "image_url": {"url": image.url}},
            ]),
        };
        let mut body = json!({
            "model": self.model.model,
            "temperature": 0,
            "max_tokens": self.model.max_output_tokens,
            "stream": false,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
        });
        if let Some(effort) = &self.model.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }
        body
    }

    fn transport_error(&self, error: reqwest::Error) -> EnrichError {
        if error.is_timeout() {
            EnrichError::Transport(format!(
                "no answer within {} s; raise `[models.{}].timeout_seconds` or use a faster model",
                self.model.timeout.as_secs(),
                self.model.name
            ))
        } else {
            EnrichError::Transport(error.without_url().to_string())
        }
    }

    /// One request: the cleaned answer, what it reported, and whether it stopped at `max_tokens`
    /// (then possibly without text).
    async fn request(&self, body: &Value) -> Result<(String, Reported, bool), EnrichError> {
        let mut request = self.http.post(&self.endpoint).json(body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.expose_secret());
        }
        let response = request.send().await.map_err(|error| self.transport_error(error))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after_header(response.headers());
            let text = response.text().await.unwrap_or_default();
            return Err(EnrichError::Status {
                status: status.as_u16(),
                body: safe_text(&text.chars().take(200).collect::<String>()),
                retry_after,
            });
        }
        let value: Value = response.json().await.map_err(|error| {
            if error.is_timeout() {
                self.transport_error(error)
            } else {
                EnrichError::Response(error.without_url().to_string())
            }
        })?;
        let reported = Reported::chat(&value);
        let parsed: ChatResponse =
            serde_json::from_value(value).map_err(|error| EnrichError::Response(error.to_string()))?;
        let choice = parsed.choices.into_iter().next();
        let cut = choice.as_ref().and_then(|choice| choice.finish_reason.as_deref()) == Some("length");
        let content = choice.and_then(|choice| choice.message.content).unwrap_or_default();
        let cleaned = clean_output(&content);
        if cleaned.is_empty() && !cut {
            return Err(EnrichError::Response("the model returned no text".into()));
        }
        Ok((cleaned, reported, cut))
    }
}

fn verdict(error: &EnrichError) -> Verdict {
    match error {
        EnrichError::Transport(_) => Verdict::Retry(None),
        EnrichError::Status {
            status,
            retry_after,
            ..
        } if *status == reqwest::StatusCode::TOO_MANY_REQUESTS.as_u16() || *status >= 500 => {
            Verdict::Retry(*retry_after)
        }
        EnrichError::Status {
            ..
        }
        | EnrichError::Response(_)
        | EnrichError::Task(_)
        | EnrichError::Deferred => Verdict::Final,
    }
}

/// Removes `<think>…</think>` reasoning (also an unterminated block or a lone closing tag) and
/// collapses whitespace.
fn clean_output(raw: &str) -> String {
    const OPEN: &str = "<think>";
    const CLOSE: &str = "</think>";
    let mut kept = String::new();
    let mut rest = raw;
    loop {
        let Some(start) = rest.find(OPEN) else {
            kept.push_str(rest);
            break;
        };
        kept.push_str(&rest[..start]);
        let after = &rest[start + OPEN.len()..];
        match after.find(CLOSE) {
            Some(end) => rest = &after[end + CLOSE.len()..],
            None => break,
        }
    }
    let answer = kept.rsplit(CLOSE).next().unwrap_or_default();
    answer.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The contiguous `pieces` around piece `focus.0` (at its byte `focus.1`), joined by `separator`,
/// within `limit` characters: they grow on both sides while the next piece fits. A focus piece
/// longer than the limit is cut the same way into its lines, else its sentences, else at words.
fn window_around(pieces: &[&str], separator: &str, focus: (usize, usize), limit: usize) -> String {
    let length = |piece: &str| piece.chars().count();
    let joined = pieces.join(separator);
    if length(&joined) <= limit {
        return joined;
    }
    let (index, byte) = focus;
    let Some(piece) = pieces.get(index) else {
        return String::new();
    };
    if length(piece) > limit {
        let (finer, separator): (Vec<&str>, &str) = if piece.contains('\n') {
            (piece.split('\n').collect(), "\n")
        } else {
            (sentences(piece), "")
        };
        if finer.len() < 2 {
            return clip(piece, byte, limit);
        }
        let mut start = 0;
        let mut at = (finer.len() - 1, 0);
        for (position, part) in finer.iter().enumerate() {
            if byte <= start + part.len() {
                at = (position, byte - start);
                break;
            }
            start += part.len() + separator.len();
        }
        return window_around(&finer, separator, at, limit).trim().to_owned();
    }
    let gap = length(separator);
    let (mut low, mut high, mut used) = (index, index, length(piece));
    loop {
        let fits = |piece: &str| Some(length(piece) + gap).filter(|size| used + size <= limit);
        let before = low.checked_sub(1).and_then(|previous| fits(pieces[previous]));
        let after = pieces.get(high + 1).and_then(|next| fits(next));
        match (before, after) {
            (Some(size), Some(_)) if index - low <= high - index => {
                low -= 1;
                used += size;
            }
            (Some(size), None) => {
                low -= 1;
                used += size;
            }
            (_, Some(size)) => {
                high += 1;
                used += size;
            }
            (None, None) => break,
        }
    }
    pieces[low..=high].join(separator)
}

/// The title and section lines that start every prompt.
fn prompt_head(title: &str, path: &[String]) -> String {
    let mut prompt = format!("Document title: {}\n", title.trim());
    if !path.is_empty() {
        prompt.push_str(&format!("Section: {}\n", path.join(" > ")));
    }
    prompt
}

/// `texts` (a section's blocks, or chunks) split into paragraphs, at most `window_chars`
/// characters around `focus` (a text and a byte of it). The window is cut between paragraphs, and
/// inside the paragraph at the focus only between lines (table rows) or sentences, so it never
/// ends inside a row or a sentence; only a single line or sentence longer than the window is cut at
/// words.
fn text_window(texts: &[Cow<'_, str>], focus: (usize, usize), window_chars: usize) -> String {
    let mut paragraphs: Vec<&str> = Vec::new();
    let mut at = (0, 0);
    for (index, text) in texts.iter().enumerate() {
        let mut start = 0;
        for paragraph in text.split(UNIT_SEPARATOR) {
            // The last paragraph starting at or before the focus holds it.
            if index == focus.0 && start <= focus.1 {
                at = (paragraphs.len(), (focus.1 - start).min(paragraph.len()));
            }
            paragraphs.push(paragraph);
            start += paragraph.len() + UNIT_SEPARATOR.len();
        }
    }
    window_around(&paragraphs, UNIT_SEPARATOR, at, window_chars)
}

/// The block and byte holding character `offset` of `blocks` joined by [`UNIT_SEPARATOR`].
fn block_at(blocks: &[&str], offset: usize) -> (usize, usize) {
    let separator = UNIT_SEPARATOR.chars().count();
    let mut left = offset;
    for (index, block) in blocks.iter().enumerate() {
        let chars = block.chars().count();
        if left < chars || index + 1 == blocks.len() {
            return (index, block.char_indices().nth(left).map_or(block.len(), |(byte, _)| byte));
        }
        left = left.saturating_sub(chars + separator);
    }
    (0, 0)
}

/// One context region: a run of a section's blocks, the chunks that take its note, and the chunk
/// its request's usage is recorded on (the first that takes it, else the first overlapping it).
#[derive(Debug, Clone, PartialEq)]
struct Region {
    section: usize,
    blocks: Range<usize>,
    chunks: Vec<usize>,
    owner: Option<usize>,
}

/// The fewest near-equal runs of `blocks` of at most `limit` characters, cut at block boundaries;
/// a block longer than `limit` may make a run longer.
fn region_ranges(blocks: &[Block], limit: usize) -> Vec<Range<usize>> {
    let separator = UNIT_SEPARATOR.chars().count();
    // The character offset where each block starts.
    let mut starts = Vec::with_capacity(blocks.len());
    let mut total = 0;
    for block in blocks {
        starts.push(total);
        total += block.text.chars().count() + separator;
    }
    let total = total.saturating_sub(separator);
    let parts = total.div_ceil(limit.max(1)).max(1);
    let mut cuts = vec![0];
    for part in 1..parts {
        let target = total * part / parts;
        let nearest = (1..blocks.len()).min_by_key(|index| starts[*index].abs_diff(target));
        if let Some(cut) = nearest
            && cut > *cuts.last().unwrap_or(&0)
        {
            cuts.push(cut);
        }
    }
    cuts.push(blocks.len());
    cuts.windows(2).map(|pair| pair[0]..pair[1]).filter(|range| !range.is_empty()).collect()
}

/// The context regions of a paper: each section outside the bibliography and the front matter cut
/// by [`region_ranges`]; every chunk outside them takes the region holding most of its characters,
/// the earlier one on a tie. A region no chunk takes is kept, so the requests never depend on the
/// chunk sizes.
fn regions(chunks: &[Chunk], sections: &[SectionBlocks], limit: usize) -> Vec<Region> {
    let mut regions: Vec<Region> = Vec::new();
    let mut first = Vec::with_capacity(sections.len());
    for (index, section) in sections.iter().enumerate() {
        first.push(regions.len());
        if section.bibliography || section.front_matter {
            continue;
        }
        regions.extend(region_ranges(&section.blocks, limit).into_iter().map(|blocks| Region {
            section: index,
            blocks,
            chunks: Vec::new(),
            owner: None,
        }));
    }
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.bibliography || chunk.front_matter {
            continue;
        }
        let Some(section) = sections.get(chunk.section) else {
            continue;
        };
        let start = first[chunk.section];
        let own = regions[start..].iter().take_while(|region| region.section == chunk.section).count();
        let mut chars = vec![0usize; own];
        for unit in &chunk.units {
            let block = section.blocks.iter().position(|block| block.id == unit.origin);
            let region = block
                .and_then(|block| regions[start..start + own].iter().position(|region| region.blocks.contains(&block)));
            if let Some(region) = region {
                chars[region] += unit.parts.iter().map(|part| part.text.chars().count()).sum::<usize>();
                regions[start + region].owner.get_or_insert(index);
            }
        }
        let best =
            chars.iter().enumerate().filter(|(_, count)| **count > 0).max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(&a.0)));
        if let Some((region, _)) = best {
            let region = &mut regions[start + region];
            if region.chunks.is_empty() {
                region.owner = Some(index);
            }
            region.chunks.push(index);
        }
    }
    regions.retain(|region| region.owner.is_some());
    regions
}

/// The user message for the context note of `region`: the title, the section, the section text
/// around the region and the region itself. It is also the cache input.
fn region_prompt(title: &str, sections: &[SectionBlocks], region: &Region, window_chars: usize) -> String {
    let section = &sections[region.section];
    let blocks: Vec<&str> = section.blocks.iter().map(|block| block.text.as_str()).collect();
    let passage = blocks[region.blocks.clone()].join(UNIT_SEPARATOR);
    let (block, byte) = block_at(&blocks[region.blocks.clone()], passage.chars().count() / 2);
    let texts: Vec<Cow<'_, str>> = blocks.iter().map(|text| Cow::Borrowed(*text)).collect();
    let window = text_window(&texts, (region.blocks.start + block, byte), window_chars);
    let mut prompt = prompt_head(title, &section.path);
    prompt.push_str(&format!("\n<section>\n{window}\n</section>\n"));
    prompt.push_str(&format!("\n<passage>\n{passage}\n</passage>\n\n"));
    prompt.push_str(
        "Write one or two plain sentences that situate the passage within the document, so that a search for \
         its topic finds it. Do not restate the passage.",
    );
    prompt
}

/// `text` with `element` and each of `floats` (figures and tables) that stands in it replaced by its
/// heading in brackets (`[Table 2]`); a piece of a split table becomes the marker alone. The byte
/// where `element`'s marker starts, when it is there.
fn with_markers(text: &str, floats: &[&Element], element: &Element) -> (String, Option<usize>) {
    let mut marked = text.to_owned();
    let mut own = None;
    for other in std::iter::once(element).chain(floats.iter().copied().filter(|other| *other != element)) {
        let range = element_range(&marked, other).or_else(|| {
            (other.kind == RefKind::Table && !other.anchor.is_empty() && marked.starts_with(&other.anchor))
                .then_some(0..marked.len())
        });
        if let Some(range) = range {
            if other == element {
                own = Some(range.start);
            }
            marked.replace_range(range, &format!("[{}]", other.heading()));
        }
    }
    (marked, own)
}

/// The user message describing element `element` of chunk `index`: the title, the section, the
/// section text around the element, where it and every other figure and table are marked
/// (`[Equation (3)]`, `[Table 2]`), the sentences that mention it elsewhere, the element and the
/// instruction for its kind (D9). It is also the cache input. The section text is its blocks, so
/// chunk sizes do not change it.
fn element_prompt(
    title: &str,
    chunks: &[Chunk],
    sections: &[SectionBlocks],
    index: usize,
    element: usize,
    window_chars: usize,
    image: bool,
) -> String {
    let chunk = &chunks[index];
    let (Some(element), Some(section)) = (chunk.elements.get(element), sections.get(chunk.section)) else {
        return String::new();
    };
    let floats: Vec<&Element> = chunks
        .iter()
        .filter(|other| other.section == chunk.section)
        .flat_map(|other| &other.elements)
        .filter(|other| other.kind != RefKind::Equation)
        .collect();
    let marked: Vec<(String, Option<usize>)> =
        section.blocks.iter().map(|block| with_markers(&block.text, &floats, element)).collect();
    let focus = marked
        .iter()
        .enumerate()
        .find_map(|(index, (_, own))| Some((index, (*own)?)))
        .or_else(|| {
            // Unmarked (an inline equation): the middle of its block.
            let index = section.blocks.iter().position(|block| block.id == element.block)?;
            let text = section.blocks[index].text.as_str();
            Some((index, block_at(&[text], text.chars().count() / 2).1))
        })
        .unwrap_or((0, 0));
    let texts: Vec<Cow<'_, str>> = marked.into_iter().map(|(text, _)| Cow::Owned(text)).collect();
    let window = text_window(&texts, focus, window_chars);
    element_prompt_body(prompt_head(title, &section.path), element, &window, image)
}

/// An element prompt after its head: the element, its context window, its mentions outside the
/// window, its content and the instruction for its kind.
fn element_prompt_body(mut prompt: String, element: &Element, window: &str, image: bool) -> String {
    prompt.push_str(&format!("Element: {}\n", element.heading()));
    prompt.push_str(&format!("\n<context>\n{window}\n</context>\n"));
    let mentions: Vec<&str> =
        element.mentions.iter().map(String::as_str).filter(|mention| !window.contains(mention)).collect();
    if !mentions.is_empty() {
        prompt.push_str(&format!("\n<mentions>\n{}\n</mentions>\n", mentions.join("\n\n")));
    }
    let tag = match element.kind {
        RefKind::Equation => "latex",
        RefKind::Figure => "caption",
        RefKind::Table => "table",
    };
    prompt.push_str(&format!("\n<{tag}>\n{}\n</{tag}>\n\n", element.content));
    prompt.push_str(match (element.kind, image) {
        (RefKind::Equation, _) => {
            "State in plain sentences what these equations express: the quantity each one defines, computes or \
             constrains and what it depends on, and what each symbol means, as the context defines it. Write \
             formulas in words, without LaTeX. At most four sentences."
        }
        (RefKind::Figure, true) => {
            "The figure's image is attached. Describe it for someone searching for it: what kind of chart or \
             picture it is; for a chart, its axes and units, the key values and trends; and the questions the \
             figure answers. Take names and units from the caption and the context. At most four sentences."
        }
        (RefKind::Figure, false) => {
            "Describe the figure from its caption and the context for someone searching for it: what kind of \
             chart or picture it is, what it shows against what, its main result, and the questions it \
             answers. At most three sentences."
        }
        (RefKind::Table, _) => {
            "Say what the table compares: what its rows and columns are, the quantities it reports, and its \
             main finding. At most three sentences."
        }
    });
    prompt
}

/// The number and total size of the cached enrichment outputs below `cache_dir`. Reads only.
pub(crate) fn cache_usage(cache_dir: &Path) -> std::io::Result<crate::semantic::cache::Usage> {
    crate::semantic::cache::directory_usage(&EnrichmentCache::new(cache_dir).dir, "json")
}

/// One cache entry: `{"output": ..., "usage": {...}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Cached {
    output: String,
    /// Required: entries written before usage was recorded are misses.
    usage: EnrichmentUsage,
    /// Whether the answer stopped at `max_tokens`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cut: bool,
    /// Whether `laboro index migrate` copied it from a chunk's note to a region's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    migrated: bool,
}

/// Disk cache of enrichment outputs, one JSON file per key.
#[derive(Debug, Clone)]
struct EnrichmentCache {
    dir: PathBuf,
}

impl EnrichmentCache {
    fn new(cache_dir: &Path) -> Self {
        Self {
            dir: cache_dir.join("enrichment"),
        }
    }

    fn path_for(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// The cached output and its usage; a missing, unreadable or usage-less entry is a miss.
    async fn get(&self, key: &str) -> Result<Option<Cached>, EnrichError> {
        let cache = self.clone();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || cache.read(&key))
            .await
            .map_err(|error| EnrichError::Task(error.to_string()))
    }

    /// [`Self::get`], blocking.
    fn read(&self, key: &str) -> Option<Cached> {
        let bytes = std::fs::read(self.path_for(key)).ok()?;
        serde_json::from_slice::<Cached>(&bytes).ok().filter(|cached| cached.cut || !cached.output.is_empty())
    }

    /// Publishes an output atomically (temporary file, then rename). The cache only saves work, so
    /// a failed write is logged, not an error.
    async fn put(&self, key: &str, cached: &Cached) -> Result<(), EnrichError> {
        let cache = self.clone();
        let key = key.to_owned();
        let body = serde_json::to_string(cached).map_err(|error| EnrichError::Task(error.to_string()))?;
        tokio::task::spawn_blocking(move || {
            if let Err(error) = cache.write(&key, body.as_bytes()) {
                tracing::warn!(%error, "enrichment output could not be cached");
            }
        })
        .await
        .map_err(|error| EnrichError::Task(error.to_string()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> std::io::Result<()> {
        crate::atomic_file::write(&self.dir, &format!("{key}.json"), bytes)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use httpmock::prelude::*;

    use super::*;
    use crate::semantic::progress::NoProgress;

    fn chunk(text: &str, types: &[&str], path: &[&str]) -> Chunk {
        Chunk {
            text: text.to_owned(),
            heading_path: path.iter().map(|item| (*item).to_owned()).collect(),
            pages: vec![1],
            block_types: types.iter().map(|item| (*item).to_owned()).collect(),
            boxes: Vec::new(),
            images: Vec::new(),
            ordinal: 0,
            section: 0,
            bibliography: false,
            front_matter: false,
            references: Vec::new(),
            enrichment: None,
            units: Vec::new(),
            elements: Vec::new(),
        }
    }

    fn element(kind: RefKind, content: &str) -> Element {
        Element {
            kind,
            labels: Vec::new(),
            content: content.into(),
            anchor: content.into(),
            preceding: String::new(),
            image: None,
            page: 1,
            bbox: None,
            ordinal: 0,
            block: 0,
            chunk_ordinal: 0,
            mentions: Vec::new(),
            description: None,
        }
    }

    /// Sections of `chunks`: contiguous chunks sharing a heading path form one, each chunk one block
    /// of its text (its id the chunk's index).
    fn sections_of(chunks: &mut [Chunk]) -> Vec<SectionBlocks> {
        use crate::semantic::mineru::chunker::{ChunkPart, ChunkUnit};
        let mut sections: Vec<SectionBlocks> = Vec::new();
        for (index, chunk) in chunks.iter_mut().enumerate() {
            if sections.last().is_none_or(|section| section.path != chunk.heading_path) {
                sections.push(SectionBlocks {
                    path: chunk.heading_path.clone(),
                    bibliography: chunk.bibliography,
                    front_matter: chunk.front_matter,
                    blocks: Vec::new(),
                });
            }
            chunk.section = sections.len() - 1;
            chunk.units = vec![ChunkUnit {
                sep: UNIT_SEPARATOR,
                parts: vec![ChunkPart {
                    block_type: "text".into(),
                    text: chunk.text.clone(),
                }],
                origin: index,
            }];
            for element in &mut chunk.elements {
                element.block = index;
            }
            if let Some(section) = sections.last_mut() {
                section.blocks.push(Block {
                    id: index,
                    text: chunk.text.clone(),
                    bibliography: chunk.bibliography,
                });
            }
        }
        sections
    }

    impl Enricher {
        /// [`Enricher::enrich`] with [`sections_of`] the chunks.
        async fn enrich_chunks(
            &self,
            title: &str,
            chunks: &mut [Chunk],
            images: &BTreeMap<String, Vec<u8>>,
            id: TargetId,
            progress: &dyn Progress,
        ) -> Result<Enriched, EnrichError> {
            let sections = sections_of(chunks);
            self.enrich(title, chunks, &sections, images, id, progress, false).await
        }
    }

    fn texts<'a>(texts: &[&'a str]) -> Vec<Cow<'a, str>> {
        texts.iter().map(|text| Cow::Borrowed(*text)).collect()
    }

    pub(super) fn model(server: &MockServer, name: &str) -> ChatModel {
        ChatModel {
            name: name.into(),
            base_url: Url::parse(&server.url(format!("/{name}/v1/"))).expect("url"),
            model: "gemma".into(),
            cache_as: None,
            api_key_env: None,
            vision: false,
            reasoning_effort: None,
            max_output_tokens: 4096,
            concurrency: 4,
            timeout: Duration::from_secs(5),
            prices: Prices::default(),
        }
    }

    fn config_with(targets: &[(Target, &ChatModel)]) -> EnrichmentConfig {
        EnrichmentConfig {
            targets: targets
                .iter()
                .map(|(target, model)| {
                    let window_chars = if *target == Target::Context {
                        6000
                    } else {
                        1500
                    };
                    (
                        *target,
                        TargetConfig {
                            model: (*model).clone(),
                            window_chars,
                            region_chars: 3200,
                        },
                    )
                })
                .collect(),
        }
    }

    pub(super) fn config(server: &MockServer, targets: &[Target]) -> EnrichmentConfig {
        let local = model(server, "local");
        config_with(&targets.iter().map(|target| (*target, &local)).collect::<Vec<_>>())
    }

    fn build(config: &EnrichmentConfig, dir: &Path, key: Option<&str>) -> Enricher {
        let keys = config
            .models()
            .keys()
            .filter_map(|name| Some(((*name).to_owned(), SecretString::from(key?.to_owned()))))
            .collect();
        let mut enricher = Enricher::new(config, &keys, dir).expect("enricher");
        for client in enricher.clients.values_mut() {
            client.retry = crate::retry::RetryPolicy {
                base_delay: Duration::from_millis(1),
                cap: Duration::from_millis(1),
                ..MODEL_RETRY
            };
        }
        enricher
    }

    fn enricher(server: &MockServer, targets: &[Target], dir: &Path, key: Option<&str>) -> Enricher {
        build(&config(server, targets), dir, key)
    }

    fn reply<'a>(server: &'a MockServer, content: &str) -> httpmock::Mock<'a> {
        server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions");
            then.status(200).json_body(json!({"choices": [{"message": {"role": "assistant", "content": content}}]}));
        })
    }

    fn no_images() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::new()
    }

    #[test]
    fn output_is_stripped_of_reasoning_and_whitespace() {
        assert_eq!(clean_output("  One.\n Two. "), "One. Two.");
        assert_eq!(clean_output("<think>hmm\nlet me see</think>\n\nAnswer."), "Answer.");
        assert_eq!(clean_output("A <think>x</think> B <think>y</think>C"), "A B C");
        assert_eq!(clean_output("reasoning only</think>Answer."), "Answer.");
        assert_eq!(clean_output("<think>never finished"), "");
    }

    #[test]
    fn sections_split_into_the_fewest_near_equal_regions_at_block_boundaries() {
        let block = |id: usize, chars: usize| Block {
            id,
            text: "x".repeat(chars),
            bibliography: false,
        };
        let blocks: Vec<Block> = (0..6).map(|id| block(id, 1000)).collect();
        assert_eq!(region_ranges(&blocks, 3200), [0..3, 3..6]);
        assert_eq!(region_ranges(&blocks, 10_000), vec![(0..6)]);
        assert_eq!(region_ranges(&[block(0, 9000)], 3200), vec![(0..1)], "a long block stays whole");
    }

    #[test]
    fn a_chunk_takes_the_region_holding_most_of_it_and_untaken_regions_stay() {
        use crate::semantic::mineru::chunker::{ChunkPart, ChunkUnit};
        let texts = ["a".repeat(1000), "b".repeat(1000), "c".repeat(1000), "d".repeat(100)];
        let sections = vec![SectionBlocks {
            path: vec!["1 Intro".into()],
            bibliography: false,
            front_matter: false,
            blocks: texts
                .iter()
                .enumerate()
                .map(|(id, text)| Block {
                    id,
                    text: text.clone(),
                    bibliography: false,
                })
                .collect(),
        }];
        let holding = |origins: &[usize]| Chunk {
            units: origins
                .iter()
                .map(|origin| ChunkUnit {
                    sep: UNIT_SEPARATOR,
                    parts: vec![ChunkPart {
                        block_type: "text".into(),
                        text: texts[*origin].clone(),
                    }],
                    origin: *origin,
                })
                .collect(),
            ..chunk("", &["text"], &["1 Intro"])
        };
        let split = regions(&[holding(&[0, 1, 2]), holding(&[3])], &sections, 2100);
        let taken: Vec<(Range<usize>, Vec<usize>)> =
            split.iter().map(|region| (region.blocks.clone(), region.chunks.clone())).collect();
        assert_eq!(taken, [(0..2, vec![0]), (2..4, vec![1])]);
        let one = regions(&[holding(&[0, 1, 2, 3])], &sections, 2100);
        assert_eq!((one[1].chunks.len(), one[1].owner), (0, Some(0)), "kept, its cost on the overlapping chunk");
    }

    #[test]
    fn enrichment_inputs_do_not_depend_on_chunk_sizes() {
        use std::collections::BTreeSet;

        use crate::semantic::mineru::chunker::{ChunkingConfig, Paper, chunk_paper};
        let fixtures: [&[u8]; 2] = [
            include_bytes!("mineru/fixtures/standard_structured_content_full.json"),
            include_bytes!("mineru/fixtures/event_collapse_structured_content.json"),
        ];
        for structured in fixtures {
            let parsed = crate::semantic::mineru::document::parse(structured).expect("parses");
            let inputs = |target_chars: usize, max_chars: usize| {
                let config = ChunkingConfig {
                    target_chars,
                    max_chars,
                    ..ChunkingConfig::default()
                };
                let Paper {
                    chunks,
                    sections,
                } = chunk_paper(&parsed, &config);
                let mut inputs: BTreeSet<String> = regions(&chunks, &sections, 3200)
                    .iter()
                    .map(|region| region_prompt("Paper", &sections, region, 6000))
                    .collect();
                for (index, chunk) in chunks.iter().enumerate().filter(|(_, chunk)| !chunk.bibliography) {
                    for position in 0..chunk.elements.len() {
                        inputs.insert(element_prompt("Paper", &chunks, &sections, index, position, 1500, false));
                    }
                }
                inputs
            };
            let small = inputs(1600, 3200);
            assert!(small.len() > 10, "the fixture has regions and elements");
            assert_eq!(small, inputs(2400, 4800));
            assert_eq!(small, inputs(800, 1600));
        }
    }

    #[tokio::test]
    async fn answers_cached_at_one_chunk_size_fill_another_without_requests() {
        use crate::semantic::mineru::chunker::{ChunkingConfig, Paper, chunk_paper};
        let parsed = crate::semantic::mineru::document::parse(include_bytes!(
            "mineru/fixtures/standard_structured_content_full.json"
        ))
        .expect("parses");
        let paper = |target_chars, max_chars| {
            chunk_paper(
                &parsed,
                &ChunkingConfig {
                    target_chars,
                    max_chars,
                    ..ChunkingConfig::default()
                },
            )
        };
        let server = MockServer::start();
        let mock = reply(&server, "Noted.");
        let dir = tempfile::tempdir().expect("tempdir");
        let targets = [Target::Context, Target::Tables, Target::Figures];
        let Paper {
            mut chunks,
            sections,
        } = paper(1600, 3200);
        enricher(&server, &targets, dir.path(), None)
            .enrich("Paper", &mut chunks, &sections, &no_images(), 0, &NoProgress, false)
            .await
            .expect("enriches");
        let requested = mock.calls();
        assert!(requested > 10, "the fixture has regions and elements");
        let config = config(&server, &targets);
        let Paper {
            mut chunks,
            sections,
        } = paper(2400, 4800);
        let missing = fill_from_cache(&config, dir.path(), "Paper", &mut chunks, &sections, &no_images());
        assert!(missing.values().all(|count| *count == 0), "{missing:?}");
        assert!(
            chunks
                .iter()
                .filter(|chunk| !chunk.bibliography && !chunk.front_matter)
                .all(|chunk| chunk.enrichment.is_some())
        );
        let empty = tempfile::tempdir().expect("tempdir");
        let missing = fill_from_cache(&config, empty.path(), "Paper", &mut chunks, &sections, &no_images());
        assert_eq!(missing.values().sum::<usize>(), requested, "every request is missing from an empty cache");
        mock.assert_calls(requested);
    }

    #[test]
    fn text_windows_centre_on_the_focus_and_keep_whole_paragraphs() {
        assert_eq!(text_window(&texts(&["beta", "gamma"]), (1, 0), 100), "beta\n\ngamma");
        assert_eq!(text_window(&texts(&["beta", "gamma"]), (0, 2), 6), "beta", "whole paragraphs only");
        assert_eq!(text_window(&texts(&["xx", "aa\n\nbb"]), (1, 3), 2), "aa", "a focus between paragraphs");
        let words = |word: &str| format!("{word} ").repeat(10).trim_end().to_owned();
        let middle = format!("{}\n\n{}", words("bb"), words("cc"));
        let long = [words("aa"), middle, words("dd")];
        let long: Vec<Cow<'_, str>> = long.iter().map(|text| Cow::Borrowed(text.as_str())).collect();
        assert_eq!(text_window(&long, (1, 40), 70), format!("{}\n\n{}", words("bb"), words("cc")));
        assert_eq!(text_window(&long, (2, 0), 70), format!("{}\n\n{}", words("cc"), words("dd")));
    }

    #[test]
    fn text_windows_end_between_paragraphs_table_rows_or_sentences() {
        let table = "Table 1. Numbers.\n| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";
        let prose = format!("{}\n\nThe table follows.", "Earlier prose. ".repeat(10).trim_end());
        let blocks = texts(&[&prose, table, "Later prose that discusses it."]);
        let around = text_window(&blocks, (1, 0), table.len() + 60);
        assert_eq!(around, format!("The table follows.\n\n{table}\n\nLater prose that discusses it."));
        let rows = text_window(&blocks, (1, 30), 40);
        assert!(rows.chars().count() <= 40 && rows.contains("| --- | --- |"), "{rows}");
        assert!(rows.lines().all(|line| table.lines().any(|row| row == line)), "whole rows: {rows}");
        let sentences = text_window(&blocks, (0, 20), 50);
        assert_eq!(sentences, "Earlier prose. Earlier prose. Earlier prose.", "whole sentences");
    }

    #[test]
    fn element_prompts_centre_on_the_element_and_follow_its_kind() {
        let text = format!("{} Then $$L = x^2$$ follows. {}", "a".repeat(3000), "z".repeat(3000));
        let mut chunks = vec![Chunk {
            elements: vec![element(RefKind::Equation, "$$L = x^2$$"), element(RefKind::Figure, "Figure 1. Error.")],
            ..chunk(&text, &["text", "equation"], &["2 Model"])
        }];
        let sections = sections_of(&mut chunks);
        let equation = element_prompt("Paper", &chunks, &sections, 0, 0, 200, false);
        assert!(equation.contains("Section: 2 Model") && equation.contains("<latex>\n$$L = x^2$$"));
        let context = equation.split("<context>").nth(1).expect("context");
        assert!(context.contains("Then $$L = x^2$$ follows."), "the window holds the element's surroundings");
        let figure = element_prompt("Paper", &chunks, &sections, 0, 1, 200, true);
        assert!(figure.contains("<caption>") && figure.contains("image is attached"));
        assert_ne!(
            figure,
            element_prompt("Paper", &chunks, &sections, 0, 1, 200, false),
            "the prompt says whether an image is sent"
        );
    }

    #[test]
    fn element_prompts_mark_the_element_in_the_context_and_give_it_once() {
        let equation = Element {
            anchor: "$$L = x^2$$".into(),
            ..element(RefKind::Equation, "L = x^2")
        };
        let mut chunks = vec![
            Chunk {
                elements: vec![equation],
                ..chunk("The loss is\n\n$$L = x^2$$\n\nwhere x is the input.", &["text", "equation"], &["2 Model"])
            },
            Chunk {
                elements: vec![element(RefKind::Figure, "Figure 1. Error.")],
                ..chunk("Figure 1. Error.", &["image"], &["2 Model"])
            },
        ];
        let sections = sections_of(&mut chunks);
        let equation = element_prompt("Paper", &chunks, &sections, 0, 0, 200, false);
        assert!(equation.contains("The loss is\n\n[Equation]\n\nwhere x is the input."), "{equation}");
        assert_eq!(equation.matches("L = x^2").count(), 1, "{equation}");
        let figure = element_prompt("Paper", &chunks, &sections, 1, 0, 200, false);
        assert!(figure.contains("where x is the input.\n\n[Figure]\n</context>"), "{figure}");
        assert_eq!(figure.matches("Figure 1. Error.").count(), 1, "{figure}");
    }

    #[test]
    fn a_placed_element_is_marked_where_it_stands_with_other_floats_and_its_mentions_outside_the_window() {
        let table = |label: &str, rows: &str| Element {
            labels: vec![label.into()],
            anchor: format!("Table {label}. Results."),
            ..element(RefKind::Table, &format!("Table {label}. Results.\n{rows}"))
        };
        let placed = Element {
            mentions: vec!["Table 2 reports the results.".into(), "Elsewhere, Table 2 is cited.".into()],
            ..table("2", "| b |")
        };
        let mut chunks = vec![
            Chunk {
                elements: vec![placed],
                ..chunk("Table 2 reports the results.", &["text"], &["4 Results"])
            },
            Chunk {
                elements: vec![table("1", "| a |")],
                ..chunk("Table 1. Results.\n| a |", &["table"], &["4 Results"])
            },
            chunk("Table 2. Results.\n| b |", &["table"], &["4 Results"]),
        ];
        let sections = sections_of(&mut chunks);
        let prompt = element_prompt("Paper", &chunks, &sections, 0, 0, 500, false);
        assert!(
            prompt.contains("<context>\nTable 2 reports the results.\n\n[Table 1]\n\n[Table 2]\n</context>"),
            "{prompt}"
        );
        assert!(prompt.contains("<mentions>\nElsewhere, Table 2 is cited.\n</mentions>"), "{prompt}");
        assert_eq!(prompt.matches("| b |").count(), 1, "{prompt}");
    }

    #[tokio::test]
    async fn an_answer_that_hits_max_output_tokens_is_dropped_and_not_requested_again() {
        let server = MockServer::start();
        let looping = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions").body_includes(r#""max_tokens":4096"#);
            then.status(200).json_body(json!({
                "choices": [{"message": {"content": "<think>again and again"}, "finish_reason": "length"}],
                "usage": {"prompt_tokens": 900, "completion_tokens": 4096},
            }));
        });
        let dir = tempfile::tempdir().expect("dir");
        let config = config(&server, &[Target::Context]);
        for _ in 0..2 {
            let mut chunks = vec![chunk("Prose", &["text"], &["1 Intro"])];
            let enriched = build(&config, dir.path(), None)
                .enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress)
                .await
                .expect("a cut answer fails nothing");
            assert_eq!(chunks[0].enrichment, None);
            assert_eq!(enriched.dropped, ["context note of chunk 0"]);
        }
        looping.assert_calls(1);

        // An answer cached before the limit was lowered under its length is dropped too.
        let mut lower = config.clone();
        for target in lower.targets.values_mut() {
            target.model.max_output_tokens = 1000;
        }
        let normal = Cached {
            output: "Long but fine.".into(),
            usage: EnrichmentUsage {
                output_tokens: Some(1200),
                ..EnrichmentUsage::default()
            },
            cut: false,
            migrated: false,
        };
        let mut chunks = vec![chunk("Other prose", &["text"], &["1 Intro"])];
        let sections = sections_of(&mut chunks);
        let region = &regions(&chunks, &sections, 3200)[0];
        let input = region_prompt("Paper", &sections, region, lower.targets[&Target::Context].window_chars);
        let key = cache_key(Target::Context, &lower.targets[&Target::Context], &input, None);
        EnrichmentCache::new(dir.path()).put(&key, &normal).await.expect("writes");
        let enriched = build(&lower, dir.path(), None)
            .enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress)
            .await
            .expect("enriches");
        assert_eq!((chunks[0].enrichment.as_deref(), enriched.stats.cache_hits), (None, 1));
        looping.assert_calls(1);
    }

    #[tokio::test]
    async fn the_context_target_enriches_chunks_with_bearer_key_and_strips_reasoning() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/local/v1/chat/completions")
                .header("authorization", "Bearer secret")
                .body_includes(r#""temperature":0"#)
                .body_includes(r#""model":"gemma""#)
                .body_includes("<passage>");
            then.status(200)
                .json_body(json!({"choices": [{"message": {"content": "<think>hm</think> It defines x. "}}]}));
        });
        let dir = tempfile::tempdir().expect("dir");
        let mut chunks = vec![
            chunk("Prose", &["text"], &["1 Intro"]),
            Chunk {
                bibliography: true,
                ..chunk("[1] Ref", &["ref_text"], &["References"])
            },
            Chunk {
                front_matter: true,
                ..chunk("A Paper\n\nAuthors.", &["doc_title", "text"], &[])
            },
        ];
        let enriched = enricher(&server, &[Target::Context], dir.path(), Some("secret"))
            .enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress)
            .await
            .expect("enriches");
        mock.assert_calls(1);
        assert_eq!(chunks[0].enrichment.as_deref(), Some("It defines x."));
        assert_eq!(chunks[1].enrichment, None, "bibliography is not enriched");
        assert_eq!(chunks[2].enrichment, None, "front matter gets no context note");
        assert_eq!(enriched.spent[&Target::Context].priced.unreported, 1, "the mock reports no usage");
        assert_eq!(
            enriched.usage[0].get(&Target::Context),
            Some(&EnrichmentUsage {
                requests: 1,
                ..EnrichmentUsage::default()
            }),
            "one request, tokens unknown"
        );
        assert!(enriched.usage[1].is_empty());
    }

    #[tokio::test]
    async fn element_targets_describe_their_kinds_with_their_models() {
        let server = MockServer::start();
        let equations = server.mock(|when, then| {
            when.method(POST).path("/text/v1/chat/completions").body_includes("<latex>");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Defines the loss."}}]}));
        });
        let tables = server.mock(|when, then| {
            when.method(POST).path("/text/v1/chat/completions").body_includes("<table>");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Compares methods."}}]}));
        });
        let figures = server.mock(|when, then| {
            when.method(POST)
                .path("/vision/v1/chat/completions")
                .body_includes(r#""reasoning_effort":"none""#)
                .body_includes(r#""type":"image_url""#)
                .body_includes("data:image/png;base64,iVBORw0K");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Plots the error."}}]}));
        });
        let text = model(&server, "text");
        let vision = ChatModel {
            vision: true,
            reasoning_effort: Some("none".into()),
            ..model(&server, "vision")
        };
        let config = config_with(&[(Target::Equations, &text), (Target::Tables, &text), (Target::Figures, &vision)]);
        let dir = tempfile::tempdir().expect("dir");
        let figure = Element {
            image: Some("images/f.png".into()),
            ..element(RefKind::Figure, "Figure 1. Error.")
        };
        let mut chunks = vec![
            Chunk {
                elements: vec![element(RefKind::Equation, "$$L = x^2$$"), figure],
                ..chunk("The loss is $$L = x^2$$ Figure 1. Error.", &["text", "equation", "image"], &["2 Model"])
            },
            Chunk {
                elements: vec![element(RefKind::Table, "Table 1. Results.")],
                ..chunk("Table 1. Results.", &["table"], &["3 Results"])
            },
            Chunk {
                bibliography: true,
                elements: vec![element(RefKind::Table, "Table 9.")],
                ..chunk("[1] Ref", &["ref_text"], &["References"])
            },
        ];
        let images = BTreeMap::from([("images/f.png".to_owned(), b"\x89PNG\r\n\x1a\n".to_vec())]);
        let enriched = build(&config, dir.path(), None)
            .enrich_chunks("Paper", &mut chunks, &images, 0, &NoProgress)
            .await
            .expect("enriches");
        equations.assert_calls(1);
        tables.assert_calls(1);
        figures.assert_calls(1);
        assert_eq!(enriched.stats.requests, 3, "bibliography elements are not described");
        assert_eq!(chunks[0].elements[0].description.as_deref(), Some("Defines the loss."));
        assert_eq!(chunks[0].elements[1].description.as_deref(), Some("Plots the error."));
        assert_eq!(chunks[1].elements[0].description.as_deref(), Some("Compares methods."));
        assert_eq!(chunks[2].elements[0].description, None);
        assert!(chunks.iter().all(|chunk| chunk.enrichment.is_none()), "no context target, no chunk note");
        let targets: Vec<_> = enriched.usage[0].keys().copied().collect();
        assert_eq!(targets, [Target::Equations, Target::Figures], "descriptions count for their chunk, by target");
        assert_eq!(
            enriched.spent.keys().copied().collect::<Vec<_>>(),
            [Target::Equations, Target::Figures, Target::Tables]
        );
    }

    #[tokio::test]
    async fn figures_go_without_an_image_to_a_text_model_or_when_the_image_is_missing() {
        let server = MockServer::start();
        let with_image = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions").body_includes("image_url");
            then.status(500);
        });
        let mock = reply(&server, "A plot.");
        let dir = tempfile::tempdir().expect("dir");
        let make = |image: &str| {
            vec![Chunk {
                elements: vec![Element {
                    image: Some(image.into()),
                    ..element(RefKind::Figure, "Figure 1. Error.")
                }],
                ..chunk("Figure 1. Error.", &["image"], &[])
            }]
        };
        let images = BTreeMap::from([("images/f.png".to_owned(), b"png".to_vec())]);
        let text_model = enricher(&server, &[Target::Figures], dir.path(), None);
        text_model
            .enrich_chunks("Paper", &mut make("images/f.png"), &images, 0, &NoProgress)
            .await
            .expect("text model");
        let vision = ChatModel {
            vision: true,
            ..model(&server, "local")
        };
        let vision_model = build(&config_with(&[(Target::Figures, &vision)]), dir.path(), None);
        let mut missing = make("images/missing.png");
        vision_model.enrich_chunks("Paper", &mut missing, &images, 0, &NoProgress).await.expect("missing image");
        with_image.assert_calls(0);
        mock.assert_calls(1);
        assert_eq!(missing[0].elements[0].description.as_deref(), Some("A plot."), "a cache hit: same caption prompt");
    }

    #[tokio::test]
    async fn a_cache_only_call_requests_nothing() {
        let server = MockServer::start();
        let mock = reply(&server, "Cached sentence.");
        let dir = tempfile::tempdir().expect("dir");
        let make = || vec![chunk("Prose", &["text"], &["1 Intro"])];
        let enricher = enricher(&server, &[Target::Context], dir.path(), None);
        let mut missed = make();
        let sections = sections_of(&mut missed);
        let result = enricher.enrich("Paper", &mut missed, &sections, &no_images(), 0, &NoProgress, true).await;
        assert!(matches!(result, Err(EnrichError::Deferred)), "{result:?}");
        mock.assert_calls(0);
        enricher.enrich_chunks("Paper", &mut make(), &no_images(), 0, &NoProgress).await.expect("requested");
        let mut cached = make();
        let sections = sections_of(&mut cached);
        enricher.enrich("Paper", &mut cached, &sections, &no_images(), 0, &NoProgress, true).await.expect("cached");
        assert_eq!(cached[0].enrichment.as_deref(), Some("Cached sentence."));
        mock.assert_calls(1);
    }

    #[tokio::test]
    async fn cached_outputs_send_no_request() {
        let server = MockServer::start();
        let mock = reply(&server, "Cached sentence.");
        let dir = tempfile::tempdir().expect("dir");
        let make = || vec![chunk("Prose", &["text"], &["1 Intro"])];
        let enricher = enricher(&server, &[Target::Context], dir.path(), None);
        let mut first = make();
        let requested = enricher.enrich_chunks("Paper", &mut first, &no_images(), 0, &NoProgress).await.expect("first");
        assert_eq!(requested.stats.requests, 1);
        let mut second = make();
        let enriched =
            enricher.enrich_chunks("Paper", &mut second, &no_images(), 0, &NoProgress).await.expect("second");
        assert_eq!(
            enriched.stats,
            EnrichStats {
                requests: 0,
                cache_hits: 1
            }
        );
        assert!(enriched.spent.is_empty(), "a cache hit spends nothing");
        mock.assert_calls(1);
        assert_eq!(first, second);
        assert!(dir.path().join("enrichment").read_dir().expect("dir").count() == 1);
        // A different title changes the prompt and therefore the key.
        let mut other = make();
        let third =
            enricher.enrich_chunks("Other paper", &mut other, &no_images(), 0, &NoProgress).await.expect("third");
        assert_eq!(third.stats.requests, 1);
    }

    #[tokio::test]
    async fn endpoint_failures_and_empty_answers_are_errors_and_not_cached() {
        let server = MockServer::start();
        let mut failing = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions");
            then.status(500).body("model crashed");
        });
        let dir = tempfile::tempdir().expect("dir");
        let enricher = enricher(&server, &[Target::Context], dir.path(), None);
        let mut chunks = vec![chunk("Prose", &["text"], &[])];
        let error =
            enricher.enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress).await.expect_err("fails");
        assert!(error.to_string().contains("500") && error.to_string().contains("model crashed"), "{error}");
        assert_eq!(chunks[0].enrichment, None);
        failing.assert_calls(MODEL_RETRY.total_attempts.get() as usize);
        failing.delete();

        let mut rejected = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions");
            then.status(400).body("no such model");
        });
        assert!(enricher.enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress).await.is_err());
        rejected.assert_calls(1);
        rejected.delete();

        reply(&server, "<think>only thoughts</think>");
        let error =
            enricher.enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress).await.expect_err("empty");
        assert!(matches!(error, EnrichError::Response(_)), "{error}");
        assert!(!dir.path().join("enrichment").exists(), "nothing was cached");
    }

    #[tokio::test]
    async fn cache_entries_keep_the_usage_of_their_request() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Note."}}],
                "usage": {"prompt_tokens": 120, "completion_tokens": 8, "cost": 0.001,
                          "prompt_tokens_details": {"cached_tokens": 100, "cache_write_tokens": 15}}}));
        });
        let dir = tempfile::tempdir().expect("dir");
        let enricher = enricher(&server, &[Target::Context, Target::Equations], dir.path(), None);
        let make = || {
            vec![Chunk {
                elements: vec![element(RefKind::Equation, "$$x$$"), element(RefKind::Equation, "$$y$$")],
                ..chunk("$$x$$ and $$y$$", &["text", "equation"], &["1 Intro"])
            }]
        };
        let mut first = make();
        let requested =
            enricher.enrich_chunks("Paper", &mut first, &no_images(), 0, &NoProgress).await.expect("requested");
        let one = EnrichmentUsage {
            input_tokens: Some(120),
            cached_input_tokens: 100,
            cache_write_tokens: 15,
            output_tokens: Some(8),
            cost: Some(0.001),
            requests: 1,
        };
        assert_eq!(requested.usage[0][&Target::Context], one);
        assert_eq!(requested.usage[0][&Target::Equations], one.plus(&one), "the chunk's two equations, summed");
        assert_eq!(requested.spent[&Target::Equations].charged.input_tokens, 240);
        assert_eq!(requested.spent[&Target::Context].charged_cost, 0.001);
        let mut second = make();
        let cached = enricher.enrich_chunks("Paper", &mut second, &no_images(), 0, &NoProgress).await.expect("cached");
        assert_eq!(cached.usage, requested.usage, "a hit records what the output cost to make");
        assert!(cached.spent.is_empty());
        mock.assert_calls(3);

        // An entry written before usage was recorded is not read.
        for entry in std::fs::read_dir(dir.path().join("enrichment")).expect("dir") {
            std::fs::write(entry.expect("entry").path(), r#"{"output": "Old."}"#).expect("rewrites");
        }
        let mut third = make();
        let again = enricher.enrich_chunks("Paper", &mut third, &no_images(), 0, &NoProgress).await.expect("again");
        assert_eq!(again.stats.requests, 3);
    }

    #[test]
    fn cache_key_depends_on_every_input() {
        let server = MockServer::start();
        let config = config(&server, &[Target::Context, Target::Figures]);
        let context = &config.targets[&Target::Context];
        let key = cache_key(Target::Context, context, "input", None);
        assert_eq!(key.len(), 64);
        assert_eq!(key, cache_key(Target::Context, context, "input", None));
        assert_ne!(key, cache_key(Target::Figures, context, "input", None));
        assert_ne!(key, cache_key(Target::Context, context, "other", None));
        let image = |bytes: &'static [u8]| Image {
            bytes,
            url: String::new(),
        };
        let with_image = cache_key(Target::Context, context, "input", Some(&image(b"a")));
        assert_ne!(key, with_image);
        assert_ne!(with_image, cache_key(Target::Context, context, "input", Some(&image(b"b"))), "the bytes count");
        let mut changed = context.clone();
        changed.window_chars = 10;
        assert_ne!(key, cache_key(Target::Context, &changed, "input", None));
        changed.window_chars = context.window_chars;
        changed.model.model = "other".into();
        assert_ne!(key, cache_key(Target::Context, &changed, "input", None));
        // The provider is no input: the same model elsewhere shares the key.
        let mut moved = context.clone();
        moved.model.base_url = Url::parse("http://localhost:11434/v1/").expect("url");
        assert_eq!(key, cache_key(Target::Context, &moved, "input", None));
        // Another name of the same model, cached as `m`.
        changed.model.cache_as = Some("m".into());
        let mut local = context.clone();
        local.model.cache_as = Some("m".into());
        local.model.base_url = Url::parse("http://localhost:11434/v1/").expect("url");
        let shared = cache_key(Target::Context, &local, "input", None);
        assert_ne!(key, shared);
        assert_eq!(shared, cache_key(Target::Context, &changed, "input", None));
        assert_eq!(
            config_with(&[(Target::Context, &changed.model)]).fingerprint_value(),
            config_with(&[(Target::Context, &local.model)]).fingerprint_value()
        );
        changed.model.cache_as = None;
        changed.model.model = context.model.model.clone();
        changed.model.reasoning_effort = Some("low".into());
        assert_ne!(key, cache_key(Target::Context, &changed, "input", None));
        changed.model.reasoning_effort = None;
        changed.model.concurrency = 1;
        assert_eq!(key, cache_key(Target::Context, &changed, "input", None), "scheduling is not an input");
    }

    #[test]
    fn the_fingerprint_follows_each_targets_model() {
        let server = MockServer::start();
        let local = model(&server, "local");
        let other = ChatModel {
            model: "other".into(),
            ..local.clone()
        };
        let base = config_with(&[(Target::Context, &local), (Target::Equations, &local)]).fingerprint_value();
        let changed = config_with(&[(Target::Context, &local), (Target::Equations, &other)]).fingerprint_value();
        assert_ne!(base, changed);
        assert_eq!(base["context"], changed["context"], "the other target is unchanged");
        let slower = ChatModel {
            concurrency: 1,
            ..local.clone()
        };
        assert_eq!(base, config_with(&[(Target::Context, &slower), (Target::Equations, &slower)]).fingerprint_value());
        let vision = ChatModel {
            vision: true,
            ..local.clone()
        };
        assert_ne!(
            config_with(&[(Target::Figures, &local)]).fingerprint_value(),
            config_with(&[(Target::Figures, &vision)]).fingerprint_value(),
            "whether figures are sent as images"
        );
    }

    #[tokio::test]
    async fn requests_in_flight_stay_within_the_limit_shared_by_all_attachments() {
        const DELAY: Duration = Duration::from_millis(150);
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/local/v1/chat/completions");
            then.status(200).delay(DELAY).json_body(json!({"choices": [{"message": {"content": "Note."}}]}));
        });
        let dir = tempfile::tempdir().expect("dir");
        let limited = ChatModel {
            concurrency: 2,
            ..model(&server, "local")
        };
        let enricher = build(&config_with(&[(Target::Context, &limited)]), dir.path(), None);
        // Four sections, so four context regions each.
        let make = |prefix: &str| {
            (0..4).map(|n| chunk(&format!("{prefix} {n}"), &["text"], &[["A", "B", "C", "D"][n]])).collect::<Vec<_>>()
        };
        let (mut first, mut second) = (make("first"), make("second"));
        let started = std::time::Instant::now();
        let images = no_images();
        let (a, b) = tokio::join!(
            enricher.enrich_chunks("Paper", &mut first, &images, 0, &NoProgress),
            enricher.enrich_chunks("Paper", &mut second, &images, 1, &NoProgress)
        );
        let elapsed = started.elapsed();
        assert_eq!(a.expect("first").stats.requests + b.expect("second").stats.requests, 8);
        mock.assert_calls(8);
        assert!(elapsed >= DELAY * 4, "at most two requests in flight: {elapsed:?}");
        assert!(elapsed < DELAY * 8, "requests overlap: {elapsed:?}");
    }

    #[tokio::test]
    async fn concurrent_requests_keep_chunk_order() {
        let server = MockServer::start();
        for (passage, answer, delay) in [("one", "First.", 120), ("two", "Second.", 10), ("three", "Third.", 60)] {
            server.mock(move |when, then| {
                when.method(POST).path("/local/v1/chat/completions").body_includes(format!("<passage>\\n{passage}\\n"));
                then.status(200)
                    .delay(Duration::from_millis(delay))
                    .json_body(json!({"choices": [{"message": {"content": answer}}]}));
            });
        }
        let dir = tempfile::tempdir().expect("dir");
        let mut chunks =
            vec![chunk("one", &["text"], &["A"]), chunk("two", &["text"], &["B"]), chunk("three", &["text"], &["C"])];
        let stats = enricher(&server, &[Target::Context], dir.path(), None)
            .enrich_chunks("Paper", &mut chunks, &no_images(), 0, &NoProgress)
            .await
            .expect("enriches");
        assert_eq!(stats.stats.requests, 3);
        let enrichments: Vec<_> = chunks.iter().map(|chunk| chunk.enrichment.as_deref()).collect();
        assert_eq!(enrichments, [Some("First."), Some("Second."), Some("Third.")]);
    }
}
