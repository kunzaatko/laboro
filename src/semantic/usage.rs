//! Model usage: what providers report, its attribution to points, and its price.
//!
//! Clients turn each response's `usage` into [`Reported`] quantities; a [`Tally`] sums them per
//! endpoint, keeping requests with a provider-reported cost apart from those priced from the
//! configuration. Quantities are recorded and priced only when reported ([`Prices::cost`]), so a
//! price change re-prices history and a missing price leaves the cost unknown, never zero.
//! [`split`] attributes a batch's tokens to its inputs in proportion to their length, which gives
//! each point its share ([`VectorUsage`], [`EnrichmentUsage`]). A [`Ledger`] groups tallies by
//! index or profile, vector and endpoint for reports and the usage log. Everything here is pure.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a model call does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    /// An `/embeddings` request.
    #[default]
    Embedding,
    /// A `/chat/completions` request of an `[enrichment.TARGET]`.
    Enrichment,
    /// A `/rerank` request.
    Rerank,
}

impl Kind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Embedding => "embedding",
            Self::Enrichment => "enrichment",
            Self::Rerank => "rerank",
        }
    }
}

/// What one response reported; `None` where the response carried no such field.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Reported {
    /// Embedding and prompt tokens; rerank tokens.
    pub(crate) input_tokens: Option<u64>,
    /// Tokens of the images of an embedding request; not part of `input_tokens`.
    pub(crate) image_tokens: Option<u64>,
    /// Prompt tokens read from the provider's prompt cache, part of `input_tokens`.
    pub(crate) cached_input_tokens: Option<u64>,
    /// Prompt tokens written to the provider's prompt cache, part of `input_tokens`.
    pub(crate) cache_write_tokens: Option<u64>,
    /// Completion tokens of a chat response.
    pub(crate) output_tokens: Option<u64>,
    /// Rerank search units.
    pub(crate) searches: Option<u64>,
    /// The provider's own cost (OpenRouter's `usage.cost`).
    pub(crate) cost: Option<f64>,
}

fn count_at(value: &Value, pointer: &str) -> Option<u64> {
    let found = value.pointer(pointer)?;
    // Some servers send integral counts as floats.
    found.as_u64().or_else(|| found.as_f64().filter(|count| *count >= 0.0 && count.fract() == 0.0).map(|c| c as u64))
}

fn cost_at(value: &Value, pointer: &str) -> Option<f64> {
    value.pointer(pointer)?.as_f64().filter(|cost| cost.is_finite() && *cost >= 0.0)
}

impl Reported {
    /// An `/embeddings` response: `usage.prompt_tokens` (else `usage.total_tokens`) and `usage.cost`.
    /// A count of 0 is not reported: a request that embedded something used tokens.
    pub(crate) fn embedding(response: &Value) -> Self {
        Self {
            input_tokens: count_at(response, "/usage/prompt_tokens")
                .filter(|tokens| *tokens > 0)
                .or_else(|| count_at(response, "/usage/total_tokens").filter(|tokens| *tokens > 0)),
            cost: cost_at(response, "/usage/cost"),
            ..Self::default()
        }
    }

    /// The usage of an embedding request whose inputs were all images: its tokens are image
    /// tokens.
    pub(crate) fn as_images(self) -> Self {
        Self {
            image_tokens: self.input_tokens,
            input_tokens: None,
            ..self
        }
    }

    /// A `/chat/completions` response: `usage.prompt_tokens` with its
    /// `prompt_tokens_details.cached_tokens` and `cache_write_tokens`, `usage.completion_tokens`
    /// and `usage.cost`.
    pub(crate) fn chat(response: &Value) -> Self {
        Self {
            input_tokens: count_at(response, "/usage/prompt_tokens"),
            cached_input_tokens: count_at(response, "/usage/prompt_tokens_details/cached_tokens"),
            cache_write_tokens: count_at(response, "/usage/prompt_tokens_details/cache_write_tokens"),
            output_tokens: count_at(response, "/usage/completion_tokens"),
            cost: cost_at(response, "/usage/cost"),
            ..Self::default()
        }
    }

    /// A `/rerank` response: `meta.billed_units.search_units` (Cohere) or `usage.search_units`
    /// (OpenRouter), `usage.total_tokens` (Jina, Voyage, llama.cpp, OpenRouter), and `usage.cost`.
    pub(crate) fn rerank(response: &Value) -> Self {
        Self {
            input_tokens: count_at(response, "/usage/total_tokens"),
            searches: count_at(response, "/meta/billed_units/search_units")
                .or_else(|| count_at(response, "/usage/search_units")),
            cost: cost_at(response, "/usage/cost"),
            ..Self::default()
        }
    }
}

/// Summed quantities of requests (or of recorded point shares).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Quantities {
    pub(crate) requests: u64,
    pub(crate) input_tokens: u64,
    /// Embedding tokens of images, priced apart from `input_tokens`.
    #[serde(default)]
    pub(crate) image_tokens: u64,
    /// Of `input_tokens`: read from the provider's prompt cache.
    #[serde(default)]
    pub(crate) cached_input_tokens: u64,
    /// Of `input_tokens`: written to the provider's prompt cache.
    #[serde(default)]
    pub(crate) cache_write_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) searches: u64,
    /// Requests whose response reported no token count: their tokens are unknown.
    pub(crate) unreported: u64,
}

impl Quantities {
    fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.input_tokens += other.input_tokens;
        self.image_tokens += other.image_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.cache_write_tokens += other.cache_write_tokens;
        self.output_tokens += other.output_tokens;
        self.searches += other.searches;
        self.unreported += other.unreported;
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Usage of one endpoint, summed. Requests whose provider reported a cost are kept apart: their
/// cost is used as is, the others are priced from the configuration when reported.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Tally {
    /// Requests without a provider cost.
    pub(crate) priced: Quantities,
    /// Requests with a provider cost.
    pub(crate) charged: Quantities,
    /// The sum of the provider costs of `charged`.
    pub(crate) charged_cost: f64,
}

impl Tally {
    /// One request's usage. A rerank request without reported search units counts as one search.
    pub(crate) fn of(kind: Kind, reported: &Reported) -> Self {
        let mut quantities = Quantities {
            requests: 1,
            input_tokens: reported.input_tokens.unwrap_or(0),
            image_tokens: reported.image_tokens.unwrap_or(0),
            cached_input_tokens: reported.cached_input_tokens.unwrap_or(0),
            cache_write_tokens: reported.cache_write_tokens.unwrap_or(0),
            output_tokens: reported.output_tokens.unwrap_or(0),
            ..Quantities::default()
        };
        let tokens_known = match kind {
            Kind::Enrichment => reported.input_tokens.is_some() && reported.output_tokens.is_some(),
            Kind::Embedding => reported.input_tokens.is_some() || reported.image_tokens.is_some(),
            Kind::Rerank => reported.input_tokens.is_some(),
        };
        if !tokens_known {
            quantities.unreported = 1;
        }
        if kind == Kind::Rerank {
            quantities.searches = reported.searches.unwrap_or(1);
        }
        Self::split_by_cost(quantities, reported.cost)
    }

    /// A point's recorded vector share, counted as one entry.
    pub(crate) fn of_vector(share: &VectorUsage) -> Self {
        let mut tally = Self::of_share(share.tokens.or(share.image_tokens.map(|_| 0)), None, share.cost);
        let quantities = if tally.has_reported_cost() {
            &mut tally.charged
        } else {
            &mut tally.priced
        };
        quantities.image_tokens = share.image_tokens.unwrap_or(0);
        tally
    }

    /// A point's recorded share, counted as one entry.
    pub(crate) fn of_share(input_tokens: Option<u64>, output_tokens: Option<u64>, cost: Option<f64>) -> Self {
        let quantities = Quantities {
            requests: 1,
            input_tokens: input_tokens.unwrap_or(0),
            output_tokens: output_tokens.unwrap_or(0),
            unreported: u64::from(input_tokens.is_none()),
            ..Quantities::default()
        };
        Self::split_by_cost(quantities, cost)
    }

    /// A point's recorded enrichment share, counted as the requests it sums. Its tokens are unknown
    /// unless both counts are.
    fn of_enrichment(share: &EnrichmentUsage) -> Self {
        let input = share.input_tokens.filter(|_| share.output_tokens.is_some());
        let mut tally = Self::of_share(input, share.output_tokens, share.cost);
        let quantities = if tally.has_reported_cost() {
            &mut tally.charged
        } else {
            &mut tally.priced
        };
        quantities.cached_input_tokens = share.cached_input_tokens;
        quantities.cache_write_tokens = share.cache_write_tokens;
        quantities.requests = share.requests.max(1);
        quantities.unreported *= quantities.requests;
        tally
    }

    fn split_by_cost(quantities: Quantities, cost: Option<f64>) -> Self {
        match cost {
            Some(cost) => Self {
                charged: quantities,
                charged_cost: cost,
                ..Self::default()
            },
            None => Self {
                priced: quantities,
                ..Self::default()
            },
        }
    }

    pub(crate) fn add(&mut self, other: &Self) {
        self.priced.add(&other.priced);
        self.charged.add(&other.charged);
        self.charged_cost += other.charged_cost;
    }

    /// Every quantity, whoever priced it.
    pub(crate) fn total(&self) -> Quantities {
        let mut total = self.priced;
        total.add(&self.charged);
        total
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.priced.is_empty() && self.charged.is_empty()
    }

    /// Whether some of the cost was reported by the provider.
    pub(crate) fn has_reported_cost(&self) -> bool {
        self.charged.requests > 0
    }
}

/// Configured prices of one endpoint, in US dollars. Prices are validated finite
/// and non-negative, which makes them totally ordered.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Prices {
    /// Embedding, prompt or rerank tokens.
    pub(crate) per_million_input_tokens: Option<f64>,
    /// Embedding tokens of images; the input price when unset.
    pub(crate) per_million_image_tokens: Option<f64>,
    /// Completion tokens.
    pub(crate) per_million_output_tokens: Option<f64>,
    /// Prompt tokens read from the provider's cache; the input price when unset.
    pub(crate) per_million_cached_input_tokens: Option<f64>,
    /// Prompt tokens written to the provider's cache; the input price when unset.
    pub(crate) per_million_cache_write_tokens: Option<f64>,
    /// Rerank searches.
    pub(crate) per_thousand_searches: Option<f64>,
}

impl Eq for Prices {}

impl Prices {
    /// The cost of `quantities` (requests without a provider cost), or `None` when a needed price
    /// is not configured or a priced token count is unknown. Nothing costs nothing.
    fn price(&self, kind: Kind, quantities: &Quantities) -> Option<f64> {
        if quantities.is_empty() {
            return Some(0.0);
        }
        let tokens = |count: u64, price: Option<f64>| -> Option<f64> {
            if count == 0 && quantities.unreported == 0 {
                return Some(0.0);
            }
            (quantities.unreported == 0).then_some(())?;
            price.map(|price| count as f64 * price / 1_000_000.0)
        };
        match kind {
            Kind::Embedding => Some(
                tokens(quantities.input_tokens, self.per_million_input_tokens)?
                    + tokens(quantities.image_tokens, self.per_million_image_tokens.or(self.per_million_input_tokens))?,
            ),
            Kind::Enrichment => {
                // Cached and written prompt tokens are parts of the prompt tokens.
                let (cached, written) = (quantities.cached_input_tokens, quantities.cache_write_tokens);
                let uncached = quantities.input_tokens.saturating_sub(cached.saturating_add(written));
                let input = self.per_million_input_tokens;
                Some(
                    tokens(uncached, input)?
                        + tokens(cached, self.per_million_cached_input_tokens.or(input))?
                        + tokens(written, self.per_million_cache_write_tokens.or(input))?
                        + tokens(quantities.output_tokens, self.per_million_output_tokens)?,
                )
            }
            // Providers bill searches or tokens; both may be configured.
            Kind::Rerank => {
                if self.per_thousand_searches.is_none() && self.per_million_input_tokens.is_none() {
                    return None;
                }
                let searches =
                    self.per_thousand_searches.map_or(0.0, |price| quantities.searches as f64 * price / 1000.0);
                let tokens = match self.per_million_input_tokens {
                    Some(price) => tokens(quantities.input_tokens, Some(price))?,
                    None => 0.0,
                };
                Some(searches + tokens)
            }
        }
    }

    /// The cost of a tally: provider costs as reported, the rest priced. `None` when the rest
    /// cannot be priced (`prices` absent or incomplete).
    pub(crate) fn cost(prices: Option<&Self>, kind: Kind, tally: &Tally) -> Option<f64> {
        let priced = if tally.priced.is_empty() {
            0.0
        } else {
            prices?.price(kind, &tally.priced)?
        };
        Some(priced + tally.charged_cost)
    }
}

/// Splits `total` over `weights` in proportion, by largest remainder, so that the shares sum to
/// `total`. All-zero weights split evenly.
pub(crate) fn split(total: u64, weights: &[u64]) -> Vec<u64> {
    if weights.is_empty() {
        return Vec::new();
    }
    let even = vec![1; weights.len()];
    let weights = if weights.iter().all(|weight| *weight == 0) {
        &even
    } else {
        weights
    };
    let sum: u128 = weights.iter().map(|weight| u128::from(*weight)).sum();
    let mut shares: Vec<u64> = Vec::with_capacity(weights.len());
    let mut remainders: Vec<(u128, usize)> = Vec::with_capacity(weights.len());
    for (position, weight) in weights.iter().enumerate() {
        let product = u128::from(total) * u128::from(*weight);
        shares.push(u64::try_from(product / sum).unwrap_or(u64::MAX));
        remainders.push((product % sum, position));
    }
    let left = total.saturating_sub(shares.iter().sum());
    // Largest remainder first; ties go to the earlier input.
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, position) in remainders.into_iter().take(usize::try_from(left).unwrap_or(usize::MAX)) {
        shares[position] += 1;
    }
    shares
}

/// What one dense vector of a point cost to make: `index.usage.vectors.NAME`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct VectorUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tokens: Option<u64>,
    /// Tokens of an image vector's image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) image_tokens: Option<u64>,
    /// The provider-reported cost share; absent unless the provider reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cost: Option<f64>,
}

impl VectorUsage {
    pub(crate) const fn is_known(&self) -> bool {
        self.tokens.is_some() || self.image_tokens.is_some() || self.cost.is_some()
    }

    /// Each input's share of one request's usage, in proportion to its length in characters (of
    /// an image, its data URL).
    pub(crate) fn shares(reported: &Reported, texts: &[String]) -> Vec<Self> {
        let weights: Vec<u64> = texts.iter().map(|text| text.chars().count() as u64).collect();
        let tokens = reported.input_tokens.map(|total| split(total, &weights));
        let images = reported.image_tokens.map(|total| split(total, &weights));
        let sum: u64 = weights.iter().sum();
        (0..texts.len())
            .map(|position| Self {
                tokens: tokens.as_ref().map(|tokens| tokens[position]),
                image_tokens: images.as_ref().map(|tokens| tokens[position]),
                cost: reported.cost.map(|cost| {
                    if sum == 0 {
                        cost / texts.len() as f64
                    } else {
                        cost * weights[position] as f64 / sum as f64
                    }
                }),
            })
            .collect()
    }
}

/// What one enrichment target of a chunk cost: an entry of `index.usage.enrichment`, summed over
/// the target's outputs (the chunk's context note or its elements' descriptions). A count is
/// known only when every output's is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct EnrichmentUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) input_tokens: Option<u64>,
    /// Of `input_tokens`: read from the provider's prompt cache; absent (zero) when none were or
    /// the provider does not say.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) cached_input_tokens: u64,
    /// Of `input_tokens`: written to the provider's prompt cache.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) cache_write_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cost: Option<f64>,
    /// The requests summed; absent (counted as one) in usage recorded before 0.21.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) requests: u64,
}

impl EnrichmentUsage {
    pub(crate) fn of(reported: &Reported) -> Self {
        Self {
            input_tokens: reported.input_tokens,
            cached_input_tokens: reported.cached_input_tokens.unwrap_or(0),
            cache_write_tokens: reported.cache_write_tokens.unwrap_or(0),
            output_tokens: reported.output_tokens,
            cost: reported.cost,
            requests: 1,
        }
    }

    pub(crate) fn plus(&self, other: &Self) -> Self {
        let both = |a: Option<u64>, b: Option<u64>| Some(a? + b?);
        Self {
            input_tokens: both(self.input_tokens, other.input_tokens),
            cached_input_tokens: self.cached_input_tokens + other.cached_input_tokens,
            cache_write_tokens: self.cache_write_tokens + other.cache_write_tokens,
            output_tokens: both(self.output_tokens, other.output_tokens),
            cost: self.cost.zip(other.cost).map(|(a, b)| a + b),
            requests: self.requests.max(1) + other.requests.max(1),
        }
    }

    pub(crate) const fn is_known(&self) -> bool {
        self.input_tokens.is_some() || self.output_tokens.is_some() || self.cost.is_some()
    }
}

/// The `index.usage` payload member of a point: known vector shares by vector name, and the
/// chunk's known enrichment by target.
pub(crate) fn point_usage(
    vectors: &BTreeMap<String, VectorUsage>,
    enrichment: &BTreeMap<crate::semantic::enrich::Target, EnrichmentUsage>,
) -> Value {
    let known: serde_json::Map<String, Value> = vectors
        .iter()
        .filter(|(_, usage)| usage.is_known())
        .filter_map(|(name, usage)| Some((name.clone(), serde_json::to_value(usage).ok()?)))
        .collect();
    let mut root = serde_json::Map::new();
    root.insert("vectors".into(), Value::Object(known));
    let targets: serde_json::Map<String, Value> = enrichment
        .iter()
        .filter(|(_, usage)| usage.is_known())
        .filter_map(|(target, usage)| Some((target.as_str().to_owned(), serde_json::to_value(usage).ok()?)))
        .collect();
    if !targets.is_empty() {
        root.insert("enrichment".into(), Value::Object(targets));
    }
    Value::Object(root)
}

/// Where a tally belongs in a report: indexing requests by index and vector, search requests by
/// profile (and its index), and endpoint-level requests (dimension probes) by neither.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct Key {
    pub(crate) profile: Option<String>,
    pub(crate) index: Option<String>,
    /// The vector of an embedding request while indexing.
    pub(crate) vector: Option<String>,
    pub(crate) kind: Kind,
    /// The `[embeddings.NAME]` or `[rerankers.NAME]` name, or `enrichment`.
    pub(crate) endpoint: String,
    pub(crate) model: String,
}

/// Tallies by key: what a command run or a tool call requested from providers.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Ledger {
    pub(crate) entries: BTreeMap<Key, Tally>,
}

impl Ledger {
    pub(crate) fn record(&mut self, key: Key, tally: &Tally) {
        if !tally.is_empty() {
            self.entries.entry(key).or_default().add(tally);
        }
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        for (key, tally) in &other.entries {
            self.record(key.clone(), tally);
        }
    }

    /// The JSON `usage` object of a command's output.
    pub(crate) fn report(&self, prices: &PriceBook) -> UsageReport {
        let entries: Vec<UsageEntry> =
            self.entries.iter().map(|(key, tally)| UsageEntry::new(key, tally, prices.cost(key, tally))).collect();
        UsageReport {
            cost: entries.iter().map(|entry| entry.cost).sum(),
            entries,
        }
    }
}

/// What a run spent, as `--json` outputs carry it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct UsageReport {
    /// In US dollars: the sum of the entries' costs; null when one is unknown.
    pub(crate) cost: Option<f64>,
    pub(crate) entries: Vec<UsageEntry>,
}

/// One endpoint's usage in a report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct UsageEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) index: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) vector: Option<String>,
    pub(crate) kind: Kind,
    pub(crate) endpoint: String,
    pub(crate) model: String,
    pub(crate) requests: u64,
    /// Embedding and rerank tokens; null when no response reported them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tokens: Option<Option<u64>>,
    /// Embedding tokens of images; absent when none were embedded.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) image_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) input_tokens: Option<Option<u64>>,
    /// Of `input_tokens`: read from the provider's prompt cache; absent when none were.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) cached_input_tokens: u64,
    /// Of `input_tokens`: written to the provider's prompt cache; absent when none were.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) cache_write_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) output_tokens: Option<Option<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) searches: Option<u64>,
    /// Requests whose response reported no token count.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) unreported: u64,
    /// Provider-reported costs plus the rest priced from the configuration; null when a needed
    /// price is not configured.
    pub(crate) cost: Option<f64>,
    /// The provider-reported part of `cost`, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reported_cost: Option<f64>,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl UsageEntry {
    pub(crate) fn new(key: &Key, tally: &Tally, cost: Option<f64>) -> Self {
        let total = tally.total();
        let known = |count: u64| (total.unreported < total.requests).then_some(count);
        let (tokens, input_tokens, output_tokens) = match key.kind {
            Kind::Enrichment => (None, Some(known(total.input_tokens)), Some(known(total.output_tokens))),
            Kind::Embedding | Kind::Rerank => (Some(known(total.input_tokens)), None, None),
        };
        Self {
            profile: key.profile.clone(),
            index: key.index.clone(),
            vector: key.vector.clone(),
            kind: key.kind,
            endpoint: key.endpoint.clone(),
            model: key.model.clone(),
            requests: total.requests,
            tokens,
            image_tokens: total.image_tokens,
            input_tokens,
            cached_input_tokens: total.cached_input_tokens,
            cache_write_tokens: total.cache_write_tokens,
            output_tokens,
            searches: (key.kind == Kind::Rerank).then_some(total.searches),
            unreported: total.unreported,
            cost,
            reported_cost: tally.has_reported_cost().then_some(tally.charged_cost),
        }
    }
}

/// Configured prices by kind and endpoint name, with the model they were configured for: a price
/// applies only to usage of that model.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PriceBook {
    pub(crate) prices: BTreeMap<(Kind, String), (String, Prices)>,
}

impl PriceBook {
    /// The prices of `endpoint` for `model`, when configured.
    pub(crate) fn prices(&self, kind: Kind, endpoint: &str, model: &str) -> Option<&Prices> {
        self.prices
            .get(&(kind, endpoint.to_owned()))
            .filter(|(configured, _)| configured == model)
            .map(|(_, prices)| prices)
    }

    pub(crate) fn cost(&self, key: &Key, tally: &Tally) -> Option<f64> {
        Prices::cost(self.prices(key.kind, &key.endpoint, &key.model), key.kind, tally)
    }
}

/// What an index's points record in `index.usage`, summed: what the index cost to make.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Recorded {
    /// Shares of attachment-level vectors (chunk and element levels), by vector name; one
    /// entry per point.
    pub(crate) chunk_vectors: BTreeMap<String, Tally>,
    /// Shares of document-level vectors, by vector name; one entry per point.
    pub(crate) document_vectors: BTreeMap<String, Tally>,
    /// Enrichment shares by target; one entry per point and target.
    pub(crate) enrichment: BTreeMap<String, Tally>,
    /// Attachments whose points record usage, with the highest page of their points.
    pub(crate) pages: BTreeMap<String, u64>,
    /// Document points that record usage.
    pub(crate) documents: u64,
    /// Points written before usage was recorded.
    pub(crate) unrecorded: u64,
}

impl Recorded {
    /// Adds one point's payload (`index.level`, `index.usage`, the attachment key, its pages).
    pub(crate) fn add(&mut self, payload: &Value) {
        let Some(usage) = payload.pointer("/index/usage").filter(|usage| usage.is_object()) else {
            self.unrecorded += 1;
            return;
        };
        let vectors = if payload.pointer("/index/level").and_then(Value::as_str) == Some("document") {
            self.documents += 1;
            &mut self.document_vectors
        } else {
            if let Some(key) = payload.pointer("/zotero/attachment/key").and_then(Value::as_str) {
                let page = crate::semantic::index::point_pages(payload).into_iter().max().map_or(0, u64::from);
                let pages = self.pages.entry(key.to_owned()).or_default();
                *pages = (*pages).max(page);
            }
            &mut self.chunk_vectors
        };
        for (name, share) in usage.get("vectors").and_then(Value::as_object).into_iter().flatten() {
            if let Ok(share) = serde_json::from_value::<VectorUsage>(share.clone())
                && share.is_known()
            {
                vectors.entry(name.clone()).or_default().add(&Tally::of_vector(&share));
            }
        }
        for (target, share) in usage.get("enrichment").and_then(Value::as_object).into_iter().flatten() {
            if let Ok(share) = serde_json::from_value::<EnrichmentUsage>(share.clone())
                && share.is_known()
            {
                self.enrichment.entry(target.clone()).or_default().add(&Tally::of_enrichment(&share));
            }
        }
    }

    /// The pages the recorded attachments span.
    pub(crate) fn total_pages(&self) -> u64 {
        self.pages.values().sum()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::semantic::enrich::Target;

    #[test]
    fn split_follows_the_weights_and_sums_to_the_total() {
        assert_eq!(split(40, &[100, 100, 200]), [10, 10, 20], "the spec's example");
        assert_eq!(split(10, &[1, 1, 1]), [4, 3, 3], "ties go to the earlier input");
        assert_eq!(split(7, &[0, 0]), [4, 3], "zero weights split evenly");
        assert_eq!(split(0, &[5, 9]), [0, 0]);
        assert!(split(3, &[]).is_empty());
        let shares = split(1001, &[3, 7, 11, 13, 17]);
        assert_eq!(shares.iter().sum::<u64>(), 1001);
        assert_eq!(shares, [59, 137, 216, 255, 334]);
        assert_eq!(split(u64::MAX, &[u64::MAX, 1]).iter().sum::<u64>(), u64::MAX, "no overflow");
    }

    #[test]
    fn responses_are_read_tolerantly() {
        let embedding = Reported::embedding(&json!({"usage": {"prompt_tokens": 14, "total_tokens": 14}}));
        assert_eq!(embedding.input_tokens, Some(14));
        assert_eq!(Reported::embedding(&json!({"usage": {"total_tokens": 9}})).input_tokens, Some(9));
        assert_eq!(Reported::embedding(&json!({"data": []})), Reported::default(), "no usage");
        let zero = Reported::embedding(&json!({"usage": {"prompt_tokens": 0, "total_tokens": 0, "cost": 0.001}}));
        assert_eq!((zero.input_tokens, zero.cost), (None, Some(0.001)), "a count of 0 is not reported");
        let openrouter = Reported::embedding(&json!({"usage": {"prompt_tokens": 5.0, "cost": 0.0004}}));
        assert_eq!((openrouter.input_tokens, openrouter.cost), (Some(5), Some(0.0004)));
        assert_eq!(Reported::embedding(&json!({"usage": {"prompt_tokens": "x", "cost": -1}})), Reported::default());
        let chat = Reported::chat(&json!({"usage": {"prompt_tokens": 100, "completion_tokens": 20}}));
        assert_eq!((chat.input_tokens, chat.output_tokens), (Some(100), Some(20)));
        assert_eq!((chat.cached_input_tokens, chat.cache_write_tokens), (None, None), "no prompt token details");
        let cached = Reported::chat(&json!({"usage": {"prompt_tokens": 100, "completion_tokens": 20,
            "prompt_tokens_details": {"cached_tokens": 60, "cache_write_tokens": 30, "audio_tokens": 0}}}));
        assert_eq!((cached.cached_input_tokens, cached.cache_write_tokens), (Some(60), Some(30)));
        let tally = Tally::of(Kind::Enrichment, &cached);
        assert_eq!(
            (tally.priced.input_tokens, tally.priced.cached_input_tokens, tally.priced.cache_write_tokens),
            (100, 60, 30)
        );
        let cohere = Reported::rerank(&json!({"meta": {"billed_units": {"search_units": 1}}}));
        assert_eq!((cohere.searches, cohere.input_tokens), (Some(1), None));
        assert_eq!(Reported::rerank(&json!({"usage": {"total_tokens": 300}})).input_tokens, Some(300));
    }

    #[test]
    fn tallies_keep_provider_costs_apart_and_count_unknown_usage() {
        let mut tally = Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(10),
                ..Reported::default()
            },
        );
        tally.add(&Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(5),
                cost: Some(0.5),
                ..Reported::default()
            },
        ));
        tally.add(&Tally::of(Kind::Embedding, &Reported::default()));
        assert_eq!(tally.total().requests, 3);
        assert_eq!(tally.total().input_tokens, 15);
        assert_eq!(tally.priced.unreported, 1);
        assert_eq!(tally.charged.input_tokens, 5);
        assert!(tally.has_reported_cost());
        let rerank = Tally::of(Kind::Rerank, &Reported::default());
        assert_eq!(rerank.priced.searches, 1, "a rerank request is one search unless reported");
    }

    #[test]
    fn costs_need_their_prices_and_use_provider_costs_as_is() {
        let embedding = Prices {
            per_million_input_tokens: Some(0.02),
            ..Prices::default()
        };
        let tokens = |count| {
            Tally::of(
                Kind::Embedding,
                &Reported {
                    input_tokens: Some(count),
                    ..Reported::default()
                },
            )
        };
        let cost = Prices::cost(Some(&embedding), Kind::Embedding, &tokens(2_000_000)).expect("priced");
        assert!((cost - 0.04).abs() < 1e-12);
        assert_eq!(Prices::cost(None, Kind::Embedding, &tokens(1)), None, "no price: unknown");
        assert_eq!(Prices::cost(None, Kind::Embedding, &Tally::default()), Some(0.0), "nothing costs nothing");
        let unknown = Tally::of(Kind::Embedding, &Reported::default());
        assert_eq!(Prices::cost(Some(&embedding), Kind::Embedding, &unknown), None, "unknown tokens");
        let charged = Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(5),
                cost: Some(0.0004),
                ..Reported::default()
            },
        );
        assert_eq!(Prices::cost(None, Kind::Embedding, &charged), Some(0.0004), "provider cost needs no price");

        let chat = Tally::of(
            Kind::Enrichment,
            &Reported {
                input_tokens: Some(1_000_000),
                output_tokens: Some(500_000),
                ..Reported::default()
            },
        );
        let input_only = Prices {
            per_million_input_tokens: Some(0.1),
            ..Prices::default()
        };
        assert_eq!(Prices::cost(Some(&input_only), Kind::Enrichment, &chat), None, "output price missing");
        let both = Prices {
            per_million_output_tokens: Some(0.4),
            ..input_only
        };
        let cost = Prices::cost(Some(&both), Kind::Enrichment, &chat).expect("priced");
        assert!((cost - 0.3).abs() < 1e-12);

        let searches = Tally::of(Kind::Rerank, &Reported::default());
        let per_search = Prices {
            per_thousand_searches: Some(2.0),
            ..Prices::default()
        };
        assert_eq!(Prices::cost(Some(&per_search), Kind::Rerank, &searches), Some(0.002));
        assert_eq!(Prices::cost(Some(&embedding), Kind::Rerank, &searches), None, "per-token price, tokens unknown");
        assert_eq!(Prices::cost(Some(&Prices::default()), Kind::Rerank, &searches), None);
    }

    #[test]
    fn cached_and_written_prompt_tokens_have_their_own_prices() {
        let chat = |cached: Option<u64>, written: Option<u64>| {
            Tally::of(
                Kind::Enrichment,
                &Reported {
                    input_tokens: Some(2_000),
                    cached_input_tokens: cached,
                    cache_write_tokens: written,
                    output_tokens: Some(0),
                    ..Reported::default()
                },
            )
        };
        let input_only = Prices {
            per_million_input_tokens: Some(0.10),
            per_million_output_tokens: Some(0.40),
            ..Prices::default()
        };
        let cost =
            |prices: &Prices, tally: &Tally| Prices::cost(Some(prices), Kind::Enrichment, tally).expect("priced");
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-15, "{a} != {b}");
        close(cost(&input_only, &chat(None, None)), 2_000.0 * 0.10 / 1e6);
        close(cost(&input_only, &chat(Some(1_500), None)), 2_000.0 * 0.10 / 1e6);
        let cached_price = Prices {
            per_million_cached_input_tokens: Some(0.025),
            ..input_only
        };
        close(cost(&cached_price, &chat(Some(1_500), None)), 500.0 * 0.10 / 1e6 + 1_500.0 * 0.025 / 1e6);
        let both = Prices {
            per_million_cache_write_tokens: Some(0.125),
            ..cached_price
        };
        close(
            cost(&both, &chat(Some(1_000), Some(400))),
            600.0 * 0.10 / 1e6 + 1_000.0 * 0.025 / 1e6 + 400.0 * 0.125 / 1e6,
        );
        let charged = Tally::of(
            Kind::Enrichment,
            &Reported {
                cost: Some(0.5),
                ..Reported::chat(&json!({"usage": {"prompt_tokens": 10, "completion_tokens": 1,
                    "prompt_tokens_details": {"cached_tokens": 8}}}))
            },
        );
        assert_eq!(Prices::cost(Some(&both), Kind::Enrichment, &charged), Some(0.5), "a provider cost wins");
        let no_input_price = Prices {
            per_million_input_tokens: None,
            ..both
        };
        assert_eq!(
            Prices::cost(Some(&no_input_price), Kind::Enrichment, &chat(Some(1_000), Some(400))),
            None,
            "the uncached part needs the input price"
        );
    }

    #[test]
    fn image_tokens_have_their_own_price() {
        let images = Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(1_000_000),
                ..Reported::default()
            }
            .as_images(),
        );
        assert_eq!((images.priced.input_tokens, images.priced.image_tokens), (0, 1_000_000));
        assert_eq!(images.priced.unreported, 0, "image tokens are reported usage");
        let text_only = Prices {
            per_million_input_tokens: Some(0.08),
            ..Prices::default()
        };
        let close = |a: Option<f64>, b: f64| assert!((a.expect("priced") - b).abs() < 1e-12, "{a:?} != {b}");
        close(Prices::cost(Some(&text_only), Kind::Embedding, &images), 0.08);
        let priced = Prices {
            per_million_image_tokens: Some(0.40),
            ..text_only
        };
        close(Prices::cost(Some(&priced), Kind::Embedding, &images), 0.40);
        let share = VectorUsage::shares(
            &Reported {
                input_tokens: Some(30),
                ..Reported::default()
            }
            .as_images(),
            &["a".repeat(10), "b".repeat(20)],
        );
        assert_eq!((share[1].tokens, share[1].image_tokens), (None, Some(20)));
        let recorded = Tally::of_vector(&share[1]);
        close(Prices::cost(Some(&priced), Kind::Embedding, &recorded), 20.0 * 0.40 / 1e6);
    }

    #[test]
    fn shares_split_tokens_and_cost_by_length() {
        let texts = vec!["a".repeat(100), "b".repeat(100), "c".repeat(200)];
        let shares = VectorUsage::shares(
            &Reported {
                input_tokens: Some(40),
                cost: Some(0.4),
                ..Reported::default()
            },
            &texts,
        );
        assert_eq!(shares.iter().map(|share| share.tokens).collect::<Vec<_>>(), [Some(10), Some(10), Some(20)]);
        assert!((shares[2].cost.expect("cost") - 0.2).abs() < 1e-12);
        let unknown = VectorUsage::shares(&Reported::default(), &texts);
        assert!(unknown.iter().all(|share| !share.is_known()));
    }

    #[test]
    fn point_usage_holds_known_shares_only() {
        let vectors = BTreeMap::from([
            (
                "body".to_owned(),
                VectorUsage {
                    tokens: Some(412),
                    ..VectorUsage::default()
                },
            ),
            ("unknown".to_owned(), VectorUsage::default()),
        ]);
        let enrichment = EnrichmentUsage {
            input_tokens: Some(2100),
            output_tokens: Some(64),
            ..EnrichmentUsage::default()
        };
        let context = |usage: EnrichmentUsage| BTreeMap::from([(Target::Context, usage)]);
        assert_eq!(
            point_usage(&vectors, &context(enrichment)),
            json!({"vectors": {"body": {"tokens": 412}},
                   "enrichment": {"context": {"input_tokens": 2100, "output_tokens": 64}}})
        );
        assert_eq!(point_usage(&BTreeMap::new(), &context(EnrichmentUsage::default())), json!({"vectors": {}}));
        let partial = enrichment.plus(&EnrichmentUsage {
            input_tokens: None,
            cached_input_tokens: 7,
            output_tokens: Some(1),
            ..EnrichmentUsage::default()
        });
        assert_eq!((partial.input_tokens, partial.output_tokens), (None, Some(65)));
        assert_eq!(partial.cached_input_tokens, 7, "absent cached tokens are zero, not unknown");
        let cached = EnrichmentUsage {
            cached_input_tokens: 1500,
            cache_write_tokens: 100,
            ..enrichment
        };
        assert_eq!(
            point_usage(&BTreeMap::new(), &context(cached))["enrichment"]["context"],
            json!({"input_tokens": 2100, "cached_input_tokens": 1500, "cache_write_tokens": 100, "output_tokens": 64})
        );
    }

    #[test]
    fn recorded_usage_sums_points_by_level_and_vector() {
        let mut recorded = Recorded::default();
        let chunk = |key: &str, pages: &[u64], tokens: u64| {
            json!({"zotero": {"attachment": {"key": key}}, "chunk": {"pages": pages},
                   "index": {"level": "chunk", "usage": {"vectors": {"body": {"tokens": tokens}},
                             "enrichment": {"context": {"input_tokens": 100, "cached_input_tokens": tokens,
                                                        "output_tokens": 10},
                                            "figures": {"input_tokens": 900, "output_tokens": 30}}}}})
        };
        recorded.add(&chunk("A", &[1, 2], 40));
        recorded.add(&chunk("A", &[7], 60));
        recorded.add(&chunk("B", &[3], 50));
        recorded
            .add(&json!({"index": {"level": "document", "usage": {"vectors": {"paper": {"tokens": 9, "cost": 0.1}}}}}));
        recorded.add(&json!({"index": {"level": "chunk"}, "zotero": {"attachment": {"key": "C"}}}));
        assert_eq!(recorded.pages, BTreeMap::from([("A".to_owned(), 7), ("B".to_owned(), 3)]));
        assert_eq!(recorded.total_pages(), 10);
        assert_eq!(recorded.chunk_vectors["body"].total().input_tokens, 150);
        assert_eq!(recorded.chunk_vectors["body"].total().requests, 3, "one entry per point");
        assert_eq!(recorded.enrichment["context"].total().output_tokens, 30);
        assert_eq!(recorded.enrichment["context"].total().cached_input_tokens, 150);
        assert_eq!(recorded.enrichment["figures"].total().input_tokens, 2700, "by target");
        assert_eq!(recorded.document_vectors["paper"].charged_cost, 0.1);
        assert_eq!((recorded.documents, recorded.unrecorded), (1, 1));
    }

    #[test]
    fn price_book_applies_to_the_configured_model_only() {
        let prices = Prices {
            per_million_input_tokens: Some(1.0),
            ..Prices::default()
        };
        let book = PriceBook {
            prices: BTreeMap::from([((Kind::Embedding, "qwen3".to_owned()), ("m".to_owned(), prices))]),
        };
        let key = |model: &str| Key {
            index: Some("main".into()),
            vector: Some("body".into()),
            kind: Kind::Embedding,
            endpoint: "qwen3".into(),
            model: model.into(),
            ..Key::default()
        };
        let tally = Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(1_000_000),
                ..Reported::default()
            },
        );
        assert_eq!(book.cost(&key("m"), &tally), Some(1.0));
        assert_eq!(book.cost(&key("other"), &tally), None, "a price is for the configured model");

        let mut ledger = Ledger::default();
        ledger.record(key("m"), &tally);
        ledger.record(key("other"), &tally);
        ledger.record(key("m"), &Tally::default());
        let report = ledger.report(&book);
        assert_eq!(report.entries.len(), 2, "empty tallies are not recorded");
        assert_eq!(report.cost, None, "one entry's cost is unknown");
        assert_eq!(
            serde_json::to_value(&report.entries[0]).expect("json"),
            json!({"index": "main", "vector": "body", "kind": "embedding", "endpoint": "qwen3", "model": "m",
                   "requests": 1, "tokens": 1_000_000, "cost": 1.0})
        );
    }
}
