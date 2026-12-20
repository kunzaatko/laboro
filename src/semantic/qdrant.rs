//! Thin wrapper over `qdrant-client`: the only index state store.
//!
//! One collection per index, with the index's named vectors: cosine dense vectors filled by an
//! embedding endpoint, and sparse BM25 vectors with the IDF modifier that Qdrant computes from
//! text on upsert and query (server-side inference, model `qdrant/bm25`). Point payloads are
//! nested JSON (`zotero.parent_item`, `zotero.attachment`, `chunk`, `index`, `links`); dotted
//! names in this module are payload paths.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use qdrant_client::qdrant::vectors_config::Config as VectorsConfigKind;
use qdrant_client::qdrant::{
    CollectionInfo, Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, Document, FacetCountsBuilder, FieldType, Filter, Fusion as QdrantFusion, GetPointsBuilder, Modifier,
    PayloadIncludeSelector, PointId, PointStruct, PointsSelector, PointsUpdateOperation, PrefetchQuery,
    PrefetchQueryBuilder, Query, QueryPointGroups, QueryPointGroupsBuilder, QueryPoints, QueryPointsBuilder, Rrf,
    ScoredPoint, ScrollPointsBuilder, SparseVectorParamsBuilder, SparseVectorsConfigBuilder, UpdateBatchPointsBuilder,
    UpsertPointsBuilder, Vector, VectorParamsBuilder, VectorsConfigBuilder, points_update_operation,
};
use qdrant_client::{Payload, Qdrant};
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

use crate::semantic::links::AttachmentLinks;
use crate::semantic::profiles::{Bm25Config, Level, NO_LANGUAGE};

/// The server-side inference model of `bm25` vectors.
pub(crate) const BM25_MODEL: &str = "qdrant/bm25";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const SCROLL_PAGE_SIZE: u32 = 1000;
const DELETE_BATCH: usize = 100;
/// Points per upsert request when many small points are written (document points).
pub(crate) const UPSERT_BATCH: usize = 256;

const ATTACHMENT_KEY: &str = "zotero.attachment.key";
pub(crate) const ITEM_KEY: &str = "zotero.parent_item.key";
pub(crate) const LEVEL: &str = "index.level";
/// The point ID of the chunk an attachment's point belongs to: grouped search's group key.
pub(crate) const CHUNK_ID: &str = "index.chunk_id";
const FINGERPRINT: &str = "index.fingerprint";
const PARENT_HASH: &str = "index.parent_hash";
const CHUNK_PAGES: &str = "chunk.pages";
/// Where a point's pages are ([`crate::semantic::index::point_pages`]).
const POINT_PAGES: [&str; 2] = [CHUNK_PAGES, "element.page"];
const INDEX_USAGE: &str = "index.usage";
const INDEX_ROOT: &str = "index";
const BIBLIOGRAPHY: &str = "chunk.bibliography";

/// How a profile fuses its prefetch branches.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fusion {
    /// Reciprocal rank fusion: Qdrant's default `k` when `None`; one weight per branch, in branch
    /// order, or none for equal weights (weighted RRF needs Qdrant 1.17).
    Rrf {
        k: Option<u32>,
        weights: Vec<f32>,
    },
    /// Distribution-based score fusion.
    Dbsf,
}

impl Fusion {
    /// Unweighted RRF with Qdrant's default `k`.
    pub(crate) const RRF: Self = Self::Rrf {
        k: None,
        weights: Vec::new(),
    };

    fn query(&self) -> Query {
        match self {
            Self::Rrf {
                k,
                weights,
            } => Query::new_rrf(Rrf {
                k: *k,
                weights: weights.clone(),
            }),
            Self::Dbsf => Query::new_fusion(QdrantFusion::Dbsf),
        }
    }
}

impl std::fmt::Display for Fusion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rrf {
                k,
                weights,
            } => {
                f.write_str("rrf")?;
                let mut options = Vec::new();
                if let Some(k) = k {
                    options.push(format!("k = {k}"));
                }
                if !weights.is_empty() {
                    let weights: Vec<String> = weights.iter().map(f32::to_string).collect();
                    options.push(format!("weights {}", weights.join(", ")));
                }
                if !options.is_empty() {
                    write!(f, " ({})", options.join("; "))?;
                }
                Ok(())
            }
            Self::Dbsf => f.write_str("dbsf"),
        }
    }
}

/// Kinds of payload index the collection declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexKind {
    Keyword,
    Integer,
    FullText,
    Bool,
    Datetime,
}

impl IndexKind {
    fn field_type(self) -> FieldType {
        match self {
            Self::Keyword => FieldType::Keyword,
            Self::Integer => FieldType::Integer,
            Self::FullText => FieldType::Text,
            Self::Bool => FieldType::Bool,
            Self::Datetime => FieldType::Datetime,
        }
    }
}

/// Every payload index a collection has, declared once. The paths of every filter field
/// ([`crate::semantic::filter::FIELDS`]) are among them, with the index of the field's type.
pub(crate) const PAYLOAD_INDEXES: &[(&str, IndexKind)] = &[
    (ITEM_KEY, IndexKind::Keyword),
    ("zotero.parent_item.itemType", IndexKind::Keyword),
    ("zotero.parent_item.tags", IndexKind::Keyword),
    ("zotero.parent_item.collections", IndexKind::Keyword),
    (ATTACHMENT_KEY, IndexKind::Keyword),
    (FINGERPRINT, IndexKind::Keyword),
    (LEVEL, IndexKind::Keyword),
    (CHUNK_ID, IndexKind::Keyword),
    ("zotero.parent_item.year", IndexKind::Integer),
    (CHUNK_PAGES, IndexKind::Integer),
    ("element.page", IndexKind::Integer),
    ("zotero.parent_item.dateAdded", IndexKind::Datetime),
    ("zotero.parent_item.creators", IndexKind::FullText),
    ("zotero.parent_item.title", IndexKind::FullText),
    ("zotero.parent_item.publicationTitle", IndexKind::FullText),
    ("zotero.parent_item.proceedingsTitle", IndexKind::FullText),
    ("zotero.parent_item.bookTitle", IndexKind::FullText),
    ("chunk.heading_path", IndexKind::FullText),
    ("element.heading_path", IndexKind::FullText),
    (BIBLIOGRAPHY, IndexKind::Bool),
];

/// Resolved `[qdrant]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QdrantConfig {
    /// The gRPC API, which every request but the telemetry uses.
    pub(crate) url: Url,
    /// The REST API: only the telemetry, for collection sizes.
    pub(crate) rest_url: Url,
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
        "collection {collection:?} of index {index:?} does not hold the configured vectors ({differences}); Qdrant \
         cannot change the vectors of a collection, so run `laboro index rebuild --index {index}`"
    )]
    SchemaMismatch {
        collection: String,
        index: String,
        differences: String,
    },
    #[error("payload is not a JSON object")]
    Payload,
}

/// The named vectors of a collection: dense vectors (cosine) by size and BM25 sparse vectors (IDF
/// modifier).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct VectorSchema {
    pub(crate) dense: BTreeMap<String, u64>,
    pub(crate) bm25: BTreeSet<String>,
}

impl VectorSchema {
    /// How `self` (an existing collection) differs from `desired`, one phrase per difference.
    pub(crate) fn differences(&self, desired: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, size) in &desired.dense {
            match self.dense.get(name) {
                None => out.push(format!("dense vector `{name}` is missing")),
                Some(have) if have != size => {
                    out.push(format!("dense vector `{name}` has size {have}, the endpoint produces {size}"));
                }
                Some(_) => {}
            }
        }
        out.extend(desired.bm25.difference(&self.bm25).map(|name| format!("bm25 vector `{name}` is missing")));
        let extra = self.dense.keys().filter(|name| !desired.dense.contains_key(*name));
        out.extend(extra.map(|name| format!("dense vector `{name}` is not configured")));
        out.extend(self.bm25.difference(&desired.bm25).map(|name| format!("bm25 vector `{name}` is not configured")));
        out
    }
}

/// What `index status` reports about one index's collection.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CollectionStatus {
    pub(crate) collection: String,
    pub(crate) exists: bool,
    /// Absent while the collection does not exist.
    pub(crate) points: Option<u64>,
    /// Absent while the collection does not exist.
    pub(crate) vectors: Option<VectorSchema>,
    /// How the collection's vectors differ from the configuration; empty when they match.
    pub(crate) differences: Vec<String>,
}

/// A collection's storage as Qdrant's telemetry reports it, summed over its local shards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CollectionSize {
    pub(crate) vectors_bytes: u64,
    pub(crate) payload_bytes: u64,
}

/// The lowest telemetry detail level that lists each collection's shards.
const TELEMETRY_DETAILS: u8 = 3;

/// Reads every collection's storage from `GET {rest_url}/telemetry`, by collection name. Only the
/// REST API reports sizes; it takes the same API key as gRPC.
pub(crate) async fn collection_sizes(
    config: &QdrantConfig,
    api_key: Option<&SecretString>,
) -> Result<BTreeMap<String, CollectionSize>, QdrantError> {
    let origin = config.rest_url.origin().ascii_serialization();
    let fail = |message: String| QdrantError::Request {
        origin: origin.clone(),
        message,
    };
    let url = config.rest_url.join("telemetry").map_err(|error| fail(error.to_string()))?;
    let client =
        reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build().map_err(|error| fail(error.to_string()))?;
    let mut request = client.get(url).query(&[("details_level", TELEMETRY_DETAILS)]);
    if let Some(key) = api_key {
        request = request.header("api-key", key.expose_secret());
    }
    let response = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| fail(error.without_url().to_string()))?;
    let body: Value = response.json().await.map_err(|error| fail(error.without_url().to_string()))?;
    Ok(sizes_from_telemetry(&body))
}

/// `result.collections.collections[]` by `id`: the sizes of the local shards. A collection none of
/// whose shards reports sizes is left out, so its size stays unknown.
fn sizes_from_telemetry(body: &Value) -> BTreeMap<String, CollectionSize> {
    let collections = body.pointer("/result/collections/collections").and_then(Value::as_array);
    collections
        .into_iter()
        .flatten()
        .filter_map(|collection| {
            let name = collection.get("id")?.as_str()?;
            let shards = collection.get("shards").and_then(Value::as_array)?;
            let mut size: Option<CollectionSize> = None;
            for local in shards.iter().filter_map(|shard| shard.get("local")) {
                let bytes = |key: &str| local.get(key).and_then(Value::as_u64);
                if let (Some(vectors), Some(payload)) = (bytes("vectors_size_bytes"), bytes("payloads_size_bytes")) {
                    let total = size.get_or_insert_default();
                    total.vectors_bytes += vectors;
                    total.payload_bytes += payload;
                }
            }
            Some((name.to_owned(), size?))
        })
        .collect()
}

/// What the collection records about one indexed attachment (chunk points) or item (document
/// points).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IndexedAttachment {
    /// Usually one; several after an interrupted re-index.
    pub(crate) fingerprints: BTreeSet<String>,
    /// `index.parent_hash` values on its points (empty when absent).
    pub(crate) parent_hashes: BTreeSet<String>,
}

/// Everything a collection holds, read back by scrolling it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IndexedState {
    /// Chunk points by attachment key.
    pub(crate) attachments: BTreeMap<String, IndexedAttachment>,
    /// Document points by item key.
    pub(crate) documents: BTreeMap<String, IndexedAttachment>,
}

/// The value of one named vector of a point.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum VectorValue {
    Dense(Vec<f32>),
    /// Text that Qdrant turns into a BM25 sparse vector with these settings.
    Bm25 {
        text: String,
        config: Bm25Config,
    },
}

impl VectorValue {
    fn vector(&self) -> Vector {
        match self {
            Self::Dense(values) => Vector::from(values.clone()),
            Self::Bm25 {
                text,
                config,
            } => Vector::from(bm25_document(text, config)),
        }
    }

    fn query(&self) -> Query {
        match self {
            Self::Dense(values) => Query::new_nearest(values.clone()),
            Self::Bm25 {
                text,
                config,
            } => Query::new_nearest(bm25_document(text, config)),
        }
    }
}

/// One point to write; a point lacks the vectors whose composition selected nothing.
#[derive(Debug, Clone)]
pub(crate) struct Point {
    pub(crate) id: String,
    pub(crate) vectors: BTreeMap<String, VectorValue>,
    pub(crate) payload: Value,
}

/// One prefetch branch: the nearest points of a named vector among those matching `filter`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Branch {
    pub(crate) vector: String,
    pub(crate) input: VectorValue,
    pub(crate) filter: Option<Filter>,
    pub(crate) limit: u64,
}

/// One Query API request: one branch queried directly, or several fused.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PointQuery {
    pub(crate) branches: Vec<Branch>,
    /// Required with several branches.
    pub(crate) fusion: Option<Fusion>,
    /// Applied to the fused result (each branch carries its own).
    pub(crate) filter: Option<Filter>,
    pub(crate) limit: u64,
    /// Best point per value of this payload field.
    pub(crate) group_by: Option<String>,
}

/// The `qdrant/bm25` inference document for `text`: the language's stemmer and stopwords plus the
/// extra stopwords. Qdrant replaces the language's stopwords when `stopwords` is given, so the
/// language is listed in it too; `none` (or any unknown name) turns stemming and language
/// stopwords off.
pub(crate) fn bm25_document(text: &str, config: &Bm25Config) -> Document {
    let mut stopwords = serde_json::Map::new();
    if config.language != NO_LANGUAGE {
        stopwords.insert("languages".into(), json!([config.language]));
    }
    if !config.stopwords.is_empty() {
        stopwords.insert("custom".into(), json!(config.stopwords));
    }
    let mut options = HashMap::from([("language".to_owned(), json!(config.language).into())]);
    if !stopwords.is_empty() {
        options.insert("stopwords".to_owned(), Value::Object(stopwords).into());
    }
    Document {
        text: text.to_owned(),
        model: BM25_MODEL.to_owned(),
        options,
    }
}

/// The request for a query without grouping.
pub(crate) fn query_points(collection: &str, query: &PointQuery) -> QueryPoints {
    let mut request = QueryPointsBuilder::new(collection).limit(query.limit).with_payload(true);
    match query.branches.as_slice() {
        [single] if query.fusion.is_none() => {
            request = request.query(single.input.query()).using(&single.vector);
            if let Some(filter) = &single.filter {
                request = request.filter(filter.clone());
            }
        }
        branches => {
            for branch in branches {
                request = request.add_prefetch(prefetch(branch));
            }
            request = request.query(query.fusion.as_ref().unwrap_or(&Fusion::RRF).query());
            if let Some(filter) = &query.filter {
                request = request.filter(filter.clone());
            }
        }
    }
    request.build()
}

/// The request for a query grouped by `group_by`, one point per group.
pub(crate) fn query_groups(collection: &str, query: &PointQuery, group_by: &str) -> QueryPointGroups {
    let mut request =
        QueryPointGroupsBuilder::new(collection, group_by).limit(query.limit).group_size(1u64).with_payload(true);
    match query.branches.as_slice() {
        [single] if query.fusion.is_none() => {
            request = request.query(single.input.query()).using(&single.vector);
            if let Some(filter) = &single.filter {
                request = request.filter(filter.clone());
            }
        }
        branches => {
            request = request
                .prefetch(branches.iter().map(prefetch).collect::<Vec<_>>())
                .query(query.fusion.as_ref().unwrap_or(&Fusion::RRF).query());
            if let Some(filter) = &query.filter {
                request = request.filter(filter.clone());
            }
        }
    }
    // The builder only fails without a collection name or group field, both always set.
    request.build()
}

fn prefetch(branch: &Branch) -> PrefetchQuery {
    let prefetch =
        PrefetchQueryBuilder::default().query(branch.input.query()).using(&branch.vector).limit(branch.limit);
    match &branch.filter {
        Some(filter) => prefetch.filter(filter.clone()).build(),
        None => prefetch.build(),
    }
}

/// A condition on the point level.
pub(crate) fn level_condition(level: Level) -> Condition {
    Condition::matches(LEVEL, level.as_str().to_owned())
}

#[derive(Clone)]
pub(crate) struct QdrantStore {
    client: Qdrant,
    collection: String,
    origin: String,
}

impl QdrantStore {
    /// A store for `collection`; nothing is contacted yet.
    pub(crate) fn new(
        config: &QdrantConfig,
        collection: &str,
        api_key: Option<SecretString>,
    ) -> Result<Self, QdrantError> {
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
            collection: collection.to_owned(),
            origin,
        })
    }

    /// The same connection, for another collection.
    pub(crate) fn for_collection(&self, collection: &str) -> Self {
        Self {
            collection: collection.to_owned(),
            ..self.clone()
        }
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

    /// Creates the collection with `desired` when absent, fails when an existing collection's
    /// vectors differ, and creates any missing payload index. `index` names the index in errors.
    pub(crate) async fn ensure_collection(&self, desired: &VectorSchema, index: &str) -> Result<(), QdrantError> {
        if !self.collection_exists().await? {
            let mut dense = VectorsConfigBuilder::default();
            for (name, size) in &desired.dense {
                dense.add_named_vector_params(name, VectorParamsBuilder::new(*size, Distance::Cosine));
            }
            let mut sparse = SparseVectorsConfigBuilder::default();
            for name in &desired.bm25 {
                sparse.add_named_vector_params(name, SparseVectorParamsBuilder::default().modifier(Modifier::Idf));
            }
            let mut request = CreateCollectionBuilder::new(&self.collection).sparse_vectors_config(sparse);
            if !desired.dense.is_empty() {
                request = request.vectors_config(dense);
            }
            self.client.create_collection(request).await.map_err(|error| self.request_error(error))?;
        }
        let info = self.info().await?;
        let differences = schema_of(&info).differences(desired);
        if !differences.is_empty() {
            return Err(QdrantError::SchemaMismatch {
                collection: self.collection.clone(),
                index: index.to_owned(),
                differences: differences.join("; "),
            });
        }
        for (field, kind) in PAYLOAD_INDEXES {
            if info.payload_schema.contains_key(*field) {
                continue;
            }
            let request =
                CreateFieldIndexCollectionBuilder::new(&self.collection, *field, kind.field_type()).wait(true);
            self.client.create_field_index(request).await.map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }

    async fn info(&self) -> Result<CollectionInfo, QdrantError> {
        let response =
            self.client.collection_info(&self.collection).await.map_err(|error| self.request_error(error))?;
        Ok(response.result.unwrap_or_default())
    }

    /// What the collection looks like compared with `desired`, for `index status`. Reads only.
    pub(crate) async fn collection_status(&self, desired: &VectorSchema) -> Result<CollectionStatus, QdrantError> {
        let mut status = CollectionStatus {
            collection: self.collection.clone(),
            exists: self.collection_exists().await?,
            points: None,
            vectors: None,
            differences: Vec::new(),
        };
        if status.exists {
            let info = self.info().await?;
            let schema = schema_of(&info);
            status.points = info.points_count;
            status.differences = schema.differences(desired);
            status.vectors = Some(schema);
        }
        Ok(status)
    }

    /// Drops the collection when present.
    pub(crate) async fn delete_collection(&self) -> Result<(), QdrantError> {
        if self.collection_exists().await? {
            self.client.delete_collection(&self.collection).await.map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }

    /// Deletes and recreates the collection.
    pub(crate) async fn recreate(&self, desired: &VectorSchema, index: &str) -> Result<(), QdrantError> {
        self.delete_collection().await?;
        self.ensure_collection(desired, index).await
    }

    /// Reads every indexed attachment's and item's fingerprints and parent hashes by scrolling the
    /// collection with a payload selector and no vectors.
    pub(crate) async fn indexed_state(&self) -> Result<IndexedState, QdrantError> {
        let mut state = IndexedState::default();
        let mut offset = None;
        loop {
            let mut request = ScrollPointsBuilder::new(&self.collection)
                .limit(SCROLL_PAGE_SIZE)
                .with_payload(PayloadIncludeSelector::from(
                    [ATTACHMENT_KEY, ITEM_KEY, LEVEL, FINGERPRINT, PARENT_HASH].map(str::to_owned).to_vec(),
                ))
                .with_vectors(false);
            if let Some(next) = offset.take() {
                request = request.offset(next);
            }
            let page = self.client.scroll(request).await.map_err(|error| self.request_error(error))?;
            for point in page.result {
                let payload = Value::from(Payload::from(point.payload));
                let document =
                    payload.pointer("/index/level").and_then(Value::as_str) == Some(Level::Document.as_str());
                let (map, key) = if document {
                    (&mut state.documents, payload.pointer("/zotero/parent_item/key"))
                } else {
                    (&mut state.attachments, payload.pointer("/zotero/attachment/key"))
                };
                let Some(key) = key.and_then(Value::as_str) else {
                    continue;
                };
                let entry = map.entry(key.to_owned()).or_default();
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

    /// Visits every point's `index.level`, attachment key, pages and `index.usage` by
    /// scrolling the collection with a payload selector and no vectors.
    pub(crate) async fn scroll_usage(&self, visit: &mut (dyn FnMut(&Value) + Send)) -> Result<(), QdrantError> {
        let mut offset = None;
        loop {
            let mut request = ScrollPointsBuilder::new(&self.collection)
                .limit(SCROLL_PAGE_SIZE)
                .with_payload(PayloadIncludeSelector::from(
                    [ATTACHMENT_KEY, LEVEL, INDEX_USAGE]
                        .into_iter()
                        .chain(POINT_PAGES)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                ))
                .with_vectors(false);
            if let Some(next) = offset.take() {
                request = request.offset(next);
            }
            let page = self.client.scroll(request).await.map_err(|error| self.request_error(error))?;
            for point in page.result {
                visit(&Value::from(Payload::from(point.payload)));
            }
            match page.next_page_offset {
                Some(next) => offset = Some(next),
                None => return Ok(()),
            }
        }
    }

    /// The parent item of each of `attachments` that has chunk points in the collection.
    pub(crate) async fn attachment_parents(
        &self,
        attachments: &[String],
    ) -> Result<BTreeMap<String, String>, QdrantError> {
        let mut parents = BTreeMap::new();
        if attachments.is_empty() {
            return Ok(parents);
        }
        let mut offset = None;
        loop {
            let mut request = ScrollPointsBuilder::new(&self.collection)
                .filter(Filter::must([Condition::matches(ATTACHMENT_KEY, attachments.to_vec())]))
                .limit(SCROLL_PAGE_SIZE)
                .with_payload(PayloadIncludeSelector::from(vec![ATTACHMENT_KEY.to_owned(), ITEM_KEY.to_owned()]))
                .with_vectors(false);
            if let Some(next) = offset.take() {
                request = request.offset(next);
            }
            let page = self.client.scroll(request).await.map_err(|error| self.request_error(error))?;
            for point in page.result {
                let payload = Value::from(Payload::from(point.payload));
                if let (Some(attachment), Some(item)) = (
                    payload.pointer("/zotero/attachment/key").and_then(Value::as_str),
                    payload.pointer("/zotero/parent_item/key").and_then(Value::as_str),
                ) {
                    parents.insert(attachment.to_owned(), item.to_owned());
                }
            }
            match page.next_page_offset {
                Some(next) => offset = Some(next),
                None => return Ok(parents),
            }
        }
    }

    /// Runs one query, best first, as `(score, payload)`; a grouped query yields the best point
    /// of each group.
    pub(crate) async fn query(&self, query: &PointQuery) -> Result<Vec<(f32, Value)>, QdrantError> {
        let points: Vec<ScoredPoint> = match &query.group_by {
            None => {
                self.client
                    .query(query_points(&self.collection, query))
                    .await
                    .map_err(|error| self.request_error(error))?
                    .result
            }
            Some(field) => self
                .client
                .query_groups(query_groups(&self.collection, query, field))
                .await
                .map_err(|error| self.request_error(error))?
                .result
                .map(|result| result.groups)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|group| group.hits.into_iter().next())
                .collect(),
        };
        Ok(points.into_iter().map(|point| (point.score, Value::from(Payload::from(point.payload)))).collect())
    }

    /// The payloads of the points with these IDs that exist, in no particular order.
    pub(crate) async fn retrieve(&self, ids: &[String]) -> Result<Vec<Value>, QdrantError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<PointId> = ids.iter().map(|id| PointId::from(id.as_str())).collect();
        let request = GetPointsBuilder::new(&self.collection, ids).with_payload(true).with_vectors(false);
        let found = self.client.get_points(request).await.map_err(|error| self.request_error(error))?;
        Ok(found.result.into_iter().map(|point| Value::from(Payload::from(point.payload))).collect())
    }

    /// The values of payload `key` on the points matching `filter`, with how many points carry
    /// each, most frequent first; at most `limit`, counted exactly.
    pub(crate) async fn facet(&self, key: &str, filter: Filter, limit: u64) -> Result<Vec<(Value, u64)>, QdrantError> {
        use qdrant_client::qdrant::facet_value::Variant;
        let request = FacetCountsBuilder::new(&self.collection, key).filter(filter).limit(limit).exact(true);
        let response = self.client.facet(request).await.map_err(|error| self.request_error(error))?;
        Ok(response
            .hits
            .into_iter()
            .filter_map(|hit| {
                let value = match hit.value?.variant? {
                    Variant::StringValue(text) => Value::from(text),
                    Variant::IntegerValue(number) => Value::from(number),
                    Variant::BoolValue(flag) => Value::from(flag),
                };
                Some((value, hit.count))
            })
            .collect())
    }

    /// The server's version string, from the health check.
    pub(crate) async fn server_version(&self) -> Result<String, QdrantError> {
        let reply = self.client.health_check().await.map_err(|error| self.request_error(error))?;
        Ok(reply.version)
    }

    /// Upserts the points in requests of at most [`UPSERT_BATCH`], waiting for each.
    pub(crate) async fn upsert(&self, points: Vec<Point>) -> Result<(), QdrantError> {
        let points = points
            .into_iter()
            .map(|point| {
                let payload = Payload::try_from(point.payload).map_err(|_| QdrantError::Payload)?;
                let vectors: HashMap<String, Vector> =
                    point.vectors.iter().map(|(name, value)| (name.clone(), value.vector())).collect();
                Ok(PointStruct::new(point.id, vectors, payload))
            })
            .collect::<Result<Vec<_>, QdrantError>>()?;
        for batch in points.chunks(UPSERT_BATCH) {
            self.client
                .upsert_points(UpsertPointsBuilder::new(&self.collection, batch.to_vec()).wait(true))
                .await
                .map_err(|error| self.request_error(error))?;
        }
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

    /// Deletes the document points of the given items whose fingerprint is not their current one;
    /// `current` pairs item keys with fingerprints.
    pub(crate) async fn delete_stale_documents(&self, current: &[(String, String)]) -> Result<(), QdrantError> {
        for batch in current.chunks(DELETE_BATCH) {
            let keys: Vec<String> = batch.iter().map(|(key, _)| key.clone()).collect();
            let fingerprints: Vec<String> = batch.iter().map(|(_, fingerprint)| fingerprint.clone()).collect();
            let filter = Filter {
                must: vec![level_condition(Level::Document), Condition::matches(ITEM_KEY, keys)],
                must_not: vec![Condition::matches(FINGERPRINT, fingerprints)],
                ..Default::default()
            };
            self.delete_by_filter(filter).await?;
        }
        Ok(())
    }

    /// Deletes every point of the given attachments.
    pub(crate) async fn delete_attachments(&self, attachment_keys: &[String]) -> Result<(), QdrantError> {
        for keys in attachment_keys.chunks(DELETE_BATCH) {
            let filter = Filter::must([Condition::matches(ATTACHMENT_KEY, keys.to_vec())]);
            self.delete_by_filter(filter).await?;
        }
        Ok(())
    }

    /// Deletes the document points of the given items.
    pub(crate) async fn delete_documents(&self, item_keys: &[String]) -> Result<(), QdrantError> {
        for keys in item_keys.chunks(DELETE_BATCH) {
            let filter = Filter::must([level_condition(Level::Document), Condition::matches(ITEM_KEY, keys.to_vec())]);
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
    /// points' pages are read first.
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
                .with_payload(PayloadIncludeSelector::from(POINT_PAGES.map(str::to_owned).to_vec()))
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
                by_pages.entry(crate::semantic::index::point_pages(&payload)).or_default().push(id);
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

/// The named vectors a collection reports: dense sizes and sparse vectors with the IDF modifier
/// (a sparse vector without it is not a BM25 vector of ours).
fn schema_of(info: &CollectionInfo) -> VectorSchema {
    let params = info.config.as_ref().and_then(|config| config.params.as_ref());
    let dense = match params.and_then(|params| params.vectors_config.as_ref()).and_then(|config| config.config.as_ref())
    {
        Some(VectorsConfigKind::ParamsMap(map)) => {
            map.map.iter().map(|(name, params)| (name.clone(), params.size)).collect()
        }
        Some(VectorsConfigKind::Params(params)) => BTreeMap::from([(String::new(), params.size)]),
        None => BTreeMap::new(),
    };
    let bm25 = params
        .and_then(|params| params.sparse_vectors_config.as_ref())
        .map(|config| {
            config
                .map
                .iter()
                .filter(|(_, params)| params.modifier == Some(Modifier::Idf as i32))
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default();
    VectorSchema {
        dense,
        bm25,
    }
}

#[cfg(test)]
mod tests {
    use qdrant_client::qdrant::{query, vector_input};

    use super::*;

    fn rest_config(server: &httpmock::MockServer) -> QdrantConfig {
        QdrantConfig {
            url: Url::parse("http://localhost:6334").expect("url"),
            rest_url: Url::parse(&server.base_url()).expect("url"),
            api_key_env: None,
        }
    }

    #[tokio::test]
    async fn collection_sizes_sum_the_local_shards_of_the_telemetry() {
        use httpmock::prelude::*;
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET).path("/telemetry").query_param("details_level", "3").header("api-key", "secret");
            then.status(200).json_body(json!({"result": {"collections": {"collections": [
                {"id": "laboro_main", "shards": [
                    {"local": {"vectors_size_bytes": 3_000_000, "payloads_size_bytes": 1_000_000}},
                    {"local": {"vectors_size_bytes": 546_010, "payloads_size_bytes": 11_840}},
                    {"local": null, "remote": []}
                ]},
                {"id": "remote_only", "shards": [{"local": null}]},
                {"id": "old_server", "shards": [{"local": {"num_points": 3}}]}
            ]}}}));
        });
        let key = SecretString::from("secret".to_owned());
        let sizes = collection_sizes(&rest_config(&server), Some(&key)).await.expect("sizes");
        mock.assert();
        assert_eq!(
            sizes,
            BTreeMap::from([(
                "laboro_main".to_owned(),
                CollectionSize {
                    vectors_bytes: 3_546_010,
                    payload_bytes: 1_011_840
                }
            )]),
            "collections without reported sizes stay unknown"
        );
    }

    #[tokio::test]
    async fn a_failed_telemetry_request_names_the_rest_server() {
        use httpmock::prelude::*;
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/telemetry");
            then.status(403);
        });
        let error = collection_sizes(&rest_config(&server), None).await.expect_err("forbidden");
        let message = error.to_string();
        assert!(message.contains(&server.base_url()) && message.contains("403"), "{message}");
    }

    fn schema(dense: &[(&str, u64)], bm25: &[&str]) -> VectorSchema {
        VectorSchema {
            dense: dense.iter().map(|(name, size)| ((*name).to_owned(), *size)).collect(),
            bm25: bm25.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn schema_differences_name_each_vector() {
        let existing = schema(&[("body", 1024)], &["keywords"]);
        assert!(existing.differences(&existing).is_empty());
        assert_eq!(
            existing.differences(&schema(&[("body", 768), ("paper", 768)], &["keywords", "titles"])),
            [
                "dense vector `body` has size 1024, the endpoint produces 768",
                "dense vector `paper` is missing",
                "bm25 vector `titles` is missing",
            ]
        );
        assert_eq!(
            existing.differences(&schema(&[], &[])),
            ["dense vector `body` is not configured", "bm25 vector `keywords` is not configured"]
        );
    }

    #[test]
    fn bm25_documents_carry_the_language_and_stopwords() {
        let english = bm25_document(
            "kinetic orders",
            &Bm25Config {
                language: "english".into(),
                stopwords: vec!["mathbf".into()],
            },
        );
        assert_eq!((english.text.as_str(), english.model.as_str()), ("kinetic orders", "qdrant/bm25"));
        let value = |config: Bm25Config| {
            let document = bm25_document("t", &config);
            document
                .options
                .into_iter()
                .map(|(key, value)| (key, serde_json::to_value(value).expect("json")))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(
            value(Bm25Config {
                language: "english".into(),
                stopwords: vec!["mathbf".into()],
            }),
            BTreeMap::from([
                ("language".to_owned(), json!("english")),
                ("stopwords".to_owned(), json!({"languages": ["english"], "custom": ["mathbf"]})),
            ])
        );
        assert_eq!(
            value(Bm25Config {
                language: NO_LANGUAGE.into(),
                stopwords: vec!["foo".into()],
            }),
            BTreeMap::from([
                ("language".to_owned(), json!("none")),
                ("stopwords".to_owned(), json!({"custom": ["foo"]})),
            ])
        );
        assert_eq!(
            value(Bm25Config {
                language: NO_LANGUAGE.into(),
                stopwords: Vec::new(),
            }),
            BTreeMap::from([("language".to_owned(), json!("none"))])
        );
    }

    fn dense_branch(vector: &str, limit: u64, filter: Option<Filter>) -> Branch {
        Branch {
            vector: vector.into(),
            input: VectorValue::Dense(vec![1.0, 0.0]),
            filter,
            limit,
        }
    }

    fn bm25_branch(vector: &str, limit: u64) -> Branch {
        Branch {
            vector: vector.into(),
            input: VectorValue::Bm25 {
                text: "kinetic".into(),
                config: Bm25Config::default(),
            },
            filter: None,
            limit,
        }
    }

    #[test]
    fn one_branch_is_queried_directly() {
        let filter = Filter::must([level_condition(Level::Chunk)]);
        let request = query_points(
            "c",
            &PointQuery {
                branches: vec![dense_branch("body", 50, Some(filter.clone()))],
                fusion: None,
                filter: None,
                limit: 10,
                group_by: None,
            },
        );
        assert!(request.prefetch.is_empty());
        assert_eq!(request.using.as_deref(), Some("body"));
        assert_eq!(request.limit, Some(10));
        assert_eq!(request.filter, Some(filter), "the branch filter applies to the query");
        assert!(matches!(
            request.query.and_then(|query| query.variant),
            Some(query::Variant::Nearest(input)) if matches!(input.variant, Some(vector_input::Variant::Dense(_)))
        ));
    }

    #[test]
    fn several_branches_are_fused_with_their_own_filters_and_limits() {
        let fused_filter = Filter::must([Condition::matches(ITEM_KEY, "K".to_owned())]);
        let query = PointQuery {
            branches: vec![
                dense_branch("body", 50, Some(Filter::must([level_condition(Level::Chunk)]))),
                bm25_branch("keywords", 100),
            ],
            fusion: Some(Fusion::Rrf {
                k: Some(10),
                weights: vec![3.0, 1.0],
            }),
            filter: Some(fused_filter.clone()),
            limit: 10,
            group_by: None,
        };
        let request = query_points("c", &query);
        assert_eq!(request.prefetch.len(), 2);
        assert_eq!(request.prefetch[0].using.as_deref(), Some("body"));
        assert_eq!(request.prefetch[0].limit, Some(50));
        assert!(request.prefetch[0].filter.is_some());
        assert_eq!(request.prefetch[1].using.as_deref(), Some("keywords"));
        assert_eq!(request.prefetch[1].limit, Some(100));
        assert!(matches!(
            request.prefetch[1].query.as_ref().and_then(|query| query.variant.as_ref()),
            Some(query::Variant::Nearest(input))
                if matches!(&input.variant, Some(vector_input::Variant::Document(document)) if document.model == BM25_MODEL)
        ));
        assert_eq!(
            request.query.and_then(|query| query.variant),
            Some(query::Variant::Rrf(Rrf {
                k: Some(10),
                weights: vec![3.0, 1.0],
            })),
            "weights in branch order"
        );
        assert_eq!(request.filter, Some(fused_filter));
        assert_eq!(request.using, None);

        let grouped = query_groups("c", &query, ITEM_KEY);
        assert_eq!((grouped.group_by.as_str(), grouped.group_size, grouped.limit), (ITEM_KEY, Some(1), Some(10)));
        assert_eq!(grouped.prefetch.len(), 2);
        assert!(matches!(
            grouped.query.and_then(|query| query.variant),
            Some(query::Variant::Rrf(rrf)) if rrf.weights == [3.0, 1.0]
        ));
        let unweighted = query_points(
            "c",
            &PointQuery {
                fusion: None,
                ..query.clone()
            },
        );
        assert_eq!(
            unweighted.query.and_then(|query| query.variant),
            Some(query::Variant::Rrf(Rrf::default())),
            "several branches without a fusion: plain RRF"
        );
        let dbsf = query_points(
            "c",
            &PointQuery {
                fusion: Some(Fusion::Dbsf),
                ..query
            },
        );
        assert!(matches!(dbsf.query.and_then(|query| query.variant), Some(query::Variant::Fusion(_))));
    }

    fn live_store() -> Option<QdrantStore> {
        let Ok(url) = std::env::var("QDRANT_URL") else {
            eprintln!("QDRANT_URL is not set; skipping");
            return None;
        };
        let config = QdrantConfig {
            url: Url::parse(&url).expect("QDRANT_URL"),
            rest_url: Url::parse("http://localhost:6333").expect("url"),
            api_key_env: None,
        };
        let collection = format!("laboro_test_{}", uuid::Uuid::new_v4().simple());
        Some(QdrantStore::new(&config, &collection, None).expect("client"))
    }

    /// Exercises the store against `$QDRANT_URL` (gRPC, e.g. `http://localhost:6334`) in a
    /// temporary collection: `QDRANT_URL=http://localhost:6334 cargo nextest run --run-ignored only qdrant`.
    #[tokio::test]
    #[ignore = "needs a running Qdrant; set QDRANT_URL"]
    async fn live_store_roundtrip() {
        let Some(store) = live_store() else {
            return;
        };
        let desired = schema(&[("body", 3)], &["keywords"]);
        assert!(!store.collection_exists().await.expect("exists"));
        let absent = store.collection_status(&desired).await.expect("status");
        assert!(!absent.exists && absent.points.is_none() && absent.vectors.is_none());
        store.ensure_collection(&desired, "main").await.expect("creates");
        store.ensure_collection(&desired, "main").await.expect("idempotent");
        let created = store.collection_status(&desired).await.expect("status");
        assert_eq!(created.vectors, Some(desired.clone()));
        assert!(created.differences.is_empty());
        let mismatch = store.ensure_collection(&schema(&[("body", 4)], &["keywords"]), "main").await;
        let mismatch = mismatch.expect_err("size mismatch").to_string();
        assert!(mismatch.contains("index rebuild --index main"), "{mismatch}");
        let added = store.ensure_collection(&schema(&[("body", 3)], &["keywords", "more"]), "main").await;
        assert!(added.expect_err("added vector").to_string().contains("`more` is missing"));

        let point = |id: &str, attachment: &str, fingerprint: &str, hash: &str, vector: [f32; 3]| Point {
            id: id.to_owned(),
            vectors: BTreeMap::from([("body".to_owned(), VectorValue::Dense(vector.to_vec()))]),
            payload: json!({
                "zotero": {"parent_item": {"key": "P", "title": "Old", "tags": ["a"]},
                           "attachment": {"key": attachment}},
                "chunk": {"text": "t", "pages": [2, 3]},
                "index": {"level": "chunk", "chunk_id": id, "fingerprint": fingerprint, "parent_hash": hash},
            }),
        };
        let ids = [
            "00000000-0000-5000-8000-000000000001",
            "00000000-0000-5000-8000-000000000002",
            "00000000-0000-5000-8000-000000000003",
            "00000000-0000-5000-8000-000000000004",
        ];
        let document = Point {
            id: ids[3].to_owned(),
            vectors: BTreeMap::new(),
            payload: json!({
                "zotero": {"parent_item": {"key": "P", "title": "Old"}},
                "index": {"level": "document", "fingerprint": "d1", "parent_hash": "h1"},
            }),
        };
        store
            .upsert(vec![
                point(ids[0], "ATT00001", "old", "h1", [1.0, 0.0, 0.0]),
                point(ids[1], "ATT00001", "new", "h1", [0.0, 1.0, 0.0]),
                point(ids[2], "ATT00002", "x", "h5", [0.0, 0.0, 1.0]),
                document,
            ])
            .await
            .expect("upserts");
        let state = store.indexed_state().await.expect("state");
        assert_eq!(state.attachments["ATT00001"].fingerprints, BTreeSet::from(["old".to_owned(), "new".to_owned()]));
        assert_eq!(state.attachments["ATT00002"].parent_hashes, BTreeSet::from(["h5".to_owned()]));
        assert_eq!(state.documents["P"].fingerprints, BTreeSet::from(["d1".to_owned()]));
        let parents = store.attachment_parents(&["ATT00001".to_owned(), "NONE0001".to_owned()]).await.expect("parents");
        assert_eq!(parents, BTreeMap::from([("ATT00001".to_owned(), "P".to_owned())]));
        let tags = store.facet("zotero.parent_item.tags", Filter::must([level_condition(Level::Chunk)]), 10).await;
        assert_eq!(tags.expect("facets"), [(json!("a"), 3)], "the chunks' tags, counted");
        let pages = store.facet(CHUNK_PAGES, Filter::default(), 10).await.expect("facets");
        assert_eq!(pages, [(json!(2), 3), (json!(3), 3)]);

        let dense = |limit, filter| PointQuery {
            branches: vec![Branch {
                input: VectorValue::Dense(vec![1.0, 0.0, 0.0]),
                ..dense_branch("body", limit, filter)
            }],
            fusion: None,
            filter: None,
            limit,
            group_by: None,
        };
        let hits = store.query(&dense(2, None)).await.expect("searches");
        assert_eq!(hits.len(), 2);
        assert!(hits[0].0 >= hits[1].0, "best first");
        let grouped = store
            .query(&PointQuery {
                group_by: Some(ITEM_KEY.to_owned()),
                ..dense(10, None)
            })
            .await
            .expect("groups");
        assert_eq!(grouped.len(), 1, "one hit per item");
        let retrieved = store.retrieve(&[ids[1].to_owned(), "00000000-0000-5000-8000-0000000000ff".to_owned()]).await;
        let retrieved = retrieved.expect("retrieves");
        assert_eq!(retrieved.len(), 1, "absent IDs are skipped");
        assert_eq!(retrieved[0]["index"]["chunk_id"], ids[1]);

        store.delete_stale("ATT00001", "new").await.expect("deletes stale");
        let links = AttachmentLinks::new(
            crate::zotero::indexing_source::LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 1),
            "P",
            "ATT00001",
        );
        store.set_parent("ATT00001", &json!({"key": "P", "title": "New"}), &links, "h2").await.expect("sets parent");
        let payloads = store.query(&dense(10, None)).await.expect("searches");
        let updated = payloads
            .iter()
            .map(|(_, payload)| payload)
            .find(|payload| payload["zotero"]["attachment"]["key"] == "ATT00001")
            .expect("updated point");
        assert_eq!(updated["links"], links.root(&[2, 3]), "per-point page links");
        assert_eq!(updated["zotero"]["parent_item"], json!({"key": "P", "title": "New"}), "replaced wholesale");
        assert_eq!(updated["index"]["fingerprint"], "new", "the rest of `index` is kept");
        let state = store.indexed_state().await.expect("state");
        assert_eq!(state.attachments["ATT00001"].fingerprints, BTreeSet::from(["new".to_owned()]));
        assert_eq!(state.attachments["ATT00001"].parent_hashes, BTreeSet::from(["h2".to_owned()]));
        assert_eq!(state.documents["P"].parent_hashes, BTreeSet::from(["h1".to_owned()]), "documents untouched");

        store.delete_stale_documents(&[("P".to_owned(), "d1".to_owned())]).await.expect("keeps current");
        assert!(store.indexed_state().await.expect("state").documents.contains_key("P"));
        store.delete_stale_documents(&[("P".to_owned(), "d2".to_owned())]).await.expect("deletes stale");
        assert!(store.indexed_state().await.expect("state").documents.is_empty());

        store.delete_attachments(&["ATT00002".to_owned()]).await.expect("deletes attachment");
        assert_eq!(
            store.indexed_state().await.expect("state").attachments.keys().collect::<Vec<_>>(),
            vec!["ATT00001"]
        );
        store.delete_documents(&["P".to_owned()]).await.expect("deletes nothing more");

        store.recreate(&schema(&[("body", 4)], &[]), "main").await.expect("recreates with a new size");
        assert_eq!(store.indexed_state().await.expect("state"), IndexedState::default());
        store.delete_collection().await.expect("drops");
        assert!(!store.collection_exists().await.expect("exists"));
    }

    /// Pins the server-side BM25 request shape against `$QDRANT_URL` (Qdrant 1.15.2+; verified on
    /// 1.20.3): stemming, language and extra stopwords, `none`, filters, and fusion with a dense
    /// branch. `QDRANT_URL=http://localhost:6334 cargo nextest run --run-ignored only live_bm25`.
    #[tokio::test]
    #[ignore = "needs a running Qdrant; set QDRANT_URL"]
    async fn live_bm25_vectors() {
        let Some(store) = live_store() else {
            return;
        };
        let desired = schema(&[("body", 3)], &["keywords", "raw"]);
        store.ensure_collection(&desired, "main").await.expect("creates");
        let english = Bm25Config::default();
        let raw = Bm25Config {
            language: NO_LANGUAGE.to_owned(),
            stopwords: Vec::new(),
        };
        let point = |id: &str, item: &str, text: &str, vector: [f32; 3]| Point {
            id: id.to_owned(),
            vectors: BTreeMap::from([
                ("body".to_owned(), VectorValue::Dense(vector.to_vec())),
                (
                    "keywords".to_owned(),
                    VectorValue::Bm25 {
                        text: text.to_owned(),
                        config: english.clone(),
                    },
                ),
                (
                    "raw".to_owned(),
                    VectorValue::Bm25 {
                        text: text.to_owned(),
                        config: raw.clone(),
                    },
                ),
            ]),
            payload: json!({
                "zotero": {"parent_item": {"key": item}, "attachment": {"key": "ATT"}},
                "chunk": {"text": text},
                "index": {"level": "chunk", "fingerprint": "f", "parent_hash": "h"},
            }),
        };
        store
            .upsert(vec![
                point(
                    "00000000-0000-5000-8000-000000000001",
                    "ITEM1",
                    "kinetic orders of the \\mathbf{g} matrix",
                    [1.0, 0.0, 0.0],
                ),
                point(
                    "00000000-0000-5000-8000-000000000002",
                    "ITEM2",
                    "running the kinetic order models",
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
        let keyword = |vector: &str, text: &str, config: &Bm25Config, filter: Option<Filter>| PointQuery {
            branches: vec![Branch {
                vector: vector.to_owned(),
                input: VectorValue::Bm25 {
                    text: text.to_owned(),
                    config: config.clone(),
                },
                filter,
                limit: 10,
            }],
            fusion: None,
            filter: None,
            limit: 10,
            group_by: None,
        };
        let items = |hits: Vec<(f32, Value)>| -> Vec<String> {
            hits.iter()
                .map(|(_, payload)| payload["zotero"]["parent_item"]["key"].as_str().unwrap_or("").to_owned())
                .collect()
        };
        let hits = store.query(&keyword("keywords", "kinetic order", &english, None)).await.expect("keyword");
        assert_eq!(hits.len(), 2, "gardens does not match");
        assert!(store.query(&keyword("keywords", "run", &english, None)).await.expect("stem").len() == 1, "stemmed");
        assert!(store.query(&keyword("keywords", "the", &english, None)).await.expect("stopword").is_empty());
        assert!(store.query(&keyword("keywords", "mathbf", &english, None)).await.expect("custom").is_empty());
        assert!(store.query(&keyword("raw", "run", &raw, None)).await.expect("raw").is_empty(), "no stemming");
        assert_eq!(store.query(&keyword("raw", "the", &raw, None)).await.expect("raw").len(), 2, "no stopwords");
        let filtered = store
            .query(&keyword(
                "keywords",
                "kinetic",
                &english,
                Some(Filter::must([Condition::matches(ITEM_KEY, "ITEM2".to_owned())])),
            ))
            .await
            .expect("filtered");
        assert_eq!(items(filtered), ["ITEM2"]);

        let rrf = |k, weights: &[f32]| Fusion::Rrf {
            k,
            weights: weights.to_vec(),
        };
        for fusion in [Fusion::RRF, rrf(Some(60), &[]), rrf(None, &[2.0, 1.0]), Fusion::Dbsf] {
            let item2 = Some(Filter::must([Condition::matches(ITEM_KEY, "ITEM2".to_owned())]));
            let mut hybrid = keyword("keywords", "kinetic orders", &english, item2.clone());
            hybrid.branches.push(Branch {
                input: VectorValue::Dense(vec![0.0, 1.0, 0.0]),
                ..dense_branch("body", 10, item2.clone())
            });
            hybrid.fusion = Some(fusion.clone());
            hybrid.filter = item2;
            let hits = store.query(&hybrid).await.expect("hybrid");
            assert_eq!(items(hits), ["ITEM2", "ITEM2"], "{fusion:?}: both ITEM2 chunks, from the two branches");
        }

        // Weighted RRF (Qdrant 1.17+): the dense branch ranks the gardens chunk first, the keyword
        // branch the two kinetic chunks; the heavier branch decides the best hit.
        let mut weighted = keyword("keywords", "kinetic orders", &english, None);
        weighted.branches.push(Branch {
            input: VectorValue::Dense(vec![0.1, 0.0, 1.0]),
            ..dense_branch("body", 10, None)
        });
        let best =
            |hits: Vec<(f32, Value)>| hits.first().and_then(|(_, payload)| payload.pointer("/chunk/text").cloned());
        let gardens = Some(json!("unrelated prose about gardens"));
        weighted.fusion = Some(rrf(Some(1), &[1.0, 10.0]));
        assert_eq!(best(store.query(&weighted).await.expect("dense-weighted")), gardens, "dense weighs more");
        weighted.fusion = Some(rrf(Some(1), &[10.0, 1.0]));
        assert_ne!(best(store.query(&weighted).await.expect("keyword-weighted")), gardens, "keywords weigh more");
        store.delete_collection().await.expect("drops");
    }
}
