//! Thin wrapper over `qdrant-client`: the only index state store.
//!
//! One collection with one named dense vector. Point payloads are nested JSON
//! (`zotero.parent_item`, `zotero.attachment`, `chunk`, `index`); dotted names in
//! this module are payload paths.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use qdrant_client::qdrant::vectors_config::Config as VectorsConfigKind;
use qdrant_client::qdrant::{
    CollectionInfo, Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, FieldType, Filter, PayloadIncludeSelector, PointStruct, Query, QueryPointsBuilder, ScrollPointsBuilder,
    SetPayloadPointsBuilder, UpsertPointsBuilder, VectorParamsBuilder, VectorsConfig,
};
use qdrant_client::{Payload, Qdrant};
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

/// Name of the single dense vector.
pub(crate) const DENSE_VECTOR: &str = "dense";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const SCROLL_PAGE_SIZE: u32 = 1000;
const DELETE_BATCH: usize = 100;

const ATTACHMENT_KEY: &str = "zotero.attachment.key";
const FINGERPRINT: &str = "index.fingerprint";
const PARENT_HASH: &str = "index.parent_hash";
const INDEX_ROOT: &str = "index";
const BIBLIOGRAPHY: &str = "chunk.bibliography";

/// Kinds of payload index the collection declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexKind {
    Keyword,
    Integer,
    FullText,
    Bool,
}

impl IndexKind {
    fn field_type(self) -> FieldType {
        match self {
            Self::Keyword => FieldType::Keyword,
            Self::Integer => FieldType::Integer,
            Self::FullText => FieldType::Text,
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
         run `zotero-mcp index rebuild`"
    )]
    DimensionMismatch {
        collection: String,
        existing: u64,
        expected: usize,
    },
    #[error("collection {0:?} has no `dense` named vector; run `zotero-mcp index rebuild`")]
    MissingDenseVector(String),
    #[error("payload is not a JSON object")]
    Payload,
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

    /// Creates the collection when absent, checks the `dense` size when present, and creates
    /// any missing payload index.
    pub(crate) async fn ensure_collection(&self, dimension: usize) -> Result<(), QdrantError> {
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
        let existing =
            dense_size(info.config.and_then(|config| config.params).and_then(|params| params.vectors_config));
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
            if info.payload_schema.contains_key(*field) {
                continue;
            }
            self.client
                .create_field_index(
                    CreateFieldIndexCollectionBuilder::new(&self.collection, *field, kind.field_type()).wait(true),
                )
                .await
                .map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }

    async fn info(&self) -> Result<CollectionInfo, QdrantError> {
        let response =
            self.client.collection_info(&self.collection).await.map_err(|error| self.request_error(error))?;
        Ok(response.result.unwrap_or_default())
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
    pub(crate) async fn recreate(&self, dimension: usize) -> Result<(), QdrantError> {
        self.delete_collection().await?;
        self.ensure_collection(dimension).await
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
        let mut request = QueryPointsBuilder::new(&self.collection)
            .query(Query::new_nearest(vector))
            .using(DENSE_VECTOR)
            .limit(limit)
            .with_payload(true);
        if let Some(filter) = filter {
            request = request.filter(filter);
        }
        let response = self.client.query(request).await.map_err(|error| self.request_error(error))?;
        Ok(response.result.into_iter().map(|point| (point.score, Value::from(Payload::from(point.payload)))).collect())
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

    /// Overwrites `zotero.parent_item` and `index.parent_hash` on the attachment's points
    /// without touching anything else.
    pub(crate) async fn set_parent(
        &self,
        attachment_key: &str,
        parent_item: &Value,
        parent_hash: &str,
    ) -> Result<(), QdrantError> {
        let filter = Filter::must([Condition::matches(ATTACHMENT_KEY, attachment_key.to_owned())]);
        // Qdrant merges the given object into the value at `key`, replacing each child it names.
        // Writing `{"parent_item": …}` at `zotero` therefore replaces the parent item wholesale (so
        // fields deleted in Zotero disappear) and keeps `zotero.attachment`. The hash goes last: a
        // crash in between leaves a mismatch that the next sync repairs.
        for (key, value) in
            [("zotero", json!({"parent_item": parent_item})), (INDEX_ROOT, json!({"parent_hash": parent_hash}))]
        {
            let payload = Payload::try_from(value).map_err(|_| QdrantError::Payload)?;
            self.client
                .set_payload(
                    SetPayloadPointsBuilder::new(&self.collection, payload)
                        .points_selector(filter.clone())
                        .key(key)
                        .wait(true),
                )
                .await
                .map_err(|error| self.request_error(error))?;
        }
        Ok(())
    }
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
        assert_eq!(of(IndexKind::Keyword).len(), 6);
        assert!(PAYLOAD_INDEXES.iter().any(|(name, _)| *name == ATTACHMENT_KEY));
        assert!(PAYLOAD_INDEXES.iter().any(|(name, _)| *name == FINGERPRINT));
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
            collection: format!("zotero_mcp_test_{}", uuid::Uuid::new_v4().simple()),
            api_key_env: None,
        };
        let store = QdrantStore::new(&config, None).expect("client");
        assert!(!store.collection_exists().await.expect("exists"));
        store.ensure_collection(3).await.expect("creates");
        store.ensure_collection(3).await.expect("idempotent");
        let mismatch = store.ensure_collection(4).await.expect_err("size mismatch");
        assert!(mismatch.to_string().contains("index rebuild"), "{mismatch}");

        let point = |id: &str, attachment: &str, fingerprint: &str, hash: &str, vector: [f32; 3]| Point {
            id: id.to_owned(),
            vector: vector.to_vec(),
            payload: json!({
                "zotero": {"parent_item": {"key": "P", "title": "Old", "tags": ["a"]},
                           "attachment": {"key": attachment}},
                "chunk": {"text": "t"},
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
        store.set_parent("ATT00001", &json!({"key": "P", "title": "New"}), "h2").await.expect("sets parent");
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

        store.recreate(4).await.expect("recreates with a new size");
        assert!(store.indexed_state().await.expect("state").is_empty());
        store.delete_collection().await.expect("drops");
        assert!(!store.collection_exists().await.expect("exists"));
    }
}
