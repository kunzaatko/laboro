use std::collections::BTreeMap;

use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::tempdir;
use uuid::Uuid;

use super::*;
use crate::semantic::extraction::mineru::MineruProvenance;
use crate::semantic::planning::{
    CollectionSelection, ConfirmedVectorSync, DesiredPoint, DesiredVectorMembership, PointDeletion, PriorMembership,
};
use crate::semantic::point_identity::PointIdentityInputs;
use crate::semantic::provenance::{
    CanonicalProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, SourceTier,
};
use crate::semantic::provider::ProviderId;
use crate::zotero::indexing_source::{AttachmentFreshnessIdentity, LibraryIdentity, LibraryType, ServerId};

fn library(id: u64) -> LibraryIdentity {
    LibraryIdentity::new(LibraryType::Users, id)
}

fn target(library: LibraryIdentity) -> TargetIdentity {
    TargetIdentity::new(library, "PARENT01", "ATTACH01").unwrap()
}

fn freshness_for(
    library: LibraryIdentity,
    attachment_key: &str,
    filename: &str,
    mtime: &str,
) -> AttachmentFreshnessIdentity {
    AttachmentFreshnessIdentity::new(
        library,
        attachment_key,
        filename,
        Some("0123456789abcdef0123456789abcdef"),
        Some(mtime),
        Some(1234),
    )
    .unwrap()
}

fn observation(
    target: TargetIdentity,
    filename: &str,
    mtime: &str,
    version: u64,
    digest: [u8; 32],
) -> TargetObservation {
    TargetObservation {
        freshness: freshness_for(target.library, &target.attachment_key, filename, mtime),
        target,
        source: ObservationSource::Local,
        server_id: Some(ServerId("local-instance-1".to_owned())),
        object_version: Some(version),
        payload_digest: digest,
        observed_at_ms: 1_700_000_000_000,
    }
}

fn provenance(target: &TargetIdentity, version: i64) -> CanonicalProvenance {
    CanonicalProvenance {
        content: ContentProvenance {
            item_key: target.parent_key.clone(),
            attachment_key: Some(target.attachment_key.clone()),
            source_version: Some(version),
            source_tier: SourceTier::RichProvider,
        },
        extraction: ExtractionProvenance {
            provider_kind: "mineru".to_owned(),
            processing_identity: "mineru@1.2.3".to_owned(),
            parser_schema: "content_list_v2/1".to_owned(),
        },
        provider: PersistedProviderProvenance::Mineru(MineruProvenance {
            kind: Some("paragraph".to_owned()),
        }),
    }
}

fn extraction_success(
    target: &TargetIdentity,
    filename: &str,
    mtime: &str,
    version: u64,
    digest: [u8; 32],
) -> ExtractionSuccess {
    ExtractionSuccess {
        indexed_object_version: Some(version),
        indexed_at_ms: 1_700_000_000_123,
        payload_digest: digest,
        freshness: freshness_for(target.library, &target.attachment_key, filename, mtime),
        extraction_processing_identity: "mineru@1.2.3".to_owned(),
        artifact_bundle_identity: "sha256:bundle-a".to_owned(),
        provider_document_identity: "doc:attachment".to_owned(),
        parser_identity: "content_list_v2/1".to_owned(),
        chunk_materialization_identity: Some("chunker:1".to_owned()),
        chunk_manifest_digest: Some([9; 32]),
        rendering_materialization_identity: Some("render:1".to_owned()),
        provenance: provenance(target, version as i64),
    }
}

fn vector(name: &str, input: &str) -> DesiredVectorMembership {
    DesiredVectorMembership {
        name: name.to_owned(),
        embedding_profile: format!("profile-{name}"),
        embedding_profile_digest: [0x11; 32],
        payload_path: "chunk.content".to_owned(),
        input: input.to_owned(),
        input_digest: Sha256::digest(input.as_bytes()).into(),
    }
}

#[allow(clippy::too_many_arguments)] // Mirrors the immutable plan contract for focused ledger fixtures.
fn plan(
    target: &TargetIdentity,
    logical_collection: &str,
    qdrant_collection: &str,
    target_generation: u64,
    schema_generation: u64,
    schema_digest: [u8; 32],
    vectors: Vec<DesiredVectorMembership>,
    prior_memberships: Vec<PriorMembership>,
    deletions: Vec<PointDeletion>,
) -> (VectorSyncPlan, Uuid) {
    let point_inputs = PointIdentityInputs::new(
        target.library,
        &target.parent_key,
        &target.attachment_key,
        freshness_for(target.library, &target.attachment_key, "paper.pdf", "11"),
        ProviderId::Mineru,
        "mineru@1.2.3",
        "doc:attachment",
        "chunker:v1",
        "cfg:sha256:1",
        0,
    )
    .unwrap();
    let point_id = point_inputs.point_uuid().unwrap();
    let desired_points = if vectors.is_empty() {
        Vec::new()
    } else {
        vec![DesiredPoint {
            inputs: point_inputs,
            payload: json!({"chunk": {"content": "the desired text"}}),
            vectors,
        }]
    };
    let value = VectorSyncPlan::build(
        Uuid::new_v4(),
        target.library,
        target.parent_key.clone(),
        target.attachment_key.clone(),
        CollectionSelection {
            logical_key: logical_collection.to_owned(),
            qdrant_name: qdrant_collection.to_owned(),
        },
        target_generation,
        schema_generation,
        schema_digest,
        desired_points,
        prior_memberships,
        deletions,
    )
    .unwrap();
    (value, point_id)
}

fn confirmation(plan: &VectorSyncPlan) -> ConfirmedVectorSync {
    ConfirmedVectorSync {
        job_id: plan.job_id,
        library_type: plan.library.library_type,
        library_id: plan.library.library_id,
        parent_key: plan.parent_key.clone(),
        attachment_key: plan.attachment_key.clone(),
        logical_collection: plan.logical_collection.clone(),
        qdrant_collection: plan.qdrant_collection.clone(),
        target_generation: plan.target_generation,
        schema_generation: plan.schema_generation,
        schema_digest: plan.schema_digest,
        plan_digest: plan.digest().unwrap(),
        resulting_memberships: plan.expected_memberships().unwrap(),
    }
}

fn schema(vectors: &[(&str, i64)], indexes: &[(&str, &str)]) -> CollectionSchemaSnapshot {
    CollectionSchemaSnapshot {
        vectors: vectors
            .iter()
            .map(|(name, dimension)| ((*name).to_owned(), json!({"kind": "dense", "dimension": dimension})))
            .collect::<BTreeMap<_, _>>(),
        payload_indexes: indexes
            .iter()
            .map(|(path, index_type)| ((*path).to_owned(), json!({"type": index_type})))
            .collect(),
    }
}

async fn apply_schema(
    state: &SqliteIndexState,
    logical_collection: &str,
    desired: &CollectionSchemaSnapshot,
) -> (u64, [u8; 32]) {
    match state.claim_collection_schema(logical_collection, desired).await.unwrap() {
        SchemaClaimResult::Claimed {
            generation,
            digest,
        } => {
            state.confirm_collection_schema(logical_collection, generation, digest).await.unwrap();
            (generation, digest)
        }
        SchemaClaimResult::AlreadyApplied {
            generation,
            digest,
        } => (generation, digest),
        result => panic!("expected a schema claim, got {result:?}"),
    }
}

#[tokio::test]
async fn opens_wal_full_foreign_keys_and_single_connection_then_readonly_without_creating_state() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("ledger.sqlite3");
    assert!(SqliteIndexState::open_readonly(&path).await.unwrap().is_none());
    assert!(!path.exists(), "read-only open must not create the database");

    let state = SqliteIndexState::open(&path).await.unwrap();
    assert_eq!(state.pool.size(), 1);
    let mut connection = state.pool.acquire().await.unwrap();
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode").fetch_one(&mut *connection).await.unwrap();
    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous").fetch_one(&mut *connection).await.unwrap();
    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys").fetch_one(&mut *connection).await.unwrap();
    let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout").fetch_one(&mut *connection).await.unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert_eq!(synchronous, 2, "FULL synchronous mode is SQLite value 2");
    assert_eq!(foreign_keys, 1);
    assert_eq!(busy_timeout, 5000);
    drop(connection);
    let identity = TargetIdentity::new(library(1), "PARENT01", "ATTACH01").unwrap();
    let scope = ScopeIdentity::new(identity.clone(), "logical-a").unwrap();
    state.ensure_collection_target(&scope, "qdrant-a", None).await.unwrap();

    let was_wal = path.with_extension("sqlite3-wal").exists();
    let was_shm = path.with_extension("sqlite3-shm").exists();
    let view = SqliteIndexState::open_readonly(&path).await.unwrap().unwrap();
    assert!(view.target(&identity).await.unwrap().is_some(), "read-only view sees committed WAL state");
    assert!(view.ensure_collection_target(&scope, "qdrant-a", None).await.is_err());
    view.pool.close().await;
    assert_eq!(path.with_extension("sqlite3-wal").exists(), was_wal);
    assert_eq!(path.with_extension("sqlite3-shm").exists(), was_shm);

    state.pool.close().await;
    let was_wal = path.with_extension("sqlite3-wal").exists();
    let was_shm = path.with_extension("sqlite3-shm").exists();
    let view = SqliteIndexState::open_readonly(&path).await.unwrap().unwrap();
    assert!(view.target(&identity).await.unwrap().is_some());
    view.pool.close().await;
    assert_eq!(path.with_extension("sqlite3-wal").exists(), was_wal);
    assert_eq!(path.with_extension("sqlite3-shm").exists(), was_shm);
}

#[tokio::test]
async fn refuses_to_modify_an_existing_non_ledger_database() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("user.sqlite3");
    let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap();
    sqlx::query("CREATE TABLE user_data (value TEXT NOT NULL)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO user_data (value) VALUES ('keep')").execute(&pool).await.unwrap();
    pool.close().await;
    let original_length = std::fs::metadata(&path).unwrap().len();

    assert!(matches!(SqliteIndexState::open(&path).await, Err(StateError::UnmanagedDatabase)));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), original_length);
    assert!(!writer_guard_path(&path).unwrap().exists(), "unmanaged databases must not get a writer sidecar");
    assert!(!path.with_extension("sqlite3-wal").exists());
    assert!(!path.with_extension("sqlite3-shm").exists());
    let reopened = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(&path).read_only(true))
        .await
        .unwrap();
    let value: String = sqlx::query_scalar("SELECT value FROM user_data").fetch_one(&reopened).await.unwrap();
    assert_eq!(value, "keep");
    reopened.close().await;
}

#[tokio::test]
async fn observations_and_successful_extraction_are_separate_and_guarded_by_current_source_identity() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("state.sqlite3")).await.unwrap();
    let identity = target(library(3));
    let digest_a = [1; 32];
    state.record_target_observation(&observation(identity.clone(), "paper.pdf", "11", 7, digest_a)).await.unwrap();
    state
        .record_extraction_success(&identity, &extraction_success(&identity, "paper.pdf", "11", 7, digest_a))
        .await
        .unwrap();
    let prior = state.target(&identity).await.unwrap().unwrap();
    assert_eq!(prior.extraction_status, ExtractionStatus::Current);
    assert_eq!(prior.artifact_bundle_identity.as_deref(), Some("sha256:bundle-a"));
    assert_eq!(prior.indexed_at_ms, Some(1_700_000_000_123));

    let digest_b = [2; 32];
    state.record_target_observation(&observation(identity.clone(), "paper-new.pdf", "12", 8, digest_b)).await.unwrap();
    let stale_attempt = state
        .record_extraction_success(&identity, &extraction_success(&identity, "paper.pdf", "11", 7, digest_a))
        .await;
    assert!(stale_attempt.is_err(), "late extraction cannot overwrite a newer observation");
    let after = state.target(&identity).await.unwrap().unwrap();
    assert_eq!(after.extraction_status, ExtractionStatus::Stale);
    assert_eq!(after.artifact_bundle_identity, prior.artifact_bundle_identity);
    assert_eq!(after.indexed_payload_digest, prior.indexed_payload_digest);
    assert_eq!(after.indexed_at_ms, prior.indexed_at_ms);

    let overflow = TargetObservation {
        object_version: Some(u64::MAX),
        ..observation(identity.clone(), "paper-new.pdf", "12", 8, digest_b)
    };
    assert!(matches!(state.record_target_observation(&overflow).await, Err(StateError::IntegerOverflow(_))));
}

#[tokio::test]
async fn source_cursor_partitions_are_independent_and_interval_jobs_roll_back_with_cursor() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("cursor.sqlite3")).await.unwrap();
    let library = library(9);
    let local_server = ServerId("server-one".to_owned());
    let local = CursorPartition::new(ObservationSource::Local, Some(&local_server), library).unwrap();
    let web = CursorPartition::new(ObservationSource::Web, None, library).unwrap();
    assert!(CursorPartition::new(ObservationSource::Local, None, library).is_err());
    assert!(CursorPartition::new(ObservationSource::Web, Some(&local_server), library).is_err());
    assert!(StableSourceInterval::new(local.clone(), None, &[10, 11], 11, false, Vec::new()).is_err());
    assert!(StableSourceInterval::new(local.clone(), None, &[10], 10, true, Vec::new()).is_err());

    let interval = StableSourceInterval::new(local.clone(), None, &[10, 10], 10, false, Vec::new()).unwrap();
    state.commit_source_interval(&interval).await.unwrap();
    assert_eq!(state.cursor(&local).await.unwrap(), Some(10));
    assert_eq!(state.cursor(&web).await.unwrap(), None);
    let other_server =
        CursorPartition::new(ObservationSource::Local, Some(&ServerId("server-two".to_owned())), library).unwrap();
    assert_eq!(state.cursor(&other_server).await.unwrap(), None);

    apply_schema(&state, "cursor-jobs", &schema(&[("dense", 3)], &[])).await;
    let target_a = target(library);
    let target_b = TargetIdentity::new(library, "PARENT02", "ATTACH02").unwrap();
    let scope_a = ScopeIdentity::new(target_a.clone(), "cursor-jobs").unwrap();
    let scope_b = ScopeIdentity::new(target_b.clone(), "cursor-jobs").unwrap();
    state.ensure_collection_target(&scope_a, "qdrant", None).await.unwrap();
    state.ensure_collection_target(&scope_b, "qdrant", None).await.unwrap();
    let (active, _) = plan(
        &target_b,
        "cursor-jobs",
        "qdrant",
        1,
        1,
        state.collection_schema("cursor-jobs").await.unwrap().unwrap().applied_digest.unwrap(),
        vec![vector("dense", "active")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&active).await.unwrap();
    state.claim_job(active.job_id).await.unwrap();
    state.confirm_plan(&active, &confirmation(&active)).await.unwrap();
    let (first, _) = plan(
        &target_a,
        "cursor-jobs",
        "qdrant",
        1,
        1,
        active.schema_digest,
        vec![vector("dense", "first")],
        Vec::new(),
        Vec::new(),
    );
    let (blocked, _) = plan(
        &target_b,
        "cursor-jobs",
        "qdrant",
        2,
        1,
        active.schema_digest,
        vec![vector("dense", "successor")],
        Vec::new(),
        Vec::new(),
    );
    let blocked_job_id = blocked.job_id;
    let failed_interval = StableSourceInterval::new(
        local.clone(),
        Some(10),
        &[12, 12],
        12,
        false,
        vec![ImmutableJobDraft::upsert(first.clone()), ImmutableJobDraft::upsert(blocked)],
    )
    .unwrap();
    assert!(state.commit_source_interval(&failed_interval).await.is_err());
    assert_eq!(state.cursor(&local).await.unwrap(), Some(10));
    assert!(state.job(first.job_id).await.unwrap().is_none());
    assert!(state.job(blocked_job_id).await.unwrap().is_none());
    assert_eq!(state.collection_target(&scope_a).await.unwrap().unwrap().desired_generation, 0);
    let scope_b_record = state.collection_target(&scope_b).await.unwrap().unwrap();
    assert_eq!(scope_b_record.desired_generation, 1);
    assert_eq!(scope_b_record.applied_generation, 1);
    assert_eq!(state.memberships(&scope_b).await.unwrap().len(), 1);
}

#[tokio::test]
async fn enqueue_requires_exact_scope_priors_and_reuses_applied_job_ids() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("prior-fence.sqlite3")).await.unwrap();
    let target_a = target(library(10));
    let target_b = TargetIdentity::new(target_a.library, "PARENT02", "ATTACH02").unwrap();
    let scope_a = ScopeIdentity::new(target_a.clone(), "prior-fence").unwrap();
    let scope_b = ScopeIdentity::new(target_b.clone(), "prior-fence").unwrap();
    state.ensure_collection_target(&scope_a, "qdrant-prior-fence", None).await.unwrap();
    state.ensure_collection_target(&scope_b, "qdrant-prior-fence", None).await.unwrap();
    let (schema_generation, schema_digest) =
        apply_schema(&state, "prior-fence", &schema(&[("dense", 3), ("sparse", 3)], &[])).await;

    let (first, foreign_point) = plan(
        &target_b,
        "prior-fence",
        "qdrant-prior-fence",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "dense input"), vector("sparse", "sparse input")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&first).await.unwrap();
    state.claim_job(first.job_id).await.unwrap();
    state.confirm_plan(&first, &confirmation(&first)).await.unwrap();
    let complete_prior_set = first.expected_memberships().unwrap();
    assert_eq!(complete_prior_set.len(), 2);

    let (foreign_deletion, _) = plan(
        &target_a,
        "prior-fence",
        "qdrant-prior-fence",
        1,
        schema_generation,
        schema_digest,
        Vec::new(),
        complete_prior_set.clone(),
        vec![PointDeletion {
            point_uuid: foreign_point,
            vector_name: None,
        }],
    );
    assert!(matches!(state.enqueue_deletion_plan(&foreign_deletion).await, Err(StateError::Conflict(_))));
    assert_eq!(state.collection_target(&scope_a).await.unwrap().unwrap().desired_generation, 0);
    assert!(state.job(foreign_deletion.job_id).await.unwrap().is_none());

    let (omitted, _) = plan(
        &target_b,
        "prior-fence",
        "qdrant-prior-fence",
        2,
        schema_generation,
        schema_digest,
        vec![vector("dense", "dense input"), vector("sparse", "sparse input")],
        Vec::new(),
        Vec::new(),
    );
    assert!(matches!(state.enqueue_plan(&omitted).await, Err(StateError::Conflict(_))));
    let unchanged = state.collection_target(&scope_b).await.unwrap().unwrap();
    assert_eq!(unchanged.desired_generation, 1);
    assert_eq!(unchanged.applied_generation, 1);
    assert!(state.job(omitted.job_id).await.unwrap().is_none());
    assert_eq!(state.memberships(&scope_b).await.unwrap().len(), 2);

    let mut reordered_prior_set = complete_prior_set;
    reordered_prior_set.reverse();
    let (successor, _) = plan(
        &target_b,
        "prior-fence",
        "qdrant-prior-fence",
        2,
        schema_generation,
        schema_digest,
        vec![vector("dense", "dense input")],
        reordered_prior_set,
        vec![PointDeletion {
            point_uuid: foreign_point,
            vector_name: Some("sparse".to_owned()),
        }],
    );
    assert!(matches!(state.enqueue_plan(&successor).await.unwrap(), EnqueueResult::Created(_)));
    state.claim_job(successor.job_id).await.unwrap();
    state.confirm_plan(&successor, &confirmation(&successor)).await.unwrap();
    assert_eq!(state.memberships(&scope_b).await.unwrap().len(), 1);

    // Reusing the applied first job is idempotent even though its priors no
    // longer describe the current scope and its replay snapshot was pruned.
    match state.enqueue_plan(&first).await.unwrap() {
        EnqueueResult::Reused(job) => {
            assert_eq!(job.job_id, first.job_id);
            assert_eq!(job.state, JobState::Applied);
            assert!(job.snapshot_json.is_none());
        }
        result => panic!("expected applied job reuse, got {result:?}"),
    }
}

#[tokio::test]
async fn ordinary_upsert_preserves_retired_rows_but_target_deletion_prunes_them() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("retired-fence.sqlite3")).await.unwrap();
    let identity = target(library(11));
    let scope = ScopeIdentity::new(identity.clone(), "retired-fence").unwrap();
    state.ensure_collection_target(&scope, "qdrant-retired-fence", None).await.unwrap();
    let (schema_generation, schema_digest) = apply_schema(&state, "retired-fence", &schema(&[("dense", 3)], &[])).await;
    let (first, point_uuid) = plan(
        &identity,
        "retired-fence",
        "qdrant-retired-fence",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "retained input")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&first).await.unwrap();
    state.claim_job(first.job_id).await.unwrap();
    state.confirm_plan(&first, &confirmation(&first)).await.unwrap();

    let mut connection = state.pool.acquire().await.unwrap();
    let collection_target_id: i64 = sqlx::query_scalar(
        r#"SELECT ct.collection_target_id FROM collection_targets ct
           JOIN targets t ON t.target_id = ct.target_id
           WHERE t.library_id = ? AND t.parent_key = ? AND t.attachment_key = ?
             AND ct.logical_collection = ?"#,
    )
    .bind(identity.library.library_id as i64)
    .bind(&identity.parent_key)
    .bind(&identity.attachment_key)
    .bind(&scope.logical_collection)
    .fetch_one(&mut *connection)
    .await
    .unwrap();
    sqlx::query("UPDATE point_memberships SET lifecycle = 'retired' WHERE collection_target_id = ?")
        .bind(collection_target_id)
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);

    let prior = first.expected_memberships().unwrap();
    let deletion = PointDeletion {
        point_uuid,
        vector_name: None,
    };
    let (ordinary, _) = plan(
        &identity,
        "retired-fence",
        "qdrant-retired-fence",
        2,
        schema_generation,
        schema_digest,
        Vec::new(),
        prior.clone(),
        vec![deletion.clone()],
    );
    assert!(matches!(state.enqueue_plan(&ordinary).await, Err(StateError::Conflict(_))));
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().desired_generation, 1);
    assert!(state.job(ordinary.job_id).await.unwrap().is_none());
    assert_eq!(state.memberships(&scope).await.unwrap()[0].lifecycle, MembershipLifecycle::Retired);

    let (authoritative, _) = plan(
        &identity,
        "retired-fence",
        "qdrant-retired-fence",
        2,
        schema_generation,
        schema_digest,
        Vec::new(),
        prior,
        vec![deletion],
    );
    assert!(matches!(state.enqueue_deletion_plan(&authoritative).await.unwrap(), EnqueueResult::Created(_)));
    state.claim_job(authoritative.job_id).await.unwrap();
    state.confirm_plan(&authoritative, &confirmation(&authoritative)).await.unwrap();
    assert!(state.memberships(&scope).await.unwrap().is_empty());
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().status, CollectionTargetStatus::Removed);
}

#[tokio::test]
async fn jobs_claim_recover_retry_fail_confirm_and_prune_with_generation_guards() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("jobs.sqlite3");
    let state = SqliteIndexState::open(&path).await.unwrap();
    let identity = target(library(14));
    let scope = ScopeIdentity::new(identity.clone(), "jobs").unwrap();
    state.ensure_collection_target(&scope, "qdrant-jobs", Some(1)).await.unwrap();
    let (schema_generation, schema_digest) = apply_schema(&state, "jobs", &schema(&[("dense", 3)], &[])).await;

    let (first, first_point) = plan(
        &identity,
        "jobs",
        "qdrant-jobs",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "first desired input")],
        Vec::new(),
        Vec::new(),
    );
    assert!(matches!(state.enqueue_plan(&first).await.unwrap(), EnqueueResult::Created(_)));
    assert!(matches!(state.enqueue_plan(&first).await.unwrap(), EnqueueResult::Reused(_)));
    assert_eq!(state.replayable_jobs().await.unwrap()[0].job_id, first.job_id);
    assert!(matches!(state.claim_job(first.job_id).await.unwrap(), ClaimResult::Claimed(_)));
    assert!(matches!(state.claim_job(first.job_id).await.unwrap(), ClaimResult::BusyRetryable(_)));
    state.pool.close().await;
    drop(state);

    let recovered = SqliteIndexState::open(&path).await.unwrap();
    let recovered_job = recovered.job(first.job_id).await.unwrap().unwrap();
    assert_eq!(recovered_job.state, JobState::Retryable);
    assert_eq!(recovered_job.snapshot_json.as_deref(), Some(first.snapshot().unwrap().as_str()));
    assert!(matches!(recovered.claim_job(first.job_id).await.unwrap(), ClaimResult::Claimed(_)));
    let failure = JobFailure::new("transport", "temporary timeout", FailureDisposition::Retryable).unwrap();
    let retryable = recovered.fail_job(first.job_id, 1, first.digest().unwrap(), &failure).await.unwrap();
    assert_eq!(retryable.state, JobState::Retryable);
    assert!(retryable.snapshot_json.is_some());
    assert!(matches!(recovered.claim_job(first.job_id).await.unwrap(), ClaimResult::Claimed(_)));
    let valid_confirmation = confirmation(&first);
    let mut invalid_confirmations = Vec::new();
    let mut invalid = valid_confirmation.clone();
    invalid.job_id = Uuid::new_v4();
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.target_generation += 1;
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.plan_digest = [0; 32];
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.library_id += 1;
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.parent_key = "PARENT02".to_owned();
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.schema_generation += 1;
    invalid_confirmations.push(invalid);
    let mut invalid = valid_confirmation.clone();
    invalid.schema_digest = [0; 32];
    invalid_confirmations.push(invalid);
    for invalid in invalid_confirmations {
        assert!(recovered.confirm_plan(&first, &invalid).await.is_err());
        assert!(recovered.memberships(&scope).await.unwrap().is_empty());
        assert_eq!(recovered.collection_target(&scope).await.unwrap().unwrap().applied_generation, 0);
    }
    recovered.confirm_plan(&first, &valid_confirmation).await.unwrap();
    let applied = recovered.job(first.job_id).await.unwrap().unwrap();
    assert_eq!(applied.state, JobState::Applied);
    assert!(applied.snapshot_json.is_none());
    assert_eq!(recovered.memberships(&scope).await.unwrap().len(), 1);
    assert_eq!(recovered.memberships(&scope).await.unwrap()[0].point_uuid, first_point);
    let scope_record = recovered.collection_target(&scope).await.unwrap().unwrap();
    assert_eq!(scope_record.applied_generation, 1);
    assert!(scope_record.active_job_id.is_none());

    let prior = PriorMembership {
        point_uuid: first_point,
        vector_name: "dense".to_owned(),
    };
    let (deletion, _) = plan(
        &identity,
        "jobs",
        "qdrant-jobs",
        2,
        schema_generation,
        schema_digest,
        Vec::new(),
        vec![prior],
        vec![PointDeletion {
            point_uuid: first_point,
            vector_name: None,
        }],
    );
    assert!(matches!(recovered.enqueue_deletion_plan(&deletion).await, Ok(EnqueueResult::Created(_))));
    assert!(matches!(recovered.claim_job(deletion.job_id).await.unwrap(), ClaimResult::Claimed(_)));
    let wrong = ConfirmedVectorSync {
        target_generation: 1,
        ..confirmation(&deletion)
    };
    assert!(matches!(
        recovered.confirm_plan(&deletion, &wrong).await,
        Err(StateError::Plan(_)) | Err(StateError::StaleConfirmation)
    ));
    assert_eq!(recovered.collection_target(&scope).await.unwrap().unwrap().applied_generation, 1);
    recovered.confirm_plan(&deletion, &confirmation(&deletion)).await.unwrap();
    assert!(recovered.memberships(&scope).await.unwrap().is_empty());
    let deleted = recovered.collection_target(&scope).await.unwrap().unwrap();
    assert_eq!(deleted.status, CollectionTargetStatus::Removed);
    assert_eq!(recovered.target(&identity).await.unwrap().unwrap().target_status, TargetStatus::Removed);
}

#[tokio::test]
async fn writer_guard_prevents_live_recovery_and_readonly_open_never_recovers() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("writer-guard.sqlite3");
    let state = SqliteIndexState::open(&path).await.unwrap();
    let guard_path = writer_guard_path(state.path()).unwrap();
    assert!(guard_path.exists(), "writer guard inode is persistent");

    let identity = target(library(16));
    let scope = ScopeIdentity::new(identity.clone(), "writer-guard").unwrap();
    state.ensure_collection_target(&scope, "qdrant-writer-guard", None).await.unwrap();
    let (schema_generation, schema_digest) = apply_schema(&state, "writer-guard", &schema(&[("dense", 3)], &[])).await;
    let (plan, _) = plan(
        &identity,
        "writer-guard",
        "qdrant-writer-guard",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "dispatching input")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&plan).await.unwrap();
    state.claim_job(plan.job_id).await.unwrap();
    let (active_schema_generation, active_schema_digest) =
        match state.claim_collection_schema("writer-guard", &schema(&[("dense", 3), ("other", 3)], &[])).await.unwrap()
        {
            SchemaClaimResult::Claimed {
                generation,
                digest,
            } => (generation, digest),
            result => panic!("expected a reconciling schema, got {result:?}"),
        };

    let live_job = state.job(plan.job_id).await.unwrap().unwrap();
    let live_schema = state.collection_schema("writer-guard").await.unwrap().unwrap();
    assert_eq!(live_job.state, JobState::Dispatching);
    assert_eq!(live_schema.state, SchemaReconcileState::Reconciling);
    assert_eq!(live_schema.desired_generation, active_schema_generation);
    assert_eq!(live_schema.desired_digest, Some(active_schema_digest));

    // A second independent writable open must return immediately without
    // reaching SQLite configuration, migration, or restart recovery.
    let alias = directory.path().join(".").join("writer-guard.sqlite3");
    assert!(matches!(SqliteIndexState::open(&alias).await, Err(StateError::WriterBusy)));
    assert_eq!(state.job(plan.job_id).await.unwrap().unwrap().state, JobState::Dispatching);
    assert_eq!(
        state.collection_schema("writer-guard").await.unwrap().unwrap().state,
        SchemaReconcileState::Reconciling
    );

    // Read-only planning can inspect the live state but never takes the writer
    // guard or changes active work into retryable work.
    let readonly = SqliteIndexState::open_readonly(&path).await.unwrap().unwrap();
    assert!(readonly.writer_guard.is_none());
    let readonly_job = readonly.job(plan.job_id).await.unwrap().unwrap();
    let readonly_schema = readonly.collection_schema("writer-guard").await.unwrap().unwrap();
    assert_eq!(readonly_job.state, JobState::Dispatching);
    assert_eq!(readonly_job.snapshot_json, live_job.snapshot_json);
    assert_eq!(readonly_schema.state, SchemaReconcileState::Reconciling);
    assert_eq!(readonly_schema.desired_snapshot_json, live_schema.desired_snapshot_json);
    readonly.pool.close().await;
    drop(readonly);

    state.pool.close().await;
    drop(state);
    assert!(guard_path.exists(), "dropping the owner releases but does not unlink the guard inode");

    let recovered = SqliteIndexState::open(&path).await.unwrap();
    let recovered_job = recovered.job(plan.job_id).await.unwrap().unwrap();
    let recovered_schema = recovered.collection_schema("writer-guard").await.unwrap().unwrap();
    assert_eq!(recovered_job.state, JobState::Retryable);
    assert_eq!(recovered_job.snapshot_json, live_job.snapshot_json);
    assert_eq!(recovered_job.plan_digest, live_job.plan_digest);
    assert_eq!(recovered_schema.state, SchemaReconcileState::Retryable);
    assert_eq!(recovered_schema.desired_generation, active_schema_generation);
    assert_eq!(recovered_schema.desired_digest, Some(active_schema_digest));
    assert_eq!(recovered_schema.desired_snapshot_json, live_schema.desired_snapshot_json);
}

#[tokio::test]
async fn busy_writer_guard_does_not_create_a_new_database() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("not-created-yet.sqlite3");
    let canonical_path = canonical_writable_path(&path).await.unwrap();
    let owner = acquire_writer_guard(&canonical_path).await.unwrap();
    assert!(!path.exists());

    assert!(matches!(SqliteIndexState::open(&path).await, Err(StateError::WriterBusy)));
    assert!(!path.exists(), "a busy second open must not initialize a database");

    drop(owner);
    let state = SqliteIndexState::open(&path).await.unwrap();
    assert!(path.exists());
    state.pool.close().await;
}

#[tokio::test]
async fn owned_crash_wal_without_shared_memory_is_validated_before_recovery() {
    let directory = tempdir().unwrap();
    let live_path = directory.path().join("live.sqlite3");
    let live = SqliteIndexState::open(&live_path).await.unwrap();
    let identity = target(library(17));
    let scope = ScopeIdentity::new(identity.clone(), "crash-wal").unwrap();
    live.ensure_collection_target(&scope, "qdrant-crash-wal", None).await.unwrap();
    let (schema_generation, schema_digest) = apply_schema(&live, "crash-wal", &schema(&[("dense", 3)], &[])).await;
    let (job, _) = plan(
        &identity,
        "crash-wal",
        "qdrant-crash-wal",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "recover WAL snapshot")],
        Vec::new(),
        Vec::new(),
    );
    live.enqueue_plan(&job).await.unwrap();
    live.claim_job(job.job_id).await.unwrap();
    let expected_snapshot = live.job(job.job_id).await.unwrap().unwrap().snapshot_json.unwrap();

    // Copy the committed database and WAL as a crash image, deliberately
    // omitting SQLite's transient shared-memory index.
    let crash_path = directory.path().join("crash.sqlite3");
    let live_wal = live_path.with_extension("sqlite3-wal");
    let crash_wal = crash_path.with_extension("sqlite3-wal");
    let crash_shm = crash_path.with_extension("sqlite3-shm");
    assert!(live_wal.exists(), "active WAL writer must have a WAL sidecar");
    std::fs::copy(&live_path, &crash_path).unwrap();
    std::fs::copy(&live_wal, &crash_wal).unwrap();
    assert!(!crash_shm.exists());

    let recovered = SqliteIndexState::open(&crash_path).await.unwrap();
    let recovered_job = recovered.job(job.job_id).await.unwrap().unwrap();
    assert_eq!(recovered_job.state, JobState::Retryable);
    assert_eq!(recovered_job.snapshot_json.as_deref(), Some(expected_snapshot.as_str()));
    assert_eq!(recovered_job.plan_digest, job.digest().unwrap());
    recovered.pool.close().await;
    drop(recovered);
    live.pool.close().await;
    drop(live);
}

#[tokio::test]
async fn terminal_job_failure_releases_slot_and_allows_corrected_successor() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("terminal.sqlite3")).await.unwrap();
    let target = target(library(15));
    let scope = ScopeIdentity::new(target.clone(), "terminal").unwrap();
    state.ensure_collection_target(&scope, "qdrant-terminal", None).await.unwrap();
    let (schema_generation, schema_digest) = apply_schema(&state, "terminal", &schema(&[("dense", 4)], &[])).await;
    let (failed, _) = plan(
        &target,
        "terminal",
        "qdrant-terminal",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "bad")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&failed).await.unwrap();
    state.claim_job(failed.job_id).await.unwrap();
    let failure = JobFailure::new("invalid_input", "correct source payload", FailureDisposition::Terminal).unwrap();
    let failed_row = state.fail_job(failed.job_id, 1, failed.digest().unwrap(), &failure).await.unwrap();
    assert_eq!(failed_row.state, JobState::Failed);
    assert!(failed_row.snapshot_json.is_none());
    let scope_record = state.collection_target(&scope).await.unwrap().unwrap();
    assert!(scope_record.active_job_id.is_none());
    assert_eq!(scope_record.applied_generation, 0);

    let (successor, _) = plan(
        &target,
        "terminal",
        "qdrant-terminal",
        2,
        schema_generation,
        schema_digest,
        vec![vector("dense", "corrected")],
        Vec::new(),
        Vec::new(),
    );
    assert!(matches!(state.enqueue_plan(&successor).await.unwrap(), EnqueueResult::Created(_)));
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().desired_generation, 2);
    assert!(state.confirm_plan(&failed, &confirmation(&failed)).await.is_err());
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().applied_generation, 0);
}

#[tokio::test]
async fn embedding_profile_digest_changes_membership_and_job_identity_under_same_label() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("profile-digest.sqlite3")).await.unwrap();
    let identity = target(library(30));
    let scope = ScopeIdentity::new(identity.clone(), "profile-digest").unwrap();
    state.ensure_collection_target(&scope, "qdrant-profile-digest", None).await.unwrap();
    let (schema_generation, schema_digest) =
        apply_schema(&state, "profile-digest", &schema(&[("dense", 3), ("sparse", 3)], &[])).await;
    let mut original_sparse = vector("sparse", "retained sparse input");
    original_sparse.embedding_profile_digest = [0x33; 32];

    let (first, point_uuid) = plan(
        &identity,
        "profile-digest",
        "qdrant-profile-digest",
        1,
        schema_generation,
        schema_digest,
        vec![vector("dense", "same selected input"), original_sparse],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&first).await.unwrap();
    state.claim_job(first.job_id).await.unwrap();
    state.confirm_plan(&first, &confirmation(&first)).await.unwrap();
    let first_memberships = state.memberships(&scope).await.unwrap();
    assert_eq!(first_memberships[0].embedding_profile, "profile-dense");
    assert_eq!(first_memberships[0].embedding_profile_digest, [0x11; 32]);
    assert_eq!(first_memberships[1].embedding_profile, "profile-sparse");
    assert_eq!(first_memberships[1].embedding_profile_digest, [0x33; 32]);

    let mut digest_only_change = first.clone();
    for desired in &mut digest_only_change.desired_points[0].vectors {
        if desired.name == "dense" {
            desired.embedding_profile_digest = [0x22; 32];
        }
    }
    assert_ne!(first.digest().unwrap(), digest_only_change.digest().unwrap());

    let mut changed_profile = vector("dense", "same selected input");
    changed_profile.embedding_profile_digest = [0x22; 32];
    let (second, second_point_uuid) = plan(
        &identity,
        "profile-digest",
        "qdrant-profile-digest",
        2,
        schema_generation,
        schema_digest,
        vec![changed_profile],
        first.expected_memberships().unwrap(),
        Vec::new(),
    );
    assert_eq!(point_uuid, second_point_uuid);
    assert_ne!(first.digest().unwrap(), second.digest().unwrap());
    state.enqueue_plan(&second).await.unwrap();
    state.claim_job(second.job_id).await.unwrap();
    state.confirm_plan(&second, &confirmation(&second)).await.unwrap();

    assert!(matches!(state.confirm_plan(&first, &confirmation(&first)).await, Err(StateError::StaleConfirmation)));
    let second_memberships = state.memberships(&scope).await.unwrap();
    assert_eq!(second_memberships.len(), 2);
    assert_eq!(second_memberships[0].embedding_profile, "profile-dense");
    assert_eq!(second_memberships[0].embedding_profile_digest, [0x22; 32]);
    assert_eq!(second_memberships[0].applied_generation, 2);
    assert_eq!(second_memberships[1].embedding_profile, "profile-sparse");
    assert_eq!(second_memberships[1].embedding_profile_digest, [0x33; 32]);
    assert_eq!(second_memberships[1].applied_generation, 2);
    assert_eq!(state.job(second.job_id).await.unwrap().unwrap().plan_digest, second.digest().unwrap());
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().applied_generation, 2);
}

#[tokio::test]
async fn target_library_and_collection_scopes_keep_memberships_independent() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("scope-isolation.sqlite3")).await.unwrap();
    let library_a = library(31);
    let library_b = library(32);
    let target_a = target(library_a);
    let target_b = target(library_b);
    let scope_a1 = ScopeIdentity::new(target_a.clone(), "collection-a").unwrap();
    let scope_a2 = ScopeIdentity::new(target_a.clone(), "collection-b").unwrap();
    let scope_b1 = ScopeIdentity::new(target_b.clone(), "collection-a").unwrap();
    state.ensure_collection_target(&scope_a1, "qdrant-a", None).await.unwrap();
    state.ensure_collection_target(&scope_a2, "qdrant-b", None).await.unwrap();
    state.ensure_collection_target(&scope_b1, "qdrant-a", None).await.unwrap();
    let (schema_a_generation, schema_a_digest) =
        apply_schema(&state, "collection-a", &schema(&[("dense", 3)], &[])).await;
    let (schema_b_generation, schema_b_digest) =
        apply_schema(&state, "collection-b", &schema(&[("sparse", 3)], &[])).await;

    let (plan_a1, point_a1) = plan(
        &target_a,
        "collection-a",
        "qdrant-a",
        1,
        schema_a_generation,
        schema_a_digest,
        vec![vector("dense", "library a / collection a")],
        Vec::new(),
        Vec::new(),
    );
    let (plan_a2, point_a2) = plan(
        &target_a,
        "collection-b",
        "qdrant-b",
        1,
        schema_b_generation,
        schema_b_digest,
        vec![vector("sparse", "library a / collection b")],
        Vec::new(),
        Vec::new(),
    );
    let (plan_b1, point_b1) = plan(
        &target_b,
        "collection-a",
        "qdrant-a",
        1,
        schema_a_generation,
        schema_a_digest,
        vec![vector("dense", "library b / collection a")],
        Vec::new(),
        Vec::new(),
    );
    for plan in [&plan_a1, &plan_a2, &plan_b1] {
        state.enqueue_plan(plan).await.unwrap();
        state.claim_job(plan.job_id).await.unwrap();
        state.confirm_plan(plan, &confirmation(plan)).await.unwrap();
    }
    assert_eq!(point_a1, point_a2, "collection identity does not alter deterministic point IDs");
    assert_ne!(point_a1, point_b1, "library identity scopes deterministic point IDs");
    assert_eq!(state.memberships(&scope_a1).await.unwrap()[0].vector_name, "dense");
    assert_eq!(state.memberships(&scope_a2).await.unwrap()[0].vector_name, "sparse");
    assert_eq!(state.memberships(&scope_b1).await.unwrap()[0].vector_name, "dense");
    assert_eq!(state.collection_target(&scope_a1).await.unwrap().unwrap().applied_generation, 1);
    assert_eq!(state.collection_target(&scope_a2).await.unwrap().unwrap().applied_generation, 1);
    assert_eq!(state.collection_target(&scope_b1).await.unwrap().unwrap().applied_generation, 1);
}

#[tokio::test]
async fn applied_schema_fence_blocks_dispatch_and_late_confirmation() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("schema-fence.sqlite3")).await.unwrap();
    let identity = target(library(35));
    let scope = ScopeIdentity::new(identity.clone(), "schema-fence").unwrap();
    state.ensure_collection_target(&scope, "qdrant-fence", None).await.unwrap();
    let (first_schema_generation, first_schema_digest) =
        apply_schema(&state, "schema-fence", &schema(&[("dense", 3)], &[])).await;
    let (schema_bound_plan, _) = plan(
        &identity,
        "schema-fence",
        "qdrant-fence",
        1,
        first_schema_generation,
        first_schema_digest,
        vec![vector("dense", "schema bound input")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&schema_bound_plan).await.unwrap();
    state.claim_job(schema_bound_plan.job_id).await.unwrap();
    let (next_schema_generation, next_schema_digest) =
        match state.claim_collection_schema("schema-fence", &schema(&[("dense", 3), ("other", 3)], &[])).await.unwrap()
        {
            SchemaClaimResult::Claimed {
                generation,
                digest,
            } => (generation, digest),
            result => panic!("expected a new schema generation, got {result:?}"),
        };
    state.confirm_collection_schema("schema-fence", next_schema_generation, next_schema_digest).await.unwrap();
    assert!(matches!(
        state.confirm_plan(&schema_bound_plan, &confirmation(&schema_bound_plan)).await,
        Err(StateError::Conflict(_))
    ));
    assert!(state.memberships(&scope).await.unwrap().is_empty());
    assert_eq!(state.collection_target(&scope).await.unwrap().unwrap().applied_generation, 0);

    let fenced_identity = TargetIdentity::new(library(36), "PARENT01", "ATTACH01").unwrap();
    let fenced_scope = ScopeIdentity::new(fenced_identity.clone(), "dispatch-fence").unwrap();
    state.ensure_collection_target(&fenced_scope, "qdrant-dispatch-fence", None).await.unwrap();
    let (generation, digest) = apply_schema(&state, "dispatch-fence", &schema(&[("dense", 3)], &[])).await;
    let (queued, _) = plan(
        &fenced_identity,
        "dispatch-fence",
        "qdrant-dispatch-fence",
        1,
        generation,
        digest,
        vec![vector("dense", "before schema change")],
        Vec::new(),
        Vec::new(),
    );
    state.enqueue_plan(&queued).await.unwrap();
    let (generation, digest) =
        match state.claim_collection_schema("dispatch-fence", &schema(&[("dense", 3), ("new", 3)], &[])).await.unwrap()
        {
            SchemaClaimResult::Claimed {
                generation,
                digest,
            } => (generation, digest),
            result => panic!("expected a new schema generation, got {result:?}"),
        };
    state.confirm_collection_schema("dispatch-fence", generation, digest).await.unwrap();
    assert!(state.claim_job(queued.job_id).await.is_err());
    assert_eq!(state.job(queued.job_id).await.unwrap().unwrap().state, JobState::Pending);
}

#[tokio::test]
async fn schema_generation_claim_recovery_and_staleness_merge_are_collection_scoped() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("schema.sqlite3");
    let state = SqliteIndexState::open(&path).await.unwrap();
    let library_a = library(21);
    let library_b = library(22);
    let scope_a = ScopeIdentity::new(target(library_a), "shared").unwrap();
    let scope_b = ScopeIdentity::new(target(library_b), "shared").unwrap();
    let scope_c = ScopeIdentity::new(target(library_a), "independent").unwrap();
    state.ensure_collection_target(&scope_a, "qdrant-shared", None).await.unwrap();
    state.ensure_collection_target(&scope_b, "qdrant-shared", None).await.unwrap();
    state.ensure_collection_target(&scope_c, "qdrant-independent", None).await.unwrap();

    let first_schema = schema(&[("dense", 3)], &[("chunk.content", "keyword")]);
    let claim = state.claim_collection_schema("shared", &first_schema).await.unwrap();
    let (generation, digest) = match claim {
        SchemaClaimResult::Claimed {
            generation,
            digest,
        } => (generation, digest),
        other => panic!("expected initial schema claim, got {other:?}"),
    };
    assert_eq!(generation, 1);
    assert!(matches!(
        state.claim_collection_schema("shared", &first_schema).await.unwrap(),
        SchemaClaimResult::BusyRetryable {
            generation: 1,
            ..
        }
    ));
    let changed = schema(&[("dense", 3), ("sparse", 3)], &[("chunk.content", "text")]);
    assert!(matches!(
        state.claim_collection_schema("shared", &changed).await.unwrap(),
        SchemaClaimResult::BusyRetryable {
            generation: 1,
            ..
        }
    ));
    state.pool.close().await;
    drop(state);

    let recovered = SqliteIndexState::open(&path).await.unwrap();
    assert_eq!(recovered.collection_schema("shared").await.unwrap().unwrap().state, SchemaReconcileState::Retryable);
    assert!(matches!(
        recovered.claim_collection_schema("shared", &first_schema).await.unwrap(),
        SchemaClaimResult::Claimed {
            generation: 1,
            ..
        }
    ));
    recovered.confirm_collection_schema("shared", generation, digest).await.unwrap();
    let stale_a = recovered.collection_target(&scope_a).await.unwrap().unwrap();
    let stale_b = recovered.collection_target(&scope_b).await.unwrap().unwrap();
    assert_eq!(stale_a.stale_vectors, vec!["dense"]);
    assert_eq!(stale_b.stale_indexes, vec!["chunk.content"]);
    assert!(recovered.collection_target(&scope_c).await.unwrap().unwrap().stale_vectors.is_empty());

    let (new_generation, new_digest) = match recovered.claim_collection_schema("shared", &changed).await.unwrap() {
        SchemaClaimResult::Claimed {
            generation,
            digest,
        } => (generation, digest),
        other => panic!("expected changed schema generation, got {other:?}"),
    };
    assert_eq!(new_generation, 2);
    assert!(matches!(
        recovered.confirm_collection_schema("shared", 1, digest).await,
        Err(StateError::StaleSchemaConfirmation)
    ));
    recovered.confirm_collection_schema("shared", new_generation, new_digest).await.unwrap();
    let merged_a = recovered.collection_target(&scope_a).await.unwrap().unwrap();
    assert_eq!(merged_a.stale_vectors, vec!["dense", "sparse"]);
    assert_eq!(merged_a.stale_indexes, vec!["chunk.content"]);
    assert_eq!(recovered.collection_schema("shared").await.unwrap().unwrap().applied_generation, 2);

    let failed_schema = schema(&[("dense", 3), ("sparse", 3), ("third", 3)], &[]);
    let (failed_generation, failed_digest) =
        match recovered.claim_collection_schema("shared", &failed_schema).await.unwrap() {
            SchemaClaimResult::Claimed {
                generation,
                digest,
            } => (generation, digest),
            other => panic!("expected third schema claim, got {other:?}"),
        };
    let terminal = SchemaFailure::new("incompatible", "correct vector setup", FailureDisposition::Terminal).unwrap();
    recovered.fail_collection_schema("shared", failed_generation, failed_digest, &terminal).await.unwrap();
    assert!(matches!(
        recovered.claim_collection_schema("shared", &failed_schema).await.unwrap(),
        SchemaClaimResult::TerminalFailed {
            generation: 3,
            ..
        }
    ));
    let corrected = schema(&[("dense", 3), ("sparse", 3), ("replacement", 3)], &[]);
    assert!(matches!(
        recovered.claim_collection_schema("shared", &corrected).await.unwrap(),
        SchemaClaimResult::Claimed {
            generation: 4,
            ..
        }
    ));
}

#[tokio::test]
async fn ledger_constraints_reject_duplicate_and_orphan_memberships_and_corrupt_blobs() {
    let directory = tempdir().unwrap();
    let state = SqliteIndexState::open(directory.path().join("constraints.sqlite3")).await.unwrap();
    let target = target(library(29));
    let digest = [7; 32];
    state.record_target_observation(&observation(target.clone(), "paper.pdf", "22", 1, digest)).await.unwrap();
    let scope = ScopeIdentity::new(target.clone(), "constraints").unwrap();
    let scope_record = state.ensure_collection_target(&scope, "qdrant-constraints", None).await.unwrap();
    assert_eq!(scope_record.desired_generation, 0);
    assert_eq!(scope_record.applied_generation, 0);
    assert_eq!(scope_record.status, CollectionTargetStatus::Current);

    let mut connection = state.pool.acquire().await.unwrap();
    let target_id: i64 = sqlx::query_scalar("SELECT target_id FROM targets WHERE parent_key = 'PARENT01'")
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    assert!(sqlx::query(
        "INSERT INTO targets (library_type, library_id, parent_key, attachment_key) VALUES ('users', 29, 'PARENT01', 'ATTACH01')"
    )
    .execute(&mut *connection)
    .await
    .is_err());
    let scope_id: i64 = sqlx::query_scalar("SELECT collection_target_id FROM collection_targets WHERE target_id = ?")
        .bind(target_id)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let point = Uuid::new_v4();
    let insert = "INSERT INTO point_memberships (collection_target_id, point_uuid, vector_name, embedding_profile, embedding_profile_digest, payload_path, input_digest, applied_generation, lifecycle) VALUES (?, ?, 'dense', 'profile', ?, 'chunk.content', ?, 1, 'active')";
    sqlx::query(insert)
        .bind(scope_id)
        .bind(point.as_bytes().as_slice())
        .bind([7; 32].as_slice())
        .bind([8; 32].as_slice())
        .execute(&mut *connection)
        .await
        .unwrap();
    assert!(
        sqlx::query(insert)
            .bind(scope_id)
            .bind(point.as_bytes().as_slice())
            .bind([7; 32].as_slice())
            .bind([8; 32].as_slice())
            .execute(&mut *connection)
            .await
            .is_err()
    );
    assert!(
        sqlx::query(insert)
            .bind(999_i64)
            .bind(Uuid::new_v4().as_bytes().as_slice())
            .bind([7; 32].as_slice())
            .bind([8; 32].as_slice())
            .execute(&mut *connection)
            .await
            .is_err()
    );
    sqlx::query("PRAGMA ignore_check_constraints = ON").execute(&mut *connection).await.unwrap();
    sqlx::query("UPDATE targets SET current_payload_digest = x'01' WHERE target_id = ?")
        .bind(target_id)
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);
    assert!(matches!(state.target(&target).await, Err(StateError::CorruptValue("SHA-256 digest"))));
}
