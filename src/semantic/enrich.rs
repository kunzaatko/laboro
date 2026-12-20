//! Optional LLM enrichment of chunks.
//!
//! One `POST {base_url}/chat/completions` per enriched target of a chunk (temperature 0, bearer
//! key only when configured). Every output is cached on disk as `<cache_dir>/enrichment/<sha256>.json`,
//! keyed by base URL, model, [`ENRICHMENT_PROMPT_VERSION`], target, prompt input and context window,
//! so a re-index with unchanged chunks sends no request. The chunker stays pure: sync calls
//! [`Enricher::enrich`] between chunking and embedding, and a failed request fails the attachment.
//! At most `[enrichment].concurrency` requests are in flight per enricher, shared by every
//! attachment; a retry keeps its slot.
//!
//! Which chunks a target applies to follows from the chunk's `block_types` ([`Target::applies_to`]).
//! The `elements` target instead describes each display equation, figure and table a chunk holds
//! (its `elements`), one request per element, and sets the element's `description`.
//! Cache file I/O is synchronous and runs on the blocking executor. A cache entry keeps the usage
//! of the request that produced it, so a hit still tells what the output cost to make; entries
//! written without usage are not read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{StreamExt as _, TryStreamExt as _, stream};
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::semantic::embedding::RETRY_DELAYS;
use crate::semantic::mineru::chunker::{Chunk, Element};
use crate::semantic::mineru::references::RefKind;
use crate::semantic::progress::{Lane, Progress, TargetId};
use crate::semantic::usage::{EnrichmentUsage, Kind, Prices, Reported, Tally};
use crate::text::safe_text;

/// Bumped whenever the prompts change, so cached outputs and fingerprints are invalidated.
pub(crate) const ENRICHMENT_PROMPT_VERSION: &str = "2";

const SYSTEM_PROMPT: &str = "You write short retrieval annotations for passages of scientific documents. \
Answer with at most three plain sentences: no preamble, no list, no Markdown and no LaTeX.";

/// What to generate. Variants are in the fixed order in which a chunk's outputs are joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Target {
    /// Situates the chunk in its document.
    Context,
    /// Explains what each equation group states.
    Equations,
    /// Says what a table reports.
    Tables,
    /// Says what a figure shows, from its caption.
    Figures,
    /// Describes each display equation, figure and table on its own (element descriptions).
    Elements,
}

impl Target {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Equations => "equations",
            Self::Tables => "tables",
            Self::Figures => "figures",
            Self::Elements => "elements",
        }
    }

    /// Whether the target is generated for `chunk`: context for every non-bibliography chunk, the
    /// others for chunks containing the matching block type; `elements` is generated per element,
    /// never for the chunk.
    pub(crate) fn applies_to(self, chunk: &Chunk) -> bool {
        let has = |types: &[&str]| chunk.block_types.iter().any(|kind| types.contains(&kind.as_str()));
        match self {
            Self::Context => !chunk.bibliography,
            Self::Equations => !chunk.bibliography && has(&["equation"]),
            Self::Tables => !chunk.bibliography && has(&["table"]),
            Self::Figures => !chunk.bibliography && has(&["image", "chart"]),
            Self::Elements => false,
        }
    }
}

/// Resolved `[enrichment]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnrichmentConfig {
    pub(crate) base_url: Url,
    pub(crate) model: String,
    pub(crate) api_key_env: Option<String>,
    /// Sorted and distinct, so the fingerprint does not depend on how the list was written.
    pub(crate) targets: Vec<Target>,
    /// Characters of the chunk's section sent as context.
    pub(crate) window_chars: usize,
    pub(crate) timeout: Duration,
    /// Requests in flight (scheduling only; not a fingerprint input).
    pub(crate) concurrency: usize,
    /// `price` (reporting only).
    pub(crate) prices: Prices,
}

impl EnrichmentConfig {
    /// The part of the attachment fingerprint that depends on enrichment.
    pub(crate) fn fingerprint_value(&self) -> Value {
        json!({
            "base_url": self.base_url.as_str(),
            "model": self.model,
            "targets": self.targets,
            "window_chars": self.window_chars,
            "prompt_version": ENRICHMENT_PROMPT_VERSION,
        })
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
    },
    #[error("enrichment response is invalid: {0}")]
    Response(String),
    #[error("enrichment cache task failed: {0}")]
    Task(String),
}

/// Requests and cache hits of one [`Enricher::enrich`] call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnrichStats {
    pub(crate) requests: usize,
    pub(crate) cache_hits: usize,
}

/// What [`Enricher::enrich`] did: its counts, what each chunk's enrichment cost to make (from the
/// request or the cache entry; `None` for chunks without a target; a chunk's element descriptions
/// count for it), and what its requests spent.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Enriched {
    pub(crate) stats: EnrichStats,
    /// Aligned with the chunks.
    pub(crate) usage: Vec<Option<EnrichmentUsage>>,
    pub(crate) spent: Tally,
}

#[derive(Debug)]
pub(crate) struct Enricher {
    http: reqwest::Client,
    endpoint: String,
    config: EnrichmentConfig,
    api_key: Option<SecretString>,
    cache: EnrichmentCache,
    retry_delays: [Duration; 2],
    /// Chat requests in flight, shared by every attachment.
    requests: Semaphore,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    content: Option<String>,
}

impl Enricher {
    pub(crate) fn new(
        config: &EnrichmentConfig,
        api_key: Option<SecretString>,
        cache_dir: &Path,
    ) -> Result<Self, EnrichError> {
        let http = reqwest::Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|error| EnrichError::Transport(error.without_url().to_string()))?;
        Ok(Self {
            http,
            endpoint: format!("{}/chat/completions", config.base_url.as_str().trim_end_matches('/')),
            config: config.clone(),
            api_key,
            cache: EnrichmentCache::new(cache_dir),
            retry_delays: RETRY_DELAYS,
            requests: Semaphore::new(config.concurrency.max(1)),
        })
    }

    /// Sets `enrichment` on every chunk a configured target applies to and, with the `elements`
    /// target, `description` on every element of a non-bibliography chunk. Requests run
    /// concurrently within the enricher's shared limit; outputs keep the chunk and target order.
    /// `progress` sees one [`Lane::Enrich`] unit per chunk target and per element:
    /// [`Progress::working`] and [`Progress::advance`] around a request, [`Progress::reused`] for a
    /// cache hit.
    pub(crate) async fn enrich(
        &self,
        title: &str,
        chunks: &mut [Chunk],
        id: TargetId,
        progress: &dyn Progress,
    ) -> Result<Enriched, EnrichError> {
        let describe = self.config.targets.contains(&Target::Elements);
        let items: Vec<Item> = chunks
            .iter()
            .enumerate()
            .flat_map(|(index, chunk)| {
                let targets = self
                    .config
                    .targets
                    .iter()
                    .filter(|target| target.applies_to(chunk))
                    .map(move |target| Item::Chunk(index, *target));
                let elements = (0..chunk.elements.len())
                    .filter(move |_| describe && !chunk.bibliography)
                    .map(move |element| Item::Element(index, element));
                targets.chain(elements)
            })
            .collect();
        progress.queued(id, Lane::Enrich, items.len() as u64);
        let view: &[Chunk] = chunks;
        // `Some` when the output was requested: what the request reported.
        let results: Vec<(Item, Cached, Option<Reported>)> = stream::iter(items)
            .map(|item| async move {
                let (target, input) = match item {
                    Item::Chunk(index, target) => {
                        (target, user_prompt(target, title, view, index, self.config.window_chars))
                    }
                    Item::Element(index, element) => {
                        (Target::Elements, element_prompt(title, view, index, element, self.config.window_chars))
                    }
                };
                let key = self.cache_key(target, &input);
                let result = match self.cache.get(&key).await? {
                    Some(cached) => {
                        progress.reused(id, Lane::Enrich, 1);
                        (item, cached, None)
                    }
                    None => {
                        let (output, reported) =
                            self.complete(&input, &|| progress.working(id, Lane::Enrich, 1)).await?;
                        let cached = Cached {
                            output,
                            usage: EnrichmentUsage::of(&reported),
                        };
                        self.cache.put(&key, &cached).await?;
                        progress.advance(id, Lane::Enrich, 1);
                        (item, cached, Some(reported))
                    }
                };
                Ok::<_, EnrichError>(result)
            })
            .buffered(self.config.concurrency.max(1))
            .try_collect()
            .await?;
        let mut enriched = Enriched {
            usage: vec![None; chunks.len()],
            ..Enriched::default()
        };
        let mut outputs: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for (item, cached, reported) in results {
            match reported {
                Some(reported) => {
                    enriched.stats.requests += 1;
                    enriched.spent.add(&Tally::of(Kind::Enrichment, &reported));
                }
                None => enriched.stats.cache_hits += 1,
            }
            let index = match item {
                Item::Chunk(index, _) => {
                    outputs.entry(index).or_default().push(cached.output);
                    index
                }
                Item::Element(index, element) => {
                    if let Some(element) = chunks[index].elements.get_mut(element) {
                        element.description = Some(cached.output);
                    }
                    index
                }
            };
            let slot = &mut enriched.usage[index];
            *slot = Some(slot.map_or(cached.usage, |usage| usage.plus(&cached.usage)));
        }
        for (index, texts) in outputs {
            chunks[index].enrichment = Some(texts.join(" "));
        }
        Ok(enriched)
    }

    fn cache_key(&self, target: Target, input: &str) -> String {
        // Field order is the canonical JSON order (alphabetical).
        let canonical = json!({
            "base_url": self.config.base_url.as_str(),
            "input": input,
            "model": self.config.model,
            "prompt_version": ENRICHMENT_PROMPT_VERSION,
            "target": target.as_str(),
            "window_chars": self.config.window_chars,
        });
        hex::encode(Sha256::digest(canonical.to_string().as_bytes()))
    }

    /// One chat completion, retried like embedding requests on transport errors, 429 and 5xx,
    /// inside one slot of the shared request limit; `sent` is called once the slot is taken.
    async fn complete(&self, input: &str, sent: &(dyn Fn() + Sync)) -> Result<(String, Reported), EnrichError> {
        let _slot = self
            .requests
            .acquire()
            .await
            .map_err(|error| EnrichError::Transport(format!("request limit closed: {error}")))?;
        sent();
        let mut attempt = 0;
        loop {
            match self.request(input).await {
                Err(error) if is_retryable(&error) && attempt < self.retry_delays.len() => {
                    tokio::time::sleep(self.retry_delays[attempt]).await;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    fn transport_error(&self, error: reqwest::Error) -> EnrichError {
        if error.is_timeout() {
            EnrichError::Transport(format!(
                "no answer within {} s; raise `[enrichment].timeout_seconds` or use a faster model",
                self.config.timeout.as_secs()
            ))
        } else {
            EnrichError::Transport(error.without_url().to_string())
        }
    }

    async fn request(&self, input: &str) -> Result<(String, Reported), EnrichError> {
        let body = json!({
            "model": self.config.model,
            "temperature": 0,
            "stream": false,
            "messages": [
                {"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": input},
            ],
        });
        let mut request = self.http.post(&self.endpoint).json(&body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.expose_secret());
        }
        let response = request.send().await.map_err(|error| self.transport_error(error))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(EnrichError::Status {
                status: status.as_u16(),
                body: safe_text(&text.chars().take(200).collect::<String>()),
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
        let content = parsed.choices.into_iter().next().and_then(|choice| choice.message.content).unwrap_or_default();
        let cleaned = clean_output(&content);
        if cleaned.is_empty() {
            return Err(EnrichError::Response("the model returned no text".into()));
        }
        Ok((cleaned, reported))
    }
}

fn is_retryable(error: &EnrichError) -> bool {
    match error {
        EnrichError::Transport(_) => true,
        EnrichError::Status {
            status,
            ..
        } => *status == reqwest::StatusCode::TOO_MANY_REQUESTS.as_u16() || *status >= 500,
        EnrichError::Response(_) | EnrichError::Task(_) => false,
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

/// The text of the chunk's section (the contiguous chunks sharing its heading path), at most
/// `window_chars` characters, centred on the chunk when the section is longer.
fn section_window(chunks: &[Chunk], index: usize, window_chars: usize) -> String {
    let path = &chunks[index].heading_path;
    let mut first = index;
    while first > 0 && chunks[first - 1].heading_path == *path {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < chunks.len() && chunks[last + 1].heading_path == *path {
        last += 1;
    }
    let mut text = String::new();
    let mut centre = 0;
    for (position, chunk) in chunks[first..=last].iter().enumerate() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        if first + position == index {
            centre = text.chars().count() + chunk.text.chars().count() / 2;
        }
        text.push_str(&chunk.text);
    }
    let total = text.chars().count();
    if total <= window_chars {
        return text;
    }
    let start = centre.saturating_sub(window_chars / 2).min(total - window_chars);
    text.chars().skip(start).take(window_chars).collect()
}

/// The user message for one target of one chunk. It is also the cache input, so it contains
/// everything the output depends on.
fn user_prompt(target: Target, title: &str, chunks: &[Chunk], index: usize, window_chars: usize) -> String {
    let chunk = &chunks[index];
    let mut prompt = format!("Document title: {}\n", title.trim());
    if !chunk.heading_path.is_empty() {
        prompt.push_str(&format!("Section: {}\n", chunk.heading_path.join(" > ")));
    }
    if matches!(target, Target::Context | Target::Equations) {
        prompt.push_str(&format!("\n<section>\n{}\n</section>\n", section_window(chunks, index, window_chars)));
    }
    prompt.push_str(&format!("\n<passage>\n{}\n</passage>\n\n", chunk.text));
    prompt.push_str(match target {
        Target::Context => {
            "Write one or two plain sentences that situate the passage within the document, so that a search \
             for its topic finds it. Do not restate the passage."
        }
        Target::Equations => {
            "Say in plain words what the displayed equations in the passage compute or state: name the \
             quantity being defined or solved for and what it depends on, using the meanings the surrounding \
             text gives the symbols (for example: the reconstructed spectrum is a Wiener-filtered weighted sum \
             of the shifted component spectra). At most one sentence per equation and three in total. Do not \
             describe the section or the paper, and do not copy the LaTeX."
        }
        Target::Tables => {
            "Write one plain sentence saying what the table in the passage reports: its quantities, variables \
             and conditions."
        }
        Target::Figures => {
            "Write one plain sentence saying what the figure described by the caption in the passage shows."
        }
        Target::Elements => "",
    });
    prompt
}

/// The user message describing element `element` of chunk `index`: the title, the section and the
/// section window as context, then the element. It is also the cache input.
fn element_prompt(title: &str, chunks: &[Chunk], index: usize, element: usize, window_chars: usize) -> String {
    let chunk = &chunks[index];
    let Some(element) = chunk.elements.get(element) else {
        return String::new();
    };
    let mut prompt = format!("Document title: {}\n", title.trim());
    if !chunk.heading_path.is_empty() {
        prompt.push_str(&format!("Section: {}\n", chunk.heading_path.join(" > ")));
    }
    prompt.push_str(&format!("\n<section>\n{}\n</section>\n", section_window(chunks, index, window_chars)));
    let tag = element_tag(element);
    prompt.push_str(&format!("\n<{tag}>\n{}\n</{tag}>\n\n", element.content));
    prompt.push_str(match element.kind {
        RefKind::Equation => {
            "Say in plain words what the equation computes or states: name the quantity it defines or \
             solves for, what it depends on, and what its main symbols mean, as the section text defines \
             them. At most two sentences. Do not copy the LaTeX."
        }
        RefKind::Figure => {
            "Say in plain words what the figure with this caption shows: what is plotted or pictured, \
             against what, and the takeaway the section draws from it. At most two sentences."
        }
        RefKind::Table => {
            "Say in plain words what the table compares: its rows, columns and quantities, and the \
             takeaway the section draws from it. At most two sentences."
        }
    });
    prompt
}

const fn element_tag(element: &Element) -> &'static str {
    match element.kind {
        RefKind::Equation => "equation",
        RefKind::Figure => "figure",
        RefKind::Table => "table",
    }
}

/// One request of [`Enricher::enrich`]: a target of a chunk, or an element (chunk index, element
/// index) to describe.
#[derive(Debug, Clone, Copy)]
enum Item {
    Chunk(usize, Target),
    Element(usize, usize),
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
        let path = self.path_for(key);
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(path).ok()?;
            serde_json::from_slice::<Cached>(&bytes).ok().filter(|cached| !cached.output.is_empty())
        })
        .await
        .map_err(|error| EnrichError::Task(error.to_string()))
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
mod tests {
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
            bibliography: false,
            references: Vec::new(),
            enrichment: None,
            units: Vec::new(),
            elements: Vec::new(),
        }
    }

    fn config(server: &MockServer, targets: &[Target]) -> EnrichmentConfig {
        EnrichmentConfig {
            base_url: Url::parse(&server.url("/v1/")).expect("url"),
            model: "gemma".into(),
            api_key_env: None,
            targets: targets.to_vec(),
            window_chars: 6000,
            timeout: Duration::from_secs(5),
            concurrency: 4,
            prices: Prices::default(),
        }
    }

    fn enricher(server: &MockServer, targets: &[Target], dir: &Path, key: Option<&str>) -> Enricher {
        let mut enricher =
            Enricher::new(&config(server, targets), key.map(|key| SecretString::from(key.to_owned())), dir)
                .expect("enricher");
        enricher.retry_delays = [Duration::from_millis(1); 2];
        enricher
    }

    fn reply<'a>(server: &'a MockServer, content: &str) -> httpmock::Mock<'a> {
        server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions");
            then.status(200).json_body(json!({"choices": [{"message": {"role": "assistant", "content": content}}]}));
        })
    }

    #[test]
    fn targets_apply_by_block_type_and_skip_bibliography() {
        let prose = chunk("Text", &["text"], &[]);
        let equation = chunk("$$x$$", &["text", "equation"], &[]);
        let table = chunk("| a |", &["table"], &[]);
        let figure = chunk("Figure 1", &["chart"], &[]);
        let image = chunk("Figure 2", &["image"], &[]);
        let references = Chunk {
            bibliography: true,
            ..chunk("[1] A", &["ref_text", "equation"], &[])
        };
        assert!(Target::Context.applies_to(&prose) && !Target::Context.applies_to(&references));
        assert!(Target::Equations.applies_to(&equation) && !Target::Equations.applies_to(&prose));
        assert!(Target::Tables.applies_to(&table) && !Target::Tables.applies_to(&equation));
        assert!(Target::Figures.applies_to(&figure) && Target::Figures.applies_to(&image));
        assert!(!Target::Equations.applies_to(&references));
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
    fn section_window_covers_the_section_and_centres_when_truncated() {
        let chunks = vec![
            chunk("alpha", &["text"], &["A"]),
            chunk("beta", &["text"], &["B"]),
            chunk("gamma", &["text"], &["B"]),
            chunk("delta", &["text"], &["C"]),
        ];
        assert_eq!(section_window(&chunks, 2, 100), "beta\n\ngamma");
        assert_eq!(section_window(&chunks, 0, 100), "alpha");
        assert_eq!(section_window(&chunks, 1, 6).chars().count(), 6);
        let long = vec![
            chunk(&"a".repeat(50), &["text"], &[]),
            chunk(&"b".repeat(50), &["text"], &[]),
            chunk(&"c".repeat(50), &["text"], &[]),
        ];
        let window = section_window(&long, 1, 20);
        assert_eq!(window, "b".repeat(20), "centred on the second chunk");
    }

    #[test]
    fn prompts_carry_the_context_each_target_needs() {
        let chunks = vec![chunk("Body $$x$$", &["text", "equation"], &["2 Methods"])];
        let context = user_prompt(Target::Context, " A Paper ", &chunks, 0, 100);
        assert!(context.contains("Document title: A Paper") && context.contains("Section: 2 Methods"));
        assert!(context.contains("<section>") && context.contains("<passage>\nBody $$x$$"));
        let table = user_prompt(Target::Tables, "A Paper", &chunks, 0, 100);
        assert!(!table.contains("<section>"), "tables and figures use the passage only");
        assert_ne!(context, user_prompt(Target::Equations, "A Paper", &chunks, 0, 100));
    }

    #[tokio::test]
    async fn enriches_matching_chunks_with_bearer_key_and_strips_reasoning() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/chat/completions")
                .header("authorization", "Bearer secret")
                .body_includes(r#""temperature":0"#)
                .body_includes(r#""model":"gemma""#);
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
            chunk("$$x$$", &["equation"], &["1 Intro"]),
        ];
        let enriched = enricher(&server, &[Target::Context, Target::Equations], dir.path(), Some("secret"))
            .enrich("Paper", &mut chunks, 0, &NoProgress)
            .await
            .expect("enriches");
        assert_eq!(enriched.spent.priced.requests, 3);
        assert_eq!(enriched.spent.priced.unreported, 3, "the mock reports no usage");
        assert_eq!(enriched.usage[1], None, "no target applies to the bibliography");
        assert_eq!(enriched.usage[0], Some(EnrichmentUsage::default()), "known to be unknown");
        assert_eq!(
            enriched.stats,
            EnrichStats {
                requests: 3,
                cache_hits: 0
            }
        );
        mock.assert_calls(3);
        assert_eq!(chunks[0].enrichment.as_deref(), Some("It defines x."));
        assert_eq!(chunks[1].enrichment, None, "bibliography is not enriched");
        assert_eq!(
            chunks[2].enrichment.as_deref(),
            Some("It defines x. It defines x."),
            "context then equations, joined"
        );
    }

    #[tokio::test]
    async fn the_elements_target_describes_each_element_and_counts_for_its_chunk() {
        let server = MockServer::start();
        let equation = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions").body_includes("<equation>");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Defines the loss."}}]}));
        });
        let figure = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions").body_includes("<figure>");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Plots the error."}}]}));
        });
        let element = |kind: RefKind, content: &str| Element {
            kind,
            labels: Vec::new(),
            content: content.into(),
            anchor: String::new(),
            preceding: String::new(),
            image: None,
            page: 1,
            bbox: None,
            ordinal: 0,
            chunk_ordinal: 0,
            description: None,
        };
        let dir = tempfile::tempdir().expect("dir");
        let mut chunks = vec![
            Chunk {
                elements: vec![element(RefKind::Equation, "L = x^2")],
                ..chunk("The loss is $$L = x^2$$", &["text", "equation"], &["2 Model"])
            },
            Chunk {
                elements: vec![element(RefKind::Figure, "Figure 1. Error.")],
                ..chunk("Figure 1. Error.", &["image"], &["2 Model"])
            },
            Chunk {
                bibliography: true,
                elements: vec![element(RefKind::Table, "Table 9.")],
                ..chunk("[1] Ref", &["ref_text"], &["References"])
            },
        ];
        let enriched = enricher(&server, &[Target::Elements], dir.path(), None)
            .enrich("Paper", &mut chunks, 0, &NoProgress)
            .await
            .expect("enriches");
        equation.assert_calls(1);
        figure.assert_calls(1);
        assert_eq!(enriched.stats.requests, 2, "bibliography elements are not described");
        assert_eq!(chunks[0].elements[0].description.as_deref(), Some("Defines the loss."));
        assert_eq!(chunks[1].elements[0].description.as_deref(), Some("Plots the error."));
        assert_eq!(chunks[2].elements[0].description, None);
        assert!(chunks.iter().all(|chunk| chunk.enrichment.is_none()), "chunks get no enrichment text");
        assert!(enriched.usage[0].is_some() && enriched.usage[2].is_none(), "a description counts for its chunk");
    }

    #[tokio::test]
    async fn cached_outputs_send_no_request() {
        let server = MockServer::start();
        let mock = reply(&server, "Cached sentence.");
        let dir = tempfile::tempdir().expect("dir");
        let make = || vec![chunk("Prose", &["text"], &["1 Intro"])];
        let enricher = enricher(&server, &[Target::Context], dir.path(), None);
        let mut first = make();
        assert_eq!(enricher.enrich("Paper", &mut first, 0, &NoProgress).await.expect("first").stats.requests, 1);
        let mut second = make();
        let enriched = enricher.enrich("Paper", &mut second, 0, &NoProgress).await.expect("second");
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
        assert_eq!(enricher.enrich("Other paper", &mut other, 0, &NoProgress).await.expect("third").stats.requests, 1);
    }

    #[tokio::test]
    async fn endpoint_failures_and_empty_answers_are_errors_and_not_cached() {
        let server = MockServer::start();
        let mut failing = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions");
            then.status(500).body("model crashed");
        });
        let dir = tempfile::tempdir().expect("dir");
        let enricher = enricher(&server, &[Target::Context], dir.path(), None);
        let mut chunks = vec![chunk("Prose", &["text"], &[])];
        let error = enricher.enrich("Paper", &mut chunks, 0, &NoProgress).await.expect_err("fails");
        assert!(error.to_string().contains("500") && error.to_string().contains("model crashed"), "{error}");
        assert_eq!(chunks[0].enrichment, None);
        failing.assert_calls(3);
        failing.delete();

        let mut rejected = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions");
            then.status(400).body("no such model");
        });
        assert!(enricher.enrich("Paper", &mut chunks, 0, &NoProgress).await.is_err());
        rejected.assert_calls(1);
        rejected.delete();

        reply(&server, "<think>only thoughts</think>");
        let error = enricher.enrich("Paper", &mut chunks, 0, &NoProgress).await.expect_err("empty");
        assert!(matches!(error, EnrichError::Response(_)), "{error}");
        assert!(!dir.path().join("enrichment").exists(), "nothing was cached");
    }

    #[tokio::test]
    async fn cache_entries_keep_the_usage_of_their_request() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions");
            then.status(200).json_body(json!({"choices": [{"message": {"content": "Note."}}],
                "usage": {"prompt_tokens": 120, "completion_tokens": 8, "cost": 0.001,
                          "prompt_tokens_details": {"cached_tokens": 100, "cache_write_tokens": 15}}}));
        });
        let dir = tempfile::tempdir().expect("dir");
        let enricher = enricher(&server, &[Target::Context, Target::Equations], dir.path(), None);
        let make = || vec![chunk("$$x$$", &["text", "equation"], &["1 Intro"])];
        let mut first = make();
        let requested = enricher.enrich("Paper", &mut first, 0, &NoProgress).await.expect("requested");
        let expected = EnrichmentUsage {
            input_tokens: Some(240),
            cached_input_tokens: 200,
            cache_write_tokens: 30,
            output_tokens: Some(16),
            cost: Some(0.002),
        };
        assert_eq!(requested.usage, [Some(expected)], "both targets of the chunk, summed");
        assert_eq!(requested.spent.charged.input_tokens, 240);
        assert_eq!(
            (requested.spent.charged.cached_input_tokens, requested.spent.charged.cache_write_tokens),
            (200, 30)
        );
        assert_eq!(requested.spent.charged_cost, 0.002);
        let mut second = make();
        let cached = enricher.enrich("Paper", &mut second, 0, &NoProgress).await.expect("cached");
        assert_eq!(cached.usage, requested.usage, "a hit records what the output cost to make");
        assert!(cached.spent.is_empty());
        mock.assert_calls(2);

        // An entry written before usage was recorded is not read.
        for entry in std::fs::read_dir(dir.path().join("enrichment")).expect("dir") {
            std::fs::write(entry.expect("entry").path(), r#"{"output": "Old."}"#).expect("rewrites");
        }
        let mut third = make();
        let again = enricher.enrich("Paper", &mut third, 0, &NoProgress).await.expect("again");
        assert_eq!(again.stats.requests, 2);
    }

    #[test]
    fn cache_key_depends_on_every_input() {
        let server = MockServer::start();
        let dir = tempfile::tempdir().expect("dir");
        let base = enricher(&server, &[Target::Context], dir.path(), None);
        let key = base.cache_key(Target::Context, "input");
        assert_eq!(key.len(), 64);
        assert_eq!(key, base.cache_key(Target::Context, "input"));
        assert_ne!(key, base.cache_key(Target::Tables, "input"));
        assert_ne!(key, base.cache_key(Target::Context, "other"));
        let mut changed = config(&server, &[Target::Context]);
        changed.window_chars = 10;
        let narrower = Enricher::new(&changed, None, dir.path()).expect("enricher");
        assert_ne!(key, narrower.cache_key(Target::Context, "input"));
        changed.window_chars = 6000;
        changed.model = "other".into();
        let other = Enricher::new(&changed, None, dir.path()).expect("enricher");
        assert_ne!(key, other.cache_key(Target::Context, "input"));
    }

    #[tokio::test]
    async fn requests_in_flight_stay_within_the_limit_shared_by_all_attachments() {
        const DELAY: Duration = Duration::from_millis(150);
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/chat/completions");
            then.status(200).delay(DELAY).json_body(json!({"choices": [{"message": {"content": "Note."}}]}));
        });
        let dir = tempfile::tempdir().expect("dir");
        let mut limited = config(&server, &[Target::Context]);
        limited.concurrency = 2;
        let enricher = Enricher::new(&limited, None, dir.path()).expect("enricher");
        let make = |prefix: &str| (0..4).map(|n| chunk(&format!("{prefix} {n}"), &["text"], &[])).collect::<Vec<_>>();
        let (mut first, mut second) = (make("first"), make("second"));
        let started = std::time::Instant::now();
        let (a, b) = tokio::join!(
            enricher.enrich("Paper", &mut first, 0, &NoProgress),
            enricher.enrich("Paper", &mut second, 1, &NoProgress)
        );
        let elapsed = started.elapsed();
        assert_eq!(a.expect("first").stats.requests + b.expect("second").stats.requests, 8);
        mock.assert_calls(8);
        assert!(elapsed >= DELAY * 4, "at most two requests in flight: {elapsed:?}");
        assert!(elapsed < DELAY * 8, "requests overlap: {elapsed:?}");
    }

    #[tokio::test]
    async fn concurrent_requests_keep_chunk_and_target_order() {
        let server = MockServer::start();
        for (passage, answer, delay) in [("one", "First.", 120), ("two", "Second.", 10), ("three", "Third.", 60)] {
            server.mock(move |when, then| {
                when.method(POST).path("/v1/chat/completions").body_includes(format!("<passage>\\n{passage}\\n"));
                then.status(200)
                    .delay(Duration::from_millis(delay))
                    .json_body(json!({"choices": [{"message": {"content": answer}}]}));
            });
        }
        let dir = tempfile::tempdir().expect("dir");
        let mut chunks =
            vec![chunk("one", &["text"], &["A"]), chunk("two", &["text"], &["B"]), chunk("three", &["text"], &["C"])];
        let stats = enricher(&server, &[Target::Context], dir.path(), None)
            .enrich("Paper", &mut chunks, 0, &NoProgress)
            .await
            .expect("enriches");
        assert_eq!(stats.stats.requests, 3);
        let enrichments: Vec<_> = chunks.iter().map(|chunk| chunk.enrichment.as_deref()).collect();
        assert_eq!(enrichments, [Some("First."), Some("Second."), Some("Third.")]);
    }
}
