use super::*;
use crate::zotero::indexing_service::AttachmentMetadataResolution;
use crate::zotero::indexing_source::{
    AttachmentMediaType, AttachmentPayloadFields, LibraryType, ObjectVersion, ObservationSource, ParentPayloadFields,
    ServerId, ZoteroObservationIdentity,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Debug, Clone)]
pub(super) struct Source {
    parents: Vec<ResolvedParentItem>,
    attachments: Vec<ResolvedAttachmentMetadata>,
    path: std::path::PathBuf,
    available: Arc<AtomicBool>,
    resolutions: Arc<AtomicUsize>,
    streams: Arc<AtomicUsize>,
    unavailable: BTreeSet<String>,
    metadata_error: Option<String>,
    use_web: bool,
}

impl Source {
    pub(super) fn set_bytes_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }
}

impl IndexingSource for Source {
    fn library(&self) -> LibraryIdentity {
        LibraryIdentity::new(LibraryType::Users, 42)
    }
    async fn resolve_parent<'a>(
        &'a self,
        selector: &'a ItemSelector,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        for parent in &self.parents {
            let matched = match selector {
                ItemSelector::Key(key) => key == &parent.key,
                ItemSelector::ExactTitle(title) => title.matches(parent.payload.title.as_deref().unwrap_or("")),
            };
            if matched {
                return Ok(parent.clone());
            }
            if let ItemSelector::Key(key) = selector
                && self
                    .attachments
                    .iter()
                    .any(|attachment| &attachment.key == key && attachment.parent_key == parent.key)
            {
                let mut parent = parent.clone();
                parent.selected_attachment_key = Some(key.clone());
                return Ok(parent);
            }
        }
        Err(IndexingSourceError::Decode("selector is not present".into()))
    }
    async fn collection_parents<'a>(&'a self, _name: &'a str) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        Ok(self.parents.clone())
    }
    async fn all_parents(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        Ok(self.parents.clone())
    }
    async fn attachment_metadata<'a>(
        &'a self,
        parent: &'a ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError> {
        if self.metadata_error.as_deref() == Some(parent.key.as_str()) {
            return Err(IndexingSourceError::Decode("controlled metadata failure".into()));
        }
        Ok(self
            .attachments
            .iter()
            .filter(|attachment| {
                attachment.parent_key == parent.key
                    && parent.selected_attachment_key.as_ref().is_none_or(|pin| pin == &attachment.key)
            })
            .map(|metadata| AttachmentMetadataResolution {
                key: metadata.key.clone(),
                result: Ok(metadata.clone()),
            })
            .collect())
    }
    async fn resolve_attachment_bytes<'a>(
        &'a self,
        metadata: &'a ResolvedAttachmentMetadata,
    ) -> Result<crate::zotero::indexing_source::ResolvedAttachmentTarget, IndexingSourceError> {
        self.resolutions.fetch_add(1, Ordering::SeqCst);
        if !self.available.load(Ordering::SeqCst) || self.unavailable.contains(&metadata.key) {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::MissingBytes {
                    reason: "source offline".into(),
                },
            });
        }
        Ok(crate::zotero::indexing_source::ResolvedAttachmentTarget {
            key: metadata.key.clone(),
            parent_key: metadata.parent_key.clone(),
            version: metadata.version,
            observation: metadata.observation.clone(),
            media: AttachmentMediaType::from_declared(metadata.payload.content_type.as_deref()),
            filename: metadata.payload.filename.clone(),
            payload: metadata.payload.clone(),
            freshness: metadata.freshness.clone(),
            link_mode: metadata.payload.link_mode.clone(),
            source: if self.use_web {
                AttachmentSource::WebBinary {
                    filename: metadata.payload.filename.clone(),
                    content_type: metadata.payload.content_type.clone(),
                    byte_length: None,
                }
            } else {
                AttachmentSource::LocalStored {
                    path: self.path.clone(),
                }
            },
        })
    }
    async fn open_web_stream<'a>(
        &'a self,
        _target: &'a crate::zotero::indexing_source::ResolvedAttachmentTarget,
    ) -> Result<futures::stream::BoxStream<'static, Result<bytes::Bytes, std::io::Error>>, SourceOutcome> {
        self.streams.fetch_add(1, Ordering::SeqCst);
        if self.use_web {
            Ok(Box::pin(futures::stream::iter([Ok(bytes::Bytes::from_static(b"controlled streamed input"))])))
        } else {
            Err(SourceOutcome::NotConfigured)
        }
    }
}

pub(super) fn fixture(root: &Path) -> (Source, ResolvedStorage) {
    let library = LibraryIdentity::new(LibraryType::Users, 42);
    let observation = ZoteroObservationIdentity::new(
        ObservationSource::Local,
        Some(ObjectVersion(3)),
        Some(ServerId("local-test".into())),
    );
    let parent = ResolvedParentItem {
        key: "PRNT2345".into(),
        version: ObjectVersion(3),
        observation: observation.clone(),
        payload: ParentPayloadFields {
            key: Some("PRNT2345".into()),
            item_type: Some("book".into()),
            title: Some("Research".into()),
            version: Some(3),
            ..Default::default()
        },
        selected_attachment_key: None,
    };
    let payload = AttachmentPayloadFields {
        key: Some("ATCH2345".into()),
        parent_item: Some("PRNT2345".into()),
        item_type: Some("attachment".into()),
        version: Some(3),
        title: Some("Paper".into()),
        filename: Some("paper.pdf".into()),
        content_type: Some("application/pdf".into()),
        link_mode: Some("imported_file".into()),
        ..Default::default()
    };
    let metadata = ResolvedAttachmentMetadata::new(
        library,
        "ATCH2345".into(),
        parent.key.clone(),
        ObjectVersion(3),
        observation,
        payload,
        None,
        None,
        None,
    )
    .expect("valid metadata");
    let path = root.join("input.pdf");
    std::fs::write(&path, b"controlled test input").expect("source");
    (
        Source {
            parents: vec![parent],
            attachments: vec![metadata],
            path,
            available: Arc::new(AtomicBool::new(true)),
            resolutions: Arc::new(AtomicUsize::new(0)),
            streams: Arc::new(AtomicUsize::new(0)),
            unavailable: BTreeSet::new(),
            metadata_error: None,
            use_web: false,
        },
        ResolvedStorage {
            state_path: root.join("state/index.sqlite3"),
            cache_dir: root.join("cache"),
        },
    )
}

#[cfg(unix)]
pub(super) fn backend(root: &Path) -> MineruCliConfig {
    use std::os::unix::fs::PermissionsExt;
    let program = root.join("fake-uvx");
    let script = format!(
        r##"#!/bin/sh
out=''
while [ "$#" -gt 0 ]; do
  case "$1" in -o) out="$2"; shift 2;; *) shift;; esac
done
printf 'run\n' >> '{}'
mkdir -p "$out/doc"
printf 'text' > "$out/doc/paper.md"
printf '%s' '[[{{"type":"paragraph","bbox":[1,2,3,4],"content":{{"paragraph_content":[{{"type":"text","content":"indexed content"}}]}}}}]]' > "$out/doc/paper_content_list_v2.json"
"##,
        root.join("invocations").display()
    );
    std::fs::write(&program, script).expect("program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("permissions");
    MineruCliConfig {
        program: program.to_string_lossy().into_owned(),
        extra_args: vec![],
        timeout: None,
    }
}

#[tokio::test]
async fn dry_run_resolves_metadata_but_creates_no_cache_or_ledger_or_stream() {
    let root = tempfile::tempdir().expect("directory");
    let (source, storage) = fixture(root.path());
    let service = IndexService::new(
        source.clone(),
        storage.clone(),
        MineruCliConfig {
            program: "must-not-run".into(),
            extra_args: vec![],
            timeout: None,
        },
    )
    .expect("service");
    let selectors = SelectorUnion::new(&[], &["PRNT2345".into()], false);
    let plan = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("read-only plan");
    assert_eq!(plan.rows.len(), 1);
    assert_eq!(plan.rows[0].action, Action::Extract);
    assert!(!storage.state_path.exists());
    assert!(!storage.cache_dir.exists());
    assert_eq!(source.streams.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn empty_plan_and_ledger_first_inspection_create_nothing() {
    let root = tempfile::tempdir().expect("directory");
    let (mut source, storage) = fixture(root.path());
    source.parents.clear();
    assert!(!has_tracked_scopes(&storage.state_path, source.library(), None).await.expect("empty ledger"));
    let service = IndexService::new(source, storage.clone(), MineruCliConfig::default()).expect("service");
    let plan = service
        .plan(Workflow::Extract, &SelectorUnion::new(&[], &[], true), None, &BTreeMap::new())
        .await
        .expect("empty source");
    assert_eq!(plan.status(), AggregateStatus::NoWork);
    assert!(service.execute_extract(plan, &CancellationToken::new()).await.expect("no execution").is_empty());
    assert!(!storage.state_path.exists());
    assert!(!storage.cache_dir.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn extraction_retains_valid_artifacts_and_reuses_them_with_source_offline() {
    let root = tempfile::tempdir().expect("directory");
    let (source, storage) = fixture(root.path());
    let service = IndexService::new(source.clone(), storage.clone(), backend(root.path())).expect("service");
    let selectors = SelectorUnion::new(&[], &["PRNT2345".into(), "ATCH2345".into()], false);
    let plan = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("plan");
    assert_eq!(plan.rows.len(), 1);
    let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("execute");
    assert_eq!(outcomes[0].kind, TargetOutcomeKind::Applied);
    let state = SqliteIndexState::open_readonly(&storage.state_path).await.expect("read-only state").expect("exists");
    let identity = TargetIdentity::new(source.library(), "PRNT2345", "ATCH2345").expect("identity");
    let record = state.target(&identity).await.expect("read").expect("extracted");
    assert_eq!(record.extraction_status, ExtractionStatus::Current);
    assert!(record.chunk_materialization_identity.is_none());
    assert!(state.tracked_scopes(source.library(), None).await.expect("no vector scope").is_empty());
    source.available.store(false, Ordering::SeqCst);
    std::fs::remove_file(&source.path).expect("source offline");
    let before = source.resolutions.load(Ordering::SeqCst);
    let plan = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("cache metadata plan");
    assert_eq!(plan.rows[0].action, Action::Unchanged);
    assert_eq!(source.resolutions.load(Ordering::SeqCst), before);
    let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("reuse");
    assert_eq!(outcomes[0].kind, TargetOutcomeKind::Unchanged);
    assert_eq!(std::fs::read_to_string(root.path().join("invocations")).expect("one extraction").lines().count(), 1);
    let vectors = BTreeMap::from([(
        "text".into(),
        VectorInput {
            path: "chunk.content".into(),
            profile: "profile".into(),
            profile_digest: [5; 32],
            required: true,
        },
    )]);
    let plan = service
        .plan(
            Workflow::Add,
            &selectors,
            Some(CollectionSelection {
                logical_key: "logical".into(),
                qdrant_name: "physical".into(),
            }),
            &vectors,
        )
        .await
        .expect("vector plan");
    assert_eq!(plan.rows[0].chunk_count, Some(1));
    assert_eq!(plan.rows[0].vectors[0].action, VectorAction::Add);
    assert_eq!(source.resolutions.load(Ordering::SeqCst), before);
    assert_eq!(source.streams.load(Ordering::SeqCst), 0);
    assert!(matches!(
        service.execute_extract(plan, &CancellationToken::new()).await,
        Err(IndexError::VectorExecutionUnavailable)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn unavailable_target_does_not_prevent_an_independent_extraction() {
    let root = tempfile::tempdir().expect("directory");
    let (mut source, storage) = fixture(root.path());
    let first = &source.attachments[0];
    let mut payload = first.payload.clone();
    payload.key = Some("ATCH2346".into());
    let second = ResolvedAttachmentMetadata::new(
        source.library(),
        "ATCH2346".into(),
        first.parent_key.clone(),
        first.version,
        first.observation.clone(),
        payload,
        None,
        None,
        None,
    )
    .expect("second attachment");
    source.attachments.push(second);
    source.unavailable.insert("ATCH2346".into());
    let service = IndexService::new(source, storage.clone(), backend(root.path())).expect("service");
    let plan = service
        .plan(Workflow::Extract, &SelectorUnion::new(&[], &[], true), None, &BTreeMap::new())
        .await
        .expect("independent plan");
    assert_eq!(plan.status(), AggregateStatus::Partial);
    assert_eq!(plan.rows.len(), 2);
    let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("independent execution");
    assert_eq!(AggregateStatus::from_outcomes(&outcomes), AggregateStatus::Partial);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.kind == TargetOutcomeKind::Applied).count(), 1);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.kind.is_failure()).count(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn bundle_lost_after_planning_is_regenerated_before_stage_completion() {
    let root = tempfile::tempdir().expect("directory");
    let (source, storage) = fixture(root.path());
    let service = IndexService::new(source.clone(), storage.clone(), backend(root.path())).expect("service");
    let selectors = SelectorUnion::new(&[], &[], true);
    let first = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("plan");
    service.execute_extract(first, &CancellationToken::new()).await.expect("initial extraction");
    let second = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("reuse plan");
    assert_eq!(second.rows[0].action, Action::Unchanged);
    let cache_key = second.prepared[0].key.hex();
    std::fs::remove_file(storage.cache_dir.join(format!("{cache_key}.zip"))).expect("test-owned cache loss");
    let outcomes = service.execute_extract(second, &CancellationToken::new()).await.expect("recover lost bundle");
    assert_eq!(outcomes[0].kind, TargetOutcomeKind::Applied);
    assert_eq!(std::fs::read_to_string(root.path().join("invocations")).expect("invocations").lines().count(), 2);
    assert!(storage.cache_dir.join(format!("{cache_key}.zip")).exists());
}

#[tokio::test]
async fn cancelled_extraction_does_not_create_state_or_start_a_provider() {
    let root = tempfile::tempdir().expect("directory");
    let (source, storage) = fixture(root.path());
    let service = IndexService::new(source, storage.clone(), MineruCliConfig::default()).expect("service");
    let plan = service
        .plan(Workflow::Extract, &SelectorUnion::new(&[], &[], true), None, &BTreeMap::new())
        .await
        .expect("plan");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcomes = service.execute_extract(plan, &cancel).await.expect("cancel");
    assert_eq!(outcomes[0].kind, TargetOutcomeKind::RetryableFailed);
    assert!(!storage.state_path.exists());
    assert!(!storage.cache_dir.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn web_bytes_are_opened_only_for_execution_and_retained_in_the_same_pipeline() {
    let root = tempfile::tempdir().expect("directory");
    let (mut source, storage) = fixture(root.path());
    source.use_web = true;
    std::fs::remove_file(&source.path).expect("no local source bytes");
    let service = IndexService::new(source.clone(), storage.clone(), backend(root.path())).expect("service");
    let plan = service
        .plan(Workflow::Extract, &SelectorUnion::new(&[], &[], true), None, &BTreeMap::new())
        .await
        .expect("metadata and descriptor only");
    assert_eq!(plan.rows[0].source_kind, "web-binary");
    assert_eq!(source.streams.load(Ordering::SeqCst), 0);
    assert!(!storage.state_path.exists());
    assert!(!storage.cache_dir.exists());
    let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("streamed extraction");
    assert_eq!(outcomes[0].kind, TargetOutcomeKind::Applied);
    assert_eq!(source.streams.load(Ordering::SeqCst), 1);
    let plan = service
        .plan(Workflow::Extract, &SelectorUnion::new(&[], &[], true), None, &BTreeMap::new())
        .await
        .expect("cache reuse");
    assert_eq!(plan.rows[0].action, Action::Unchanged);
    assert_eq!(source.streams.load(Ordering::SeqCst), 1);
}

#[test]
fn semantic_profile_fingerprints_track_models_but_not_runtime_budgets_or_secret_values() {
    use crate::config::grammar::{DenseProfileRaw, EmbeddingBackendRaw};
    let mut embedding = EmbeddingRaw {
        dense: BTreeMap::from([(
            "dense".into(),
            DenseProfileRaw {
                backend: "remote".into(),
                model: "model-one".into(),
                dimension: Some(4),
            },
        )]),
        sparse: BTreeMap::new(),
        backends: BTreeMap::from([(
            "remote".into(),
            EmbeddingBackendRaw {
                kind: BackendKind::OpenAiCompatible,
                api_key_env: "UNRESOLVED_TEST_SECRET".into(),
                base_url: Some("https://example.invalid/v1".into()),
                endpoint: None,
                deployment: None,
                api_version: None,
                request_timeout_seconds: 30,
                concurrency: 1,
                max_attempts: 1,
                max_batch_inputs: 2,
                max_input_tokens: 100,
                max_batch_tokens: 200,
            },
        )]),
    };
    let bindings = BTreeMap::from([(
        "text".into(),
        VectorBindingRaw {
            input: "chunk.content".into(),
            embedding: "dense".into(),
            required: true,
            distance: None,
        },
    )]);
    let first = vector_inputs(&bindings, &embedding).expect("pure profile descriptor")["text"].profile_digest;
    embedding.backends.get_mut("remote").expect("backend").request_timeout_seconds = 45;
    embedding.backends.get_mut("remote").expect("backend").api_key_env = "ANOTHER_UNRESOLVED_SECRET".into();
    assert_eq!(vector_inputs(&bindings, &embedding).expect("operational changes")["text"].profile_digest, first);
    embedding.dense.get_mut("dense").expect("profile").model = "model-two".into();
    assert_ne!(vector_inputs(&bindings, &embedding).expect("semantic change")["text"].profile_digest, first);
}

#[cfg(unix)]
#[tokio::test]
async fn one_failed_item_selector_does_not_abort_an_independent_target() {
    let root = tempfile::tempdir().expect("directory");
    let (source, storage) = fixture(root.path());
    let service = IndexService::new(source, storage, backend(root.path())).expect("service");
    let selectors = SelectorUnion::new(&[], &["MISS2345".into(), "PRNT2345".into()], false);
    let plan =
        service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("independent selectors");
    assert_eq!(plan.status(), AggregateStatus::Partial);
    assert_eq!(plan.rows.len(), 2);
    assert!(plan.rows.iter().any(|row| row.selector.as_deref() == Some("MISS2345") && row.action == Action::Blocked));
    let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("continue valid target");
    assert_eq!(AggregateStatus::from_outcomes(&outcomes), AggregateStatus::Partial);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.kind == TargetOutcomeKind::Applied).count(), 1);
}

#[tokio::test]
async fn valid_add_without_compatible_targets_is_no_work_not_deferred_execution() {
    let root = tempfile::tempdir().expect("directory");
    let (mut source, storage) = fixture(root.path());
    source.attachments.clear();
    let service = IndexService::new(source, storage.clone(), MineruCliConfig::default()).expect("service");
    let plan = service
        .plan(
            Workflow::Add,
            &SelectorUnion::new(&[], &["PRNT2345".into()], false),
            Some(CollectionSelection {
                logical_key: "logical".into(),
                qdrant_name: "physical".into(),
            }),
            &BTreeMap::new(),
        )
        .await
        .expect("no compatible PDFs");
    assert_eq!(plan.status(), AggregateStatus::NoWork);
    assert!(!plan.requires_vector_execution());
    assert!(!storage.state_path.exists());
    assert!(!storage.cache_dir.exists());
}

#[tokio::test]
async fn sync_selector_outside_the_tracked_subset_is_successful_no_work() {
    let root = tempfile::tempdir().expect("directory");
    let (mut source, storage) = fixture(root.path());
    let mut parent = source.parents[0].clone();
    parent.key = "PRNT2346".into();
    parent.payload.key = Some(parent.key.clone());
    source.parents.push(parent.clone());
    let first = &source.attachments[0];
    let mut payload = first.payload.clone();
    payload.key = Some("ATCH2346".into());
    payload.parent_item = Some(parent.key.clone());
    source.attachments.push(
        ResolvedAttachmentMetadata::new(
            source.library(),
            "ATCH2346".into(),
            parent.key.clone(),
            first.version,
            first.observation.clone(),
            payload,
            None,
            None,
            None,
        )
        .expect("second target"),
    );
    let state = SqliteIndexState::open(&storage.state_path).await.expect("state");
    let scope =
        ScopeIdentity::new(TargetIdentity::new(source.library(), "PRNT2345", "ATCH2345").expect("target"), "logical")
            .expect("scope");
    state.ensure_collection_target(&scope, "physical", Some(2)).await.expect("tracked first target");
    state.close().await;
    let bytes = std::fs::read(&storage.state_path).expect("ledger before plan");
    let service = IndexService::new(source, storage.clone(), MineruCliConfig::default()).expect("service");
    let plan = service
        .plan(
            Workflow::Sync,
            &SelectorUnion::new(&[], &["PRNT2346".into()], false),
            Some(CollectionSelection {
                logical_key: "logical".into(),
                qdrant_name: "physical".into(),
            }),
            &BTreeMap::new(),
        )
        .await
        .expect("intersection");
    assert_eq!(plan.status(), AggregateStatus::NoWork);
    assert!(!plan.requires_vector_execution());
    assert!(plan.rows.is_empty());
    assert_eq!(std::fs::read(&storage.state_path).expect("unchanged ledger"), bytes);
}
