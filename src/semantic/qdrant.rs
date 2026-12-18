//! Thin wrapper over `qdrant-client`: the only index state store.
//!
//! One collection with one named dense vector. Point payloads are nested JSON
//! (`zotero.parent_item`, `zotero.attachment`, `chunk`, `index`); dotted names in
//! this module are payload paths.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use qdrant_client::qdrant::payload_index_params::IndexParams;
use qdrant_client::qdrant::stemming_algorithm::StemmingParams;
use qdrant_client::qdrant::vectors_config::Config as VectorsConfigKind;
use qdrant_client::qdrant::{
    CollectionInfo, Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, FieldType, Filter, Fusion as QdrantFusion, PayloadIncludeSelector, PointId, PointStruct, PointsSelector,
    PointsUpdateOperation, PrefetchQuery, PrefetchQueryBuilder, Query, QueryPointsBuilder, RrfBuilder,
    ScrollPointsBuilder, StopwordsSet, TextIndexParams, TextIndexParamsBuilder, TokenizerType,
    UpdateBatchPointsBuilder, UpsertPointsBuilder, VectorParamsBuilder, VectorsConfig, points_update_operation,
};
use qdrant_client::{Payload, Qdrant};
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

use crate::semantic::links::AttachmentLinks;

/// Name of the single dense vector.
pub(crate) const DENSE_VECTOR: &str = "dense";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const SCROLL_PAGE_SIZE: u32 = 1000;
const DELETE_BATCH: usize = 100;

const ATTACHMENT_KEY: &str = "zotero.attachment.key";
const FINGERPRINT: &str = "index.fingerprint";
const PARENT_HASH: &str = "index.parent_hash";
const CHUNK_PAGES: &str = "chunk.pages";
const INDEX_ROOT: &str = "index";
const BIBLIOGRAPHY: &str = "chunk.bibliography";
/// The payload field the BM25 text index covers; keyword and hybrid queries use it as `using`.
const CHUNK_TEXT: &str = "chunk.text";

/// The first Qdrant version that scores a text index with BM25 and accepts text queries.
const TEXT_QUERY_MIN_VERSION: (u32, u32) = (1, 20);

/// The `keyword_language` value that turns stemming and language stopwords off.
pub(crate) const NO_LANGUAGE: &str = "none";

/// Extra BM25 stopwords: LaTeX commands that format but name nothing. Math operators such as
/// `frac`, `sum`, `partial` and `sqrt` are kept.
pub(crate) const DEFAULT_KEYWORD_STOPWORDS: &[&str] = &[
    "mathbf",
    "mathrm",
    "mathit",
    "mathcal",
    "mathbb",
    "mathsf",
    "mathtt",
    "mathfrak",
    "boldsymbol",
    "bm",
    "operatorname",
    "text",
    "textrm",
    "textbf",
    "textit",
    "left",
    "right",
    "big",
    "bigl",
    "bigr",
    "bigg",
    "biggl",
    "biggr",
    "begin",
    "end",
    "array",
    "aligned",
    "cases",
    "matrix",
    "pmatrix",
    "bmatrix",
    "quad",
    "qquad",
    "displaystyle",
    "tag",
    "nonumber",
    "label",
    "hspace",
    "vspace",
    "limits",
];

/// Resolved BM25 settings of the `chunk.text` index (`[search].keyword_*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeywordConfig {
    /// Snowball language for stemming and stopwords; [`NO_LANGUAGE`] disables both.
    pub(crate) language: String,
    /// Extra stopwords besides the language's.
    pub(crate) stopwords: Vec<String>,
}

impl Default for KeywordConfig {
    fn default() -> Self {
        Self {
            language: "english".to_owned(),
            stopwords: DEFAULT_KEYWORD_STOPWORDS.iter().map(|word| (*word).to_owned()).collect(),
        }
    }
}

/// How `hybrid` search fuses the dense and keyword candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fusion {
    /// Reciprocal rank fusion; Qdrant's default `k` when `None`.
    Rrf(Option<u32>),
    /// Distribution-based score fusion.
    Dbsf,
}

impl Fusion {
    fn query(self) -> Query {
        match self {
            Self::Rrf(None) => Query::new_rrf(RrfBuilder::new()),
            Self::Rrf(Some(k)) => Query::new_rrf(RrfBuilder::with_k(k)),
            Self::Dbsf => Query::new_fusion(QdrantFusion::Dbsf),
        }
    }
}

/// Kinds of payload index the collection declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexKind {
    Keyword,
    Integer,
    FullText,
    /// A full-text index scored with BM25 and configured by `[search]`.
    Bm25Text,
    Bool,
}

impl IndexKind {
    fn field_type(self) -> FieldType {
        match self {
            Self::Keyword => FieldType::Keyword,
            Self::Integer => FieldType::Integer,
            Self::FullText | Self::Bm25Text => FieldType::Text,
            Self::Bool => FieldType::Bool,
        }
    }
}

/// Every payload index the collection has, declared once.
pub(crate) const PAYLOAD_INDEXES: &[(&str, IndexKind)] = &[
    ("zotero.parent_item.key", IndexKind::Keyword),
    ("zotero.parent_item.itemType", IndexKind::Keyword),
    ("zotero.parent_item.tags", IndexKind::Keyword),
    ("zotero.parent_item.collections", IndexKind::Keyword),
    (ATTACHMENT_KEY, IndexKind::Keyword),
    (FINGERPRINT, IndexKind::Keyword),
    ("zotero.parent_item.year", IndexKind::Integer),
    ("zotero.parent_item.creators", IndexKind::FullText),
    (BIBLIOGRAPHY, IndexKind::Bool),
    (CHUNK_TEXT, IndexKind::Bm25Text),
];

/// Resolved `[qdrant]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QdrantConfig {
    pub(crate) url: Url,
    pub(crate) collection: String,
    pub(crate) api_key_env: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum QdrantError {
    #[error("qdrant request to {origin} failed: {message}")]
    Request {
        origin: String,
        message: String,
    },
    #[error(
        "collection {collection:?} has dense vector size {existing} but the embedding model produces {expected}; \
         run `laboro index rebuild`"
    )]
    DimensionMismatch {
        collection: String,
        existing: u64,
        expected: usize,
    },
    #[error("collection {0:?} has no `dense` named vector; run `laboro index rebuild`")]
    MissingDenseVector(String),
    #[error("payload is not a JSON object")]
    Payload,
    #[error(
        "keyword and hybrid search need the BM25 text index on `chunk.text`, which the collection lacks or has \
         without scoring; run `laboro index sync` (qdrant said: {0})"
    )]
    TextIndexUnavailable(String),
}

/// The state of the BM25 text index on `chunk.text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KeywordIndexState {
    /// No text index; the next sync creates it.
    Missing,
    /// A text index whose parameters differ from `[search]`; the next sync re-declares it.
    Outdated,
    /// A text index with the configured parameters.
    Current,
}

/// Server and collection facts for `index status`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CollectionStatus {
    pub(crate) server_version: String,
    pub(crate) collection: String,
    pub(crate) exists: bool,
    /// Absent while the collection does not exist.
    pub(crate) points: Option<u64>,
    /// Size of the `dense` vector; absent without a collection or without that vector.
    pub(crate) dense_size: Option<u64>,
    /// Absent while the collection does not exist.
    pub(crate) keyword_index: Option<KeywordIndexState>,
}

/// What the collection records about one indexed attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IndexedAttachment {
    /// Usually one; several after an interrupted re-index.
    pub(crate) fingerprints: BTreeSet<String>,
    /// `index.parent_hash` values on its points (empty when absent).
    pub(crate) parent_hashes: BTreeSet<String>,
}

/// One point to write.
#[derive(Debug, Clone)]
pub(crate) struct Point {
    pub(crate) id: String,
    pub(crate) vector: Vec<f32>,
    pub(crate) payload: Value,
}

pub(crate) struct QdrantStore {
    client: Qdrant,
    collection: String,
    origin: String,
}

impl QdrantStore {
    pub(crate) fn new(config: &QdrantConfig, api_key: Option<SecretString>) -> Result<Self, QdrantError> {
        let origin = config.url.origin().ascii_serialization();
        let wrap = |error: qdrant_client::QdrantError| QdrantError::Request {
            origin: origin.clone(),
            message: error.to_string(),
        };
        let client = Qdrant::from_url(config.url.as_str())
            .api_key(api_key.map(|key| key.expose_secret().to_owned()))
            .timeout(REQUEST_TIMEOUT)
            .skip_compatibility_check()
            .build()
            .map_err(wrap)?;
        Ok(Self {
            client,
            collection: config.collection.clone(),
            origin,
        })
    }

    fn request_error(&self, error: qdrant_client::QdrantError) -> QdrantError {
        QdrantError::Request {
            origin: self.origin.clone(),
            message: error.to_string(),
        }
    }

    pub(crate) async fn collection_exists(&self) -> Result<bool, QdrantError> {
        self.client.collection_exists(&self.collection).await.map_err(|error| self.request_error(error))
    }

    /// Creates the collection when absent, checks the `dense` size when present, creates any
    /// missing payload index and re-declares the BM25 text index when its parameters differ from
    /// `keyword`.
    pub(crate) async fn ensure_collection(&self, dimension: usize, keyword: &KeywordConfig) -> Result<(), QdrantError> {
        if !self.collection_exists().await? {
            let vectors = qdrant_client::qdrant::VectorsConfigBuilder::default()
                .add_named_vector_params(DENSE_VECTOR, VectorParamsBuilder::new(dimension as u64, Distance::Cosine))
                .clone();
            self.client
                .create_collection(CreateCollectionBuilder::new(&self.collection).vectors_config(vectors))
                .await
                .map_err(|error| self.request_error(error))?;
        }
        let info = self.info().await?;
        let existing = dense_size(
            info.config.as_ref().and_then(|config| config.params.clone()).and_then(|params| params.vectors_config),
        );
        match existing {
            None => return Err(QdrantError::MissingDenseVector(self.collection.clone())),
            Some(size) if size != dimension as u64 => {
                return Err(QdrantError::DimensionMismatch {
                    collection: self.collection.clone(),
                    existing: size,
                    expected: dimension,
                });
            }
            Some(_) => {}
        }
        for (field, kind) in PAYLOAD_INDEXES {
            let existing = info.payload_schema.get(*field);
            let mut request =
                CreateFieldIndexCollectionBuilder::new(&self.collection, *field, kind.field_type()).wait(true);
            if *kind == IndexKind::Bm25Text {
                if keyword_index_state(&info, keyword) == KeywordIndexState::Current {
                    continue;
                }
                request = request.field_index_params(bm25_index_params(keyword));
            } else if existing.is_some() {
                continue;
            }
            self.client.create_field_index(request).await.map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }

    async fn info(&self) -> Result<CollectionInfo, QdrantError> {
        let response =
            self.client.collection_info(&self.collection).await.map_err(|error| self.request_error(error))?;
        Ok(response.result.unwrap_or_default())
    }

    /// What the server and the collection look like, for `index status`. Reads only.
    pub(crate) async fn collection_status(&self, keyword: &KeywordConfig) -> Result<CollectionStatus, QdrantError> {
        let (server_version, _) = self.server_version().await?;
        let mut status = CollectionStatus {
            server_version,
            collection: self.collection.clone(),
            exists: self.collection_exists().await?,
            points: None,
            dense_size: None,
            keyword_index: None,
        };
        if status.exists {
            let info = self.info().await?;
            status.points = info.points_count;
            status.keyword_index = Some(keyword_index_state(&info, keyword));
            status.dense_size =
                dense_size(info.config.and_then(|config| config.params).and_then(|params| params.vectors_config));
        }
        Ok(status)
    }

    /// The `dense` vector size of the existing collection; `None` when absent or without one.
    pub(crate) async fn dense_dimension(&self) -> Result<Option<u64>, QdrantError> {
        if !self.collection_exists().await? {
            return Ok(None);
        }
        let info = self.info().await?;
        Ok(dense_size(info.config.and_then(|config| config.params).and_then(|params| params.vectors_config)))
    }

    /// Drops the collection when present.
    pub(crate) async fn delete_collection(&self) -> Result<(), QdrantError> {
        if self.collection_exists().await? {
            self.client.delete_collection(&self.collection).await.map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }

    /// Deletes and recreates the collection.
    pub(crate) async fn recreate(&self, dimension: usize, keyword: &KeywordConfig) -> Result<(), QdrantError> {
        self.delete_collection().await?;
        self.ensure_collection(dimension, keyword).await
    }

    /// Reads every indexed attachment's fingerprints and parent hashes by scrolling
    /// the collection with a payload selector and no vectors.
    pub(crate) async fn indexed_state(&self) -> Result<BTreeMap<String, IndexedAttachment>, QdrantError> {
        let mut state: BTreeMap<String, IndexedAttachment> = BTreeMap::new();
        let mut offset = None;
        loop {
            let mut request = ScrollPointsBuilder::new(&self.collection)
                .limit(SCROLL_PAGE_SIZE)
                .with_payload(PayloadIncludeSelector::from(
                    [ATTACHMENT_KEY, FINGERPRINT, PARENT_HASH].map(str::to_owned).to_vec(),
                ))
                .with_vectors(false);
            if let Some(next) = offset.take() {
                request = request.offset(next);
            }
            let page = self.client.scroll(request).await.map_err(|error| self.request_error(error))?;
            for point in page.result {
                let payload = Value::from(Payload::from(point.payload));
                let Some(key) = payload.pointer("/zotero/attachment/key").and_then(Value::as_str) else {
                    continue;
                };
                let entry = state.entry(key.to_owned()).or_default();
                if let Some(fingerprint) = payload.pointer("/index/fingerprint").and_then(Value::as_str) {
                    entry.fingerprints.insert(fingerprint.to_owned());
                }
                entry.parent_hashes.insert(
                    payload.pointer("/index/parent_hash").and_then(Value::as_str).unwrap_or_default().to_owned(),
                );
            }
            match page.next_page_offset {
                Some(next) => offset = Some(next),
                None => return Ok(state),
            }
        }
    }

    /// The `limit` nearest points of the `dense` vector among those matching `filter`, best first,
    /// as `(score, payload)`.
    pub(crate) async fn search(
        &self,
        vector: Vec<f32>,
        filter: Option<Filter>,
        limit: u64,
    ) -> Result<Vec<(f32, Value)>, QdrantError> {
        let request = QueryPointsBuilder::new(&self.collection)
            .query(Query::new_nearest(vector))
            .using(DENSE_VECTOR)
            .limit(limit);
        self.run_query(request, filter).await
    }

    /// The `limit` best BM25 matches of `text` in the `chunk.text` index among those matching
    /// `filter`, best first, as `(score, payload)`. Needs Qdrant 1.20 and a scored text index.
    pub(crate) async fn search_keyword(
        &self,
        text: &str,
        filter: Option<Filter>,
        limit: u64,
    ) -> Result<Vec<(f32, Value)>, QdrantError> {
        let request =
            QueryPointsBuilder::new(&self.collection).query(Query::new_text(text)).using(CHUNK_TEXT).limit(limit);
        self.run_query(request, filter).await
    }

    /// Fuses the `candidates` best dense and BM25 matches (each branch filtered) into the `limit`
    /// best, as `(fused score, payload)`. The filter is repeated on the fused query.
    pub(crate) async fn search_hybrid(
        &self,
        vector: Vec<f32>,
        text: &str,
        filter: Option<Filter>,
        limit: u64,
        candidates: u64,
        fusion: Fusion,
    ) -> Result<Vec<(f32, Value)>, QdrantError> {
        let branch_limit = candidates.max(limit);
        let branch = |query: Query, using: &str| -> PrefetchQuery {
            let prefetch = PrefetchQueryBuilder::default().query(query).using(using).limit(branch_limit);
            match &filter {
                Some(filter) => prefetch.filter(filter.clone()).build(),
                None => prefetch.build(),
            }
        };
        let request = QueryPointsBuilder::new(&self.collection)
            .add_prefetch(branch(Query::new_text(text), CHUNK_TEXT))
            .add_prefetch(branch(Query::new_nearest(vector), DENSE_VECTOR))
            .query(fusion.query())
            .limit(limit);
        self.run_query(request, filter).await
    }

    async fn run_query(
        &self,
        request: QueryPointsBuilder,
        filter: Option<Filter>,
    ) -> Result<Vec<(f32, Value)>, QdrantError> {
        let mut request = request.with_payload(true);
        if let Some(filter) = filter {
            request = request.filter(filter);
        }
        let response = self.client.query(request).await.map_err(|error| {
            let message = error.to_string();
            if is_text_index_message(&message) {
                QdrantError::TextIndexUnavailable(message)
            } else {
                self.request_error(error)
            }
        })?;
        Ok(response.result.into_iter().map(|point| (point.score, Value::from(Payload::from(point.payload)))).collect())
    }

    /// The server's `major.minor` version, from the health check; `None` when it does not parse.
    pub(crate) async fn server_version(&self) -> Result<(String, Option<(u32, u32)>), QdrantError> {
        let reply = self.client.health_check().await.map_err(|error| self.request_error(error))?;
        let parsed = parse_major_minor(&reply.version);
        Ok((reply.version, parsed))
    }

    /// Upserts the points in one request and waits for it to be applied.
    pub(crate) async fn upsert(&self, points: Vec<Point>) -> Result<(), QdrantError> {
        let points = points
            .into_iter()
            .map(|point| {
                let payload = Payload::try_from(point.payload).map_err(|_| QdrantError::Payload)?;
                let vectors = HashMap::from([(DENSE_VECTOR.to_owned(), point.vector)]);
                Ok(PointStruct::new(point.id, vectors, payload))
            })
            .collect::<Result<Vec<_>, QdrantError>>()?;
        self.client
            .upsert_points(UpsertPointsBuilder::new(&self.collection, points).wait(true))
            .await
            .map_err(|error| self.request_error(error))?;
        Ok(())
    }

    /// Deletes the attachment's points whose fingerprint is not `fingerprint`.
    pub(crate) async fn delete_stale(&self, attachment_key: &str, fingerprint: &str) -> Result<(), QdrantError> {
        let filter = Filter {
            must: vec![Condition::matches(ATTACHMENT_KEY, attachment_key.to_owned())],
            must_not: vec![Condition::matches(FINGERPRINT, fingerprint.to_owned())],
            ..Default::default()
        };
        self.delete_by_filter(filter).await
    }

    /// Deletes every point of the given attachments.
    pub(crate) async fn delete_attachments(&self, attachment_keys: &[String]) -> Result<(), QdrantError> {
        for keys in attachment_keys.chunks(DELETE_BATCH) {
            let filter = Filter::must([Condition::matches(ATTACHMENT_KEY, keys.to_vec())]);
            self.delete_by_filter(filter).await?;
        }
        Ok(())
    }

    async fn delete_by_filter(&self, filter: Filter) -> Result<(), QdrantError> {
        self.client
            .delete_points(DeletePointsBuilder::new(&self.collection).points(filter).wait(true))
            .await
            .map_err(|error| self.request_error(error))?;
        Ok(())
    }

    /// Overwrites `zotero.parent_item`, `links` and `index.parent_hash` on the attachment's points
    /// without touching anything else, in one ordered batch. Page links differ per point, so the
    /// points' `chunk.pages` are read first.
    pub(crate) async fn set_parent(
        &self,
        attachment_key: &str,
        parent_item: &Value,
        links: &AttachmentLinks,
        parent_hash: &str,
    ) -> Result<(), QdrantError> {
        let filter = Filter::must([Condition::matches(ATTACHMENT_KEY, attachment_key.to_owned())]);
        let mut by_pages: BTreeMap<Vec<u32>, Vec<PointId>> = BTreeMap::new();
        let mut offset = None;
        loop {
            let mut request = ScrollPointsBuilder::new(&self.collection)
                .filter(filter.clone())
                .limit(SCROLL_PAGE_SIZE)
                .with_payload(PayloadIncludeSelector::from(vec![CHUNK_PAGES.to_owned()]))
                .with_vectors(false);
            if let Some(next) = offset.take() {
                request = request.offset(next);
            }
            let page = self.client.scroll(request).await.map_err(|error| self.request_error(error))?;
            for point in page.result {
                let Some(id) = point.id else {
                    continue;
                };
                let payload = Value::from(Payload::from(point.payload));
                let pages = payload
                    .pointer("/chunk/pages")
                    .and_then(Value::as_array)
                    .map(|pages| pages.iter().filter_map(|page| page.as_u64()?.try_into().ok()).collect())
                    .unwrap_or_default();
                by_pages.entry(pages).or_default().push(id);
            }
            match page.next_page_offset {
                Some(next) => offset = Some(next),
                None => break,
            }
        }
        // Qdrant merges the given object into the value at `key`, replacing each child it names.
        // Writing `{"parent_item": …}` at `zotero` therefore replaces the parent item wholesale (so
        // fields deleted in Zotero disappear) and keeps `zotero.attachment`; `links` is replaced
        // whole. The hash goes last: a failure in between leaves a mismatch that the next sync
        // repairs.
        let mut operations = vec![set_payload(json!({"parent_item": parent_item}), Some("zotero"), filter.clone())?];
        for (pages, ids) in by_pages {
            operations.push(set_payload(json!({"links": links.root(&pages)}), None, ids)?);
        }
        operations.push(set_payload(json!({"parent_hash": parent_hash}), Some(INDEX_ROOT), filter)?);
        self.client
            .update_points_batch(UpdateBatchPointsBuilder::new(&self.collection, operations).wait(true))
            .await
            .map_err(|error| self.request_error(error))?;
        Ok(())
    }
}

/// One set-payload operation of a batch: `value` merged at `key` (the payload root when `None`)
/// on the selected points.
fn set_payload(
    value: Value,
    key: Option<&str>,
    selector: impl Into<PointsSelector>,
) -> Result<PointsUpdateOperation, QdrantError> {
    let payload = Payload::try_from(value).map_err(|_| QdrantError::Payload)?;
    Ok(PointsUpdateOperation {
        operation: Some(points_update_operation::Operation::SetPayload(points_update_operation::SetPayload {
            payload: payload.into(),
            points_selector: Some(selector.into()),
            shard_key_selector: None,
            key: key.map(str::to_owned),
        })),
    })
}

/// The desired parameters of the `chunk.text` index: word tokenizer, lowercasing, the language's
/// stemmer and stopwords plus the extra stopwords, and BM25 scoring.
fn bm25_index_params(keyword: &KeywordConfig) -> TextIndexParams {
    let language = (keyword.language != NO_LANGUAGE).then(|| keyword.language.clone());
    let mut builder = TextIndexParamsBuilder::new(TokenizerType::Word).lowercase(true).bm25_scoring();
    if let Some(language) = &language {
        builder = builder.snowball_stemmer(language.clone());
    }
    if language.is_some() || !keyword.stopwords.is_empty() {
        builder = builder.stopwords(StopwordsSet {
            languages: language.into_iter().collect(),
            custom: keyword.stopwords.clone(),
        });
    }
    builder.build()
}

/// Whether the collection's `chunk.text` index exists and carries the parameters `keyword` asks for.
fn keyword_index_state(info: &CollectionInfo, keyword: &KeywordConfig) -> KeywordIndexState {
    let Some(schema) = info.payload_schema.get(CHUNK_TEXT) else {
        return KeywordIndexState::Missing;
    };
    let desired = bm25_index_params(keyword);
    match schema.params.as_ref().and_then(|params| params.index_params.as_ref()) {
        Some(IndexParams::TextIndexParams(have)) if text_params_match(have, &desired) => KeywordIndexState::Current,
        _ => KeywordIndexState::Outdated,
    }
}

/// Whether `existing` (as Qdrant reports it) is the index `desired` asks for. Only the settings
/// `bm25_index_params` makes are compared; stopword order is ignored because Qdrant returns the
/// lists sorted, and an empty stopword set equals none.
fn text_params_match(existing: &TextIndexParams, desired: &TextIndexParams) -> bool {
    fn sorted(words: &[String]) -> Vec<&String> {
        let mut words: Vec<&String> = words.iter().collect();
        words.sort();
        words
    }
    fn stopwords(params: &TextIndexParams) -> Option<(Vec<&String>, Vec<&String>)> {
        let set = params.stopwords.as_ref()?;
        let (languages, custom) = (sorted(&set.languages), sorted(&set.custom));
        (!languages.is_empty() || !custom.is_empty()).then_some((languages, custom))
    }
    fn stemmer(params: &TextIndexParams) -> Option<&str> {
        match params.stemmer.as_ref()?.stemming_params.as_ref()? {
            StemmingParams::Snowball(snowball) => Some(snowball.language.as_str()),
            StemmingParams::Disabled(_) => None,
        }
    }
    existing.tokenizer == desired.tokenizer
        && existing.lowercase.unwrap_or(true) == desired.lowercase.unwrap_or(true)
        && stopwords(existing) == stopwords(desired)
        && stemmer(existing) == stemmer(desired)
        && existing.scoring == desired.scoring
}

/// Whether a Qdrant error message says the `chunk.text` index is missing or does not score.
fn is_text_index_message(message: &str) -> bool {
    message.contains("does not score") || message.contains("needs a text index")
}

/// `major.minor` of a version string such as `1.20.3`.
fn parse_major_minor(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Whether a server of this `major.minor` version supports keyword and hybrid queries. An
/// unparseable version is given the benefit of the doubt: Qdrant's own error then surfaces.
pub(crate) fn supports_text_queries(version: Option<(u32, u32)>) -> bool {
    version.is_none_or(|version| version >= TEXT_QUERY_MIN_VERSION)
}

/// The size of the named `dense` vector, when the collection has one.
fn dense_size(config: Option<VectorsConfig>) -> Option<u64> {
    match config?.config? {
        VectorsConfigKind::ParamsMap(map) => map.map.get(DENSE_VECTOR).map(|params| params.size),
        VectorsConfigKind::Params(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn payload_index_declarations_match_the_spec() {
        let of = |kind| PAYLOAD_INDEXES.iter().filter(|(_, k)| *k == kind).map(|(name, _)| *name).collect::<Vec<_>>();
        assert_eq!(of(IndexKind::Integer), vec!["zotero.parent_item.year"]);
        assert_eq!(of(IndexKind::FullText), vec!["zotero.parent_item.creators"]);
        assert_eq!(of(IndexKind::Bool), vec!["chunk.bibliography"]);
        assert_eq!(of(IndexKind::Bm25Text), vec!["chunk.text"]);
        assert_eq!(of(IndexKind::Keyword).len(), 6);
        assert!(PAYLOAD_INDEXES.iter().any(|(name, _)| *name == ATTACHMENT_KEY));
        assert!(PAYLOAD_INDEXES.iter().any(|(name, _)| *name == FINGERPRINT));
    }

    #[test]
    fn desired_index_params_follow_the_keyword_settings() {
        let english = bm25_index_params(&KeywordConfig::default());
        assert_eq!(english.tokenizer, TokenizerType::Word as i32);
        assert_eq!(english.lowercase, Some(true));
        assert!(english.scoring.is_some(), "BM25 scoring is on");
        let stopwords = english.stopwords.as_ref().expect("stopwords");
        assert_eq!(stopwords.languages, ["english"]);
        assert!(stopwords.custom.contains(&"mathbf".to_owned()));
        assert!(matches!(
            english.stemmer.as_ref().and_then(|s| s.stemming_params.as_ref()),
            Some(StemmingParams::Snowball(snowball)) if snowball.language == "english"
        ));

        let none = bm25_index_params(&KeywordConfig {
            language: NO_LANGUAGE.to_owned(),
            stopwords: vec!["foo".to_owned()],
        });
        assert!(none.stemmer.is_none(), "no stemmer without a language");
        let stopwords = none.stopwords.expect("custom stopwords stay");
        assert!(stopwords.languages.is_empty());
        assert_eq!(stopwords.custom, ["foo"]);

        let bare = bm25_index_params(&KeywordConfig {
            language: NO_LANGUAGE.to_owned(),
            stopwords: Vec::new(),
        });
        assert!(bare.stopwords.is_none() && bare.stemmer.is_none());
    }

    #[test]
    fn text_params_comparison_ignores_stopword_order_and_unset_defaults() {
        let desired = bm25_index_params(&KeywordConfig {
            language: "english".to_owned(),
            stopwords: vec!["zeta".to_owned(), "alpha".to_owned()],
        });
        let mut existing = desired.clone();
        existing.stopwords.as_mut().expect("stopwords").custom.sort();
        assert!(text_params_match(&existing, &desired), "Qdrant returns the lists sorted");

        existing.lowercase = None;
        assert!(text_params_match(&existing, &desired), "lowercase defaults to true");
        existing.min_token_len = Some(2);
        assert!(text_params_match(&existing, &desired), "settings we do not make are ignored");

        let mut changed = desired.clone();
        changed.stopwords.as_mut().expect("stopwords").custom.push("extra".to_owned());
        assert!(!text_params_match(&changed, &desired), "a new stopword differs");

        let mut unscored = desired.clone();
        unscored.scoring = None;
        assert!(!text_params_match(&unscored, &desired), "an index created without scoring differs");

        let mut other_language = desired.clone();
        other_language.stemmer = bm25_index_params(&KeywordConfig {
            language: "german".to_owned(),
            ..KeywordConfig::default()
        })
        .stemmer;
        assert!(!text_params_match(&other_language, &desired));

        let none = bm25_index_params(&KeywordConfig {
            language: NO_LANGUAGE.to_owned(),
            stopwords: Vec::new(),
        });
        let mut empty_set = none.clone();
        empty_set.stopwords = Some(StopwordsSet::default());
        assert!(text_params_match(&empty_set, &none), "an empty stopword set is no stopwords");
    }

    #[test]
    fn keyword_index_state_compares_the_chunk_text_parameters() {
        use qdrant_client::qdrant::{PayloadIndexParams, PayloadSchemaInfo, PayloadSchemaType};
        let keyword = KeywordConfig::default();
        let with = |params: Option<TextIndexParams>| CollectionInfo {
            payload_schema: HashMap::from([(
                CHUNK_TEXT.to_owned(),
                PayloadSchemaInfo {
                    data_type: PayloadSchemaType::Text as i32,
                    params: params.map(|params| PayloadIndexParams {
                        index_params: Some(IndexParams::TextIndexParams(params)),
                    }),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        assert_eq!(keyword_index_state(&CollectionInfo::default(), &keyword), KeywordIndexState::Missing);
        assert_eq!(keyword_index_state(&with(Some(bm25_index_params(&keyword))), &keyword), KeywordIndexState::Current);
        let mut unscored = bm25_index_params(&keyword);
        unscored.scoring = None;
        assert_eq!(keyword_index_state(&with(Some(unscored)), &keyword), KeywordIndexState::Outdated);
        assert_eq!(keyword_index_state(&with(None), &keyword), KeywordIndexState::Outdated);
    }

    #[test]
    fn server_versions_gate_text_queries() {
        assert_eq!(parse_major_minor("1.20.3"), Some((1, 20)));
        assert_eq!(parse_major_minor("v1.19.0"), Some((1, 19)));
        assert_eq!(parse_major_minor("nightly"), None);
        assert!(supports_text_queries(Some((1, 20))));
        assert!(supports_text_queries(Some((2, 0))));
        assert!(!supports_text_queries(Some((1, 19))));
        assert!(supports_text_queries(None), "an unparseable version is not blocked");
    }

    #[test]
    fn text_index_messages_are_recognised() {
        assert!(is_text_index_message(
            "The text index on `chunk.text` does not score: set `scoring` on it to query it"
        ));
        assert!(is_text_index_message("A text query needs a text index on `chunk.text`, which has none"));
        assert!(!is_text_index_message("Wrong input: dimension mismatch"));
        let error = QdrantError::TextIndexUnavailable("x".to_owned());
        assert!(error.to_string().contains("laboro index sync"));
    }

    #[test]
    fn default_stopwords_are_lowercase_single_tokens() {
        for word in DEFAULT_KEYWORD_STOPWORDS {
            assert!(!word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase()), "{word}");
        }
    }

    /// Exercises the store against `$QDRANT_URL` (gRPC, e.g. `http://localhost:6334`) in a
    /// temporary collection: `QDRANT_URL=http://localhost:6334 cargo nextest run --run-ignored all qdrant`.
    #[tokio::test]
    #[ignore = "needs a running Qdrant; set QDRANT_URL"]
    async fn live_store_roundtrip() {
        let Ok(url) = std::env::var("QDRANT_URL") else {
            eprintln!("QDRANT_URL is not set; skipping");
            return;
        };
        let config = QdrantConfig {
            url: Url::parse(&url).expect("QDRANT_URL"),
            collection: format!("laboro_test_{}", uuid::Uuid::new_v4().simple()),
            api_key_env: None,
        };
        let store = QdrantStore::new(&config, None).expect("client");
        let keyword = KeywordConfig::default();
        assert!(!store.collection_exists().await.expect("exists"));
        let absent = store.collection_status(&keyword).await.expect("status");
        assert!(!absent.exists && absent.points.is_none() && absent.keyword_index.is_none());
        store.ensure_collection(3, &keyword).await.expect("creates");
        store.ensure_collection(3, &keyword).await.expect("idempotent");
        let created = store.collection_status(&keyword).await.expect("status");
        assert_eq!((created.dense_size, created.keyword_index), (Some(3), Some(KeywordIndexState::Current)));
        let other = KeywordConfig {
            language: NO_LANGUAGE.to_owned(),
            ..KeywordConfig::default()
        };
        assert_eq!(
            store.collection_status(&other).await.expect("status").keyword_index,
            Some(KeywordIndexState::Outdated)
        );
        let mismatch = store.ensure_collection(4, &keyword).await.expect_err("size mismatch");
        assert!(mismatch.to_string().contains("index rebuild"), "{mismatch}");

        let point = |id: &str, attachment: &str, fingerprint: &str, hash: &str, vector: [f32; 3]| Point {
            id: id.to_owned(),
            vector: vector.to_vec(),
            payload: json!({
                "zotero": {"parent_item": {"key": "P", "title": "Old", "tags": ["a"]},
                           "attachment": {"key": attachment}},
                "chunk": {"text": "t", "pages": [2, 3]},
                "index": {"fingerprint": fingerprint, "parent_hash": hash},
            }),
        };
        let ids = [
            "00000000-0000-5000-8000-000000000001",
            "00000000-0000-5000-8000-000000000002",
            "00000000-0000-5000-8000-000000000003",
        ];
        store
            .upsert(vec![
                point(ids[0], "ATT00001", "old", "h1", [1.0, 0.0, 0.0]),
                point(ids[1], "ATT00001", "new", "h1", [0.0, 1.0, 0.0]),
                point(ids[2], "ATT00002", "x", "h5", [0.0, 0.0, 1.0]),
            ])
            .await
            .expect("upserts");
        let state = store.indexed_state().await.expect("state");
        assert_eq!(state["ATT00001"].fingerprints, BTreeSet::from(["old".to_owned(), "new".to_owned()]));
        assert_eq!(state["ATT00002"].parent_hashes, BTreeSet::from(["h5".to_owned()]));

        let hits = store.search(vec![0.0, 1.0, 0.0], None, 2).await.expect("searches");
        assert_eq!(hits.len(), 2);
        assert!(hits[0].0 >= hits[1].0, "best first");
        assert_eq!(hits[0].1["index"]["fingerprint"], "new");
        let filter = crate::semantic::search::build_filter(&crate::semantic::search::SemanticFilters {
            tags: vec!["a".into()],
            ..Default::default()
        });
        assert_eq!(store.search(vec![0.0, 1.0, 0.0], filter, 10).await.expect("filtered").len(), 3);

        store.delete_stale("ATT00001", "new").await.expect("deletes stale");
        let links = AttachmentLinks::new(
            crate::zotero::indexing_source::LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 1),
            "P",
            "ATT00001",
        );
        store.set_parent("ATT00001", &json!({"key": "P", "title": "New"}), &links, "h2").await.expect("sets parent");
        let payloads = store.search(vec![0.0, 1.0, 0.0], None, 10).await.expect("searches");
        let updated = payloads
            .iter()
            .map(|(_, payload)| payload)
            .find(|payload| payload["zotero"]["attachment"]["key"] == "ATT00001")
            .expect("updated point");
        assert_eq!(updated["links"], links.root(&[2, 3]), "per-point page links");
        assert_eq!(updated["zotero"]["parent_item"], json!({"key": "P", "title": "New"}), "replaced wholesale");
        assert_eq!(updated["index"]["fingerprint"], "new", "the rest of `index` is kept");
        assert!(
            payloads
                .iter()
                .all(|(_, payload)| payload["zotero"]["attachment"]["key"] == "ATT00001"
                    || payload.get("links").is_none()),
            "other attachments get no links"
        );
        let state = store.indexed_state().await.expect("state");
        assert_eq!(state["ATT00001"].fingerprints, BTreeSet::from(["new".to_owned()]));
        assert_eq!(state["ATT00001"].parent_hashes, BTreeSet::from(["h2".to_owned()]));
        assert_eq!(
            state["ATT00002"].parent_hashes,
            BTreeSet::from(["h5".to_owned()]),
            "other attachments are untouched"
        );

        store.delete_attachments(&["ATT00002".to_owned()]).await.expect("deletes attachment");
        assert_eq!(store.indexed_state().await.expect("state").keys().collect::<Vec<_>>(), vec!["ATT00001"]);

        store.recreate(4, &keyword).await.expect("recreates with a new size");
        assert!(store.indexed_state().await.expect("state").is_empty());
        store.delete_collection().await.expect("drops");
        assert!(!store.collection_exists().await.expect("exists"));
    }

    /// Keyword and hybrid queries with a filter against `$QDRANT_URL`, which must be Qdrant 1.20 or
    /// newer: `QDRANT_URL=http://localhost:6334 cargo nextest run --run-ignored all live_keyword_and_hybrid`.
    #[tokio::test]
    #[ignore = "needs a running Qdrant 1.20+; set QDRANT_URL"]
    async fn live_keyword_and_hybrid_queries() {
        let Ok(url) = std::env::var("QDRANT_URL") else {
            eprintln!("QDRANT_URL is not set; skipping");
            return;
        };
        let config = QdrantConfig {
            url: Url::parse(&url).expect("QDRANT_URL"),
            collection: format!("laboro_test_{}", uuid::Uuid::new_v4().simple()),
            api_key_env: None,
        };
        let store = QdrantStore::new(&config, None).expect("client");
        let (_, version) = store.server_version().await.expect("version");
        assert!(supports_text_queries(version), "QDRANT_URL must be Qdrant 1.20 or newer, got {version:?}");

        let keyword = KeywordConfig::default();
        store.ensure_collection(3, &keyword).await.expect("creates");
        let point = |id: &str, item: &str, text: &str, vector: [f32; 3]| Point {
            id: id.to_owned(),
            vector: vector.to_vec(),
            payload: json!({
                "zotero": {"parent_item": {"key": item}, "attachment": {"key": "ATT"}},
                "chunk": {"text": text},
                "index": {"fingerprint": "f", "parent_hash": "h"},
            }),
        };
        store
            .upsert(vec![
                point(
                    "00000000-0000-5000-8000-000000000001",
                    "ITEM1",
                    "kinetic orders of the g_{ij} matrix",
                    [1.0, 0.0, 0.0],
                ),
                point(
                    "00000000-0000-5000-8000-000000000002",
                    "ITEM2",
                    "kinetic orders in a second paper",
                    [0.0, 1.0, 0.0],
                ),
                point(
                    "00000000-0000-5000-8000-000000000003",
                    "ITEM2",
                    "unrelated prose about gardens",
                    [0.0, 0.0, 1.0],
                ),
            ])
            .await
            .expect("upserts");
        store.ensure_collection(3, &keyword).await.expect("idempotent: the index already matches");

        let item = |key: &str| Some(Filter::must([Condition::matches("zotero.parent_item.key", key.to_owned())]));
        let keyword_hits = store.search_keyword("kinetic orders", None, 10).await.expect("keyword");
        assert_eq!(keyword_hits.len(), 2, "gardens does not match");
        let filtered = store.search_keyword("kinetic orders", item("ITEM2"), 10).await.expect("filtered keyword");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1["zotero"]["parent_item"]["key"], "ITEM2");

        for fusion in [Fusion::Rrf(None), Fusion::Rrf(Some(60)), Fusion::Dbsf] {
            let hits = store
                .search_hybrid(vec![0.0, 0.0, 1.0], "kinetic orders", item("ITEM2"), 10, 5, fusion)
                .await
                .expect("hybrid");
            assert_eq!(hits.len(), 2, "{fusion:?}: both ITEM2 chunks, from the two branches");
            assert!(hits.iter().all(|(_, payload)| payload["zotero"]["parent_item"]["key"] == "ITEM2"), "{fusion:?}");
        }

        // A changed stopword list re-declares the index in place, without touching points.
        let changed = KeywordConfig {
            stopwords: vec!["gardens".to_owned()],
            ..KeywordConfig::default()
        };
        store.ensure_collection(3, &changed).await.expect("re-declares");
        let info = store.info().await.expect("info");
        let params = info.payload_schema["chunk.text"].params.clone().and_then(|params| params.index_params);
        assert!(
            matches!(params, Some(IndexParams::TextIndexParams(have)) if text_params_match(&have, &bm25_index_params(&changed))),
            "the index carries the new parameters"
        );
        assert_eq!(store.indexed_state().await.expect("state").len(), 1, "points are untouched");
        store.delete_collection().await.expect("drops");
    }
}
