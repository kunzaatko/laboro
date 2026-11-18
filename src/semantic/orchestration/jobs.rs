//! Immutable vector-job construction and controlled dispatch.
//!
//! This is an internal ledger orchestration seam. It builds plans only from a
//! validated retained extraction bundle and delegates external execution to a
//! caller-provided callback; it owns no embedding or Qdrant client.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Phase-5 vector-job seam stays internal while production add/sync execution is guarded"
    )
)]

use super::*;
use std::future::Future;

use crate::semantic::planning::{ConfirmedVectorSync, PointDeletion, PriorMembership, VectorSyncPlan};
use crate::semantic::state::{
    ClaimResult, EnqueueResult, FailureDisposition, ImmutableJobDraft, JobFailure, JobOperation, JobState,
    MembershipLifecycle, PointMembershipRecord,
};
use uuid::Uuid;

impl<S: IndexingSource> IndexService<S> {
    /// Build a persistable plan from cached provider artifacts and the existing
    /// collection-scoped ledger. This read path never opens the Zotero source,
    /// resolves attachment bytes, or creates/migrates the ledger.
    pub(crate) async fn vector_job(
        &self,
        plan: &IndexPlan,
        parent_key: &str,
        attachment_key: &str,
        vectors: &BTreeMap<String, VectorInput>,
    ) -> Result<ImmutableJobDraft, IndexError> {
        if plan.workflow == Workflow::Extract {
            return Err(IndexError::Configuration("vector jobs require an add or sync plan".into()));
        }
        let selection = plan
            .collection
            .as_ref()
            .ok_or_else(|| IndexError::Configuration("logical collection is required".into()))?;
        let row = plan
            .rows
            .iter()
            .find(|row| row.parent_key == parent_key && row.attachment_key == attachment_key)
            .ok_or_else(|| IndexError::Configuration("target is not part of the indexing plan".into()))?;
        if row.logical_collection.as_deref() != Some(selection.logical_key.as_str()) {
            return Err(IndexError::Configuration("target plan has a different logical collection".into()));
        }
        if row.action == Action::Skipped {
            return Err(IndexError::Configuration("target has no active vector inputs; no job is required".into()));
        }

        let deletion = row.action == Action::Remove;
        if deletion {
            if plan.workflow != Workflow::Sync
                || !plan.confirmed_removals.contains(&(parent_key.to_owned(), attachment_key.to_owned()))
            {
                return Err(IndexError::Configuration(
                    "target deletion requires positive confirmed-removal source evidence".into(),
                ));
            }
        } else if matches!(row.action, Action::Extract | Action::Reuse | Action::Blocked) {
            return Err(IndexError::Configuration(
                "target requires a validated extraction before vector-plan construction".into(),
            ));
        }

        let state = SqliteIndexState::open_readonly(&self.storage.state_path)
            .await?
            .ok_or_else(|| IndexError::Configuration("an existing indexing ledger is required".into()))?;
        let target = TargetIdentity::new(row.library, parent_key, attachment_key).map_err(StateError::from)?;
        let scope = ScopeIdentity::new(target, selection.logical_key.clone()).map_err(StateError::from)?;
        let tracked = state
            .collection_target(&scope)
            .await?
            .ok_or_else(|| IndexError::Configuration("target has no existing collection scope".into()))?;
        if tracked.qdrant_collection != selection.qdrant_name {
            return Err(IndexError::Configuration("logical collection maps to a different Qdrant collection".into()));
        }
        let schema = state
            .collection_schema(&selection.logical_key)
            .await?
            .ok_or_else(|| IndexError::Configuration("collection has no applied schema".into()))?;
        let schema_digest = schema
            .applied_digest
            .ok_or_else(|| IndexError::Configuration("collection has no applied schema digest".into()))?;
        if schema.applied_generation == 0 {
            return Err(IndexError::Configuration("collection has no applied schema generation".into()));
        }
        let target_generation =
            tracked.desired_generation.checked_add(1).ok_or(StateError::IntegerOverflow("next target generation"))?;
        let memberships = state.memberships(&scope).await?;

        let (desired_points, deletions) = if deletion {
            let prior_memberships = prior_memberships(&memberships);
            let deletions = memberships
                .iter()
                .map(|membership| membership.point_uuid)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|point_uuid| PointDeletion {
                    point_uuid,
                    vector_name: None,
                })
                .collect();
            let vector_plan = VectorSyncPlan::build(
                Uuid::new_v4(),
                row.library,
                parent_key.to_owned(),
                attachment_key.to_owned(),
                selection.clone(),
                target_generation,
                schema.applied_generation,
                schema_digest,
                Vec::new(),
                prior_memberships,
                deletions,
            )?;
            return Ok(ImmutableJobDraft::deletion(vector_plan));
        } else {
            let prepared = plan
                .prepared
                .iter()
                .find(|target| target.metadata.parent_key == parent_key && target.metadata.key == attachment_key)
                .ok_or_else(|| {
                    IndexError::Configuration("validated cached extraction required; run index extract first".into())
                })?;
            let bundle = match self.cached(&prepared.key).await {
                Ok(Some(bundle)) => bundle,
                Ok(None)
                | Err(IndexError::Storage(
                    StorageError::InvalidEntry(_) | StorageError::Zip(_) | StorageError::UnsafeArtifactName(_),
                )) => {
                    return Err(IndexError::Configuration(
                        "validated cached extraction required; run index extract first".into(),
                    ));
                }
                Err(error) => return Err(error),
            };
            let materialized = materialize::points(
                bundle.as_ref(),
                prepared.parent.as_ref(),
                &prepared.metadata,
                &prepared.document_id,
                &self.processing,
                vectors,
                &memberships,
            )?;
            let mut desired_pairs = BTreeSet::new();
            let mut desired_by_point: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
            for point in &materialized.points {
                let point_uuid = point.inputs.point_uuid().map_err(PlanContractError::from)?;
                for vector in &point.vectors {
                    desired_pairs.insert((point_uuid, vector.name.clone()));
                    desired_by_point.entry(point_uuid).or_default().insert(vector.name.clone());
                }
            }

            let retired_points: BTreeSet<_> = memberships
                .iter()
                .filter(|membership| membership.lifecycle == MembershipLifecycle::Retired)
                .map(|membership| membership.point_uuid)
                .collect();
            let mut obsolete_active: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
            for membership in
                memberships.iter().filter(|membership| membership.lifecycle == MembershipLifecycle::Active)
            {
                if !desired_pairs.contains(&(membership.point_uuid, membership.vector_name.clone())) {
                    obsolete_active.entry(membership.point_uuid).or_default().insert(membership.vector_name.clone());
                }
            }
            let mut deletions = Vec::new();
            for (point_uuid, vectors) in obsolete_active {
                let has_desired_active = desired_by_point.get(&point_uuid).is_some_and(|names| !names.is_empty());
                if !has_desired_active && !retired_points.contains(&point_uuid) {
                    deletions.push(PointDeletion {
                        point_uuid,
                        vector_name: None,
                    });
                } else {
                    deletions.extend(vectors.into_iter().map(|vector_name| PointDeletion {
                        point_uuid,
                        vector_name: Some(vector_name),
                    }));
                }
            }
            (materialized.points, deletions)
        };

        let vector_plan = VectorSyncPlan::build(
            Uuid::new_v4(),
            row.library,
            parent_key.to_owned(),
            attachment_key.to_owned(),
            selection.clone(),
            target_generation,
            schema.applied_generation,
            schema_digest,
            desired_points,
            prior_memberships(&memberships),
            deletions,
        )?;
        Ok(ImmutableJobDraft::upsert(vector_plan))
    }
}

fn prior_memberships(memberships: &[PointMembershipRecord]) -> Vec<PriorMembership> {
    memberships
        .iter()
        .map(|membership| PriorMembership {
            point_uuid: membership.point_uuid,
            vector_name: membership.vector_name.clone(),
        })
        .collect()
}

/// Persist, claim, externally dispatch, and confirm one immutable vector job.
/// The caller supplies its writable state borrow so this function cannot open a
/// second state handle and trigger recovery while it owns a claim. No SQLite
/// transaction is held while the callback is awaited.
pub(crate) async fn dispatch_vector_job<F, Fut>(
    state: &SqliteIndexState,
    draft: ImmutableJobDraft,
    callback: F,
) -> Result<ConfirmedVectorSync, IndexError>
where
    F: FnOnce(VectorSyncPlan) -> Fut,
    Fut: Future<Output = Result<ConfirmedVectorSync, IndexError>>,
{
    let plan_digest = draft.plan.digest()?;
    if let Some(existing) = state.job(draft.plan.job_id).await? {
        if existing.scope.target.library != draft.plan.library
            || existing.scope.target.parent_key != draft.plan.parent_key
            || existing.scope.target.attachment_key != draft.plan.attachment_key
            || existing.scope.logical_collection != draft.plan.logical_collection
            || existing.target_generation != draft.plan.target_generation
            || existing.operation != draft.operation
            || existing.plan_digest != plan_digest
        {
            return Err(StateError::Conflict("job ID was reused for a different immutable plan").into());
        }
        match existing.state {
            JobState::Applied => {
                return Err(IndexError::VectorDispatch {
                    retryable: false,
                    category: "already_applied",
                    message: "immutable vector job was already applied; callback was not re-executed".into(),
                });
            }
            JobState::Dispatching => {
                return Err(IndexError::VectorDispatch {
                    retryable: true,
                    category: "job_busy",
                    message: "immutable vector job is already being dispatched".into(),
                });
            }
            JobState::Failed => {
                return Err(IndexError::VectorDispatch {
                    retryable: false,
                    category: "job_terminal",
                    message: "immutable vector job has already failed terminally".into(),
                });
            }
            JobState::Pending | JobState::Retryable => {}
        }
    }

    let enqueued = match draft.operation {
        JobOperation::Upsert => state.enqueue_plan(&draft.plan).await?,
        JobOperation::Deletion => state.enqueue_deletion_plan(&draft.plan).await?,
    };
    let job = match enqueued {
        EnqueueResult::Created(job) | EnqueueResult::Reused(job) => job,
    };
    let claim_result = match state.claim_job(job.job_id).await {
        Ok(result) => result,
        Err(error) => {
            if matches!(&error, StateError::Conflict("collection schema generation/digest fence is stale")) {
                record_failure(
                    state,
                    &draft.plan,
                    "schema_fence_stale",
                    &error.to_string(),
                    FailureDisposition::Terminal,
                )
                .await?;
            }
            return Err(error.into());
        }
    };
    let claimed = match claim_result {
        ClaimResult::Claimed(job) => job,
        ClaimResult::BusyRetryable(_) => {
            return Err(IndexError::VectorDispatch {
                retryable: true,
                category: "job_busy",
                message: "another dispatcher owns the immutable vector job".into(),
            });
        }
        ClaimResult::TerminalFailed(_) => {
            return Err(IndexError::VectorDispatch {
                retryable: false,
                category: "job_terminal",
                message: "immutable vector job has already failed terminally".into(),
            });
        }
        ClaimResult::NotFound => return Err(StateError::NotFound("claimed vector job").into()),
    };
    let owned_plan = match claimed.snapshot_json.as_deref() {
        Some(snapshot) => match VectorSyncPlan::from_snapshot(snapshot) {
            Ok(plan) => plan,
            Err(error) => {
                record_failure(
                    state,
                    &draft.plan,
                    "invalid_job_snapshot",
                    &error.to_string(),
                    FailureDisposition::Terminal,
                )
                .await?;
                return Err(IndexError::Plan(error));
            }
        },
        None => {
            let error = StateError::CorruptValue("claimed vector job snapshot");
            record_failure(
                state,
                &draft.plan,
                "invalid_job_snapshot",
                &error.to_string(),
                FailureDisposition::Terminal,
            )
            .await?;
            return Err(error.into());
        }
    };
    if owned_plan != draft.plan || claimed.plan_digest != plan_digest {
        let error = StateError::CorruptValue("claimed immutable vector plan identity");
        record_failure(state, &draft.plan, "invalid_job_snapshot", &error.to_string(), FailureDisposition::Terminal)
            .await?;
        return Err(error.into());
    }

    let confirmation = match callback(owned_plan.clone()).await {
        Ok(confirmation) => confirmation,
        Err(error) => {
            let (retryable, category, message) = match &error {
                IndexError::VectorDispatch {
                    retryable,
                    category,
                    message,
                } => (*retryable, *category, message.clone()),
                _ => (false, "callback_error", error.to_string()),
            };
            record_failure(
                state,
                &owned_plan,
                category,
                &message,
                if retryable {
                    FailureDisposition::Retryable
                } else {
                    FailureDisposition::Terminal
                },
            )
            .await?;
            return Err(error);
        }
    };

    if let Err(error) = confirmation.validate_against(&owned_plan) {
        record_failure(state, &owned_plan, "invalid_confirmation", &error.to_string(), FailureDisposition::Terminal)
            .await?;
        return Err(IndexError::Plan(error));
    }
    match state.confirm_plan(&owned_plan, &confirmation).await {
        Ok(()) => Ok(confirmation),
        Err(error) => {
            let retryable = matches!(&error, StateError::Sqlx(_) | StateError::Io(_));
            let category = if retryable {
                "confirmation_storage"
            } else {
                "confirmation_rejected"
            };
            record_failure(
                state,
                &owned_plan,
                category,
                &error.to_string(),
                if retryable {
                    FailureDisposition::Retryable
                } else {
                    FailureDisposition::Terminal
                },
            )
            .await?;
            Err(error.into())
        }
    }
}

async fn record_failure(
    state: &SqliteIndexState,
    plan: &VectorSyncPlan,
    category: &str,
    message: &str,
    disposition: FailureDisposition,
) -> Result<(), IndexError> {
    let category = if category.trim().is_empty() {
        "dispatch_error"
    } else {
        category
    };
    // TODO: There may be a better way to do this by using some kind of dependency for formatting
    // the logs to the terminal instead of strictly setting the output here. Perhaps we can reuse it
    // globally here. <04-11-2026>
    let category = bounded_diagnostic(category, 64);
    let message = bounded_diagnostic(message, 512);
    let failure = JobFailure::new(category, message, disposition).map_err(StateError::from)?;
    state.fail_job(plan.job_id, plan.target_generation, plan.digest()?, &failure).await?;
    Ok(())
}

fn bounded_diagnostic(value: &str, max_bytes: usize) -> String {
    let mut end = 0;
    for (index, character) in value.char_indices() {
        let next = index + character.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    value[..end].to_owned()
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    use crate::semantic::orchestration::tests::{Source, backend, fixture};
    use crate::semantic::planning::CollectionSelection;
    use crate::semantic::state::{
        CollectionSchemaSnapshot, CollectionTargetStatus, JobState, SchemaClaimResult, ScopeIdentity, TargetIdentity,
    };
    use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

    fn selection() -> CollectionSelection {
        CollectionSelection {
            logical_key: "test-logical".into(),
            qdrant_name: "test-qdrant".into(),
        }
    }

    fn inputs(text_profile: &str, text_digest: [u8; 32], legacy: bool) -> BTreeMap<String, VectorInput> {
        let mut vectors = BTreeMap::from([(
            "text".into(),
            VectorInput {
                path: "chunk.content".into(),
                profile: text_profile.into(),
                profile_digest: text_digest,
                required: true,
            },
        )]);
        if legacy {
            vectors.insert(
                "legacy".into(),
                VectorInput {
                    path: "chunk.content".into(),
                    profile: "legacy-profile".into(),
                    profile_digest: [4; 32],
                    required: true,
                },
            );
        }
        vectors
    }

    async fn extracted_fixture(root: &Path) -> (IndexService<Source>, ResolvedStorage) {
        let (source, storage) = fixture(root);
        let service = IndexService::new(source, storage.clone(), backend(root)).expect("service");
        let selectors = SelectorUnion::new(&[], &["PRNT2345".into()], false);
        let plan = service.plan(Workflow::Extract, &selectors, None, &BTreeMap::new()).await.expect("extract plan");
        let outcomes = service.execute_extract(plan, &CancellationToken::new()).await.expect("extract execution");
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].kind, TargetOutcomeKind::Applied);
        (service, storage)
    }

    async fn seeded_state(storage: &ResolvedStorage) -> (SqliteIndexState, ScopeIdentity) {
        let state = SqliteIndexState::open(&storage.state_path).await.expect("writable test ledger");
        let library = LibraryIdentity::new(LibraryType::Users, 42);
        let target = TargetIdentity::new(library, "PRNT2345", "ATCH2345").expect("target identity");
        let scope = ScopeIdentity::new(target, "test-logical").expect("scope identity");
        state
            .ensure_collection_target(
                &scope,
                "test-qdrant",
                Some(u64::from(crate::semantic::extraction::mineru::MINERU_CHUNK_PAYLOAD_VERSION.get())),
            )
            .await
            .expect("collection target");
        let schema = CollectionSchemaSnapshot {
            vectors: BTreeMap::from([
                ("legacy".into(), serde_json::json!({"kind":"dense","dimension":8})),
                ("text".into(), serde_json::json!({"kind":"dense","dimension":8})),
            ]),
            payload_indexes: BTreeMap::from([(
                "zotero.parent_item.key".into(),
                serde_json::json!({"field_type":"keyword"}),
            )]),
        };
        match state.claim_collection_schema("test-logical", &schema).await.expect("schema claim") {
            SchemaClaimResult::Claimed {
                generation,
                digest,
            } => {
                state.confirm_collection_schema("test-logical", generation, digest).await.expect("schema confirmation");
            }
            other => panic!("expected a fresh schema claim, got {other:?}"),
        }
        (state, scope)
    }

    async fn add_plan(service: &IndexService<Source>, vectors: &BTreeMap<String, VectorInput>) -> IndexPlan {
        let selectors = SelectorUnion::new(&[], &["PRNT2345".into()], false);
        service.plan(Workflow::Add, &selectors, Some(selection()), vectors).await.expect("add plan")
    }

    async fn sync_plan(service: &IndexService<Source>, vectors: &BTreeMap<String, VectorInput>) -> IndexPlan {
        service.plan(Workflow::Sync, &SelectorUnion::default(), Some(selection()), vectors).await.expect("sync plan")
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
            plan_digest: plan.digest().expect("plan digest"),
            resulting_memberships: plan.expected_memberships().expect("complete memberships"),
        }
    }

    async fn controlled_confirmation(plan: VectorSyncPlan) -> Result<ConfirmedVectorSync, IndexError> {
        Ok(confirmation(&plan))
    }

    #[tokio::test]
    async fn cached_job_dispatch_commits_exact_confirmation_and_prunes_snapshot() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        // The applied schema declares text and legacy; this fixture represents
        // an unchanged configuration by supplying both bindings.
        let vectors = inputs("text-profile", [3; 32], true);
        let plan = add_plan(&service, &vectors).await;
        let before_invocations = std::fs::read_to_string(root.path().join("invocations")).expect("extract log");
        let draft = service.vector_job(&plan, "PRNT2345", "ATCH2345", &vectors).await.expect("cached vector job");
        assert_eq!(draft.operation, JobOperation::Upsert);
        assert_eq!(draft.plan.desired_points.len(), 1);
        assert_eq!(
            std::fs::read_to_string(root.path().join("invocations")).expect("extract log after planning"),
            before_invocations,
            "vector-job construction must not invoke MinerU again",
        );

        let job_id = draft.plan.job_id;
        let expected = draft.plan.expected_memberships().expect("expected result");
        let replay_of_applied = draft.clone();
        let applied = dispatch_vector_job(&state, draft, controlled_confirmation).await.expect("controlled dispatch");
        assert_eq!(applied.resulting_memberships, expected);
        let job = state.job(job_id).await.expect("job lookup").expect("job row");
        assert_eq!(job.state, JobState::Applied);
        assert!(job.snapshot_json.is_none(), "applied snapshot is pruned");
        assert_eq!(state.memberships(&scope).await.expect("memberships").len(), 2);
        let scope_record = state.collection_target(&scope).await.expect("scope lookup").expect("scope row");
        assert_eq!(scope_record.applied_generation, 1);
        assert!(scope_record.active_job_id.is_none());
        assert!(scope_record.stale_indexes.is_empty(), "matching payload replacement satisfies index staleness");
        let unchanged = sync_plan(&service, &vectors).await;
        assert_eq!(
            unchanged.status(),
            crate::semantic::planning::AggregateStatus::NoWork,
            "rows: {:?}",
            unchanged.rows
        );
        assert!(!unchanged.requires_vector_execution(), "a current tracked target is not deferred vector work");
        let already_applied = dispatch_vector_job(&state, replay_of_applied, |_| async {
            Err(IndexError::Configuration("applied callback must not run".into()))
        })
        .await;
        assert!(matches!(
            already_applied,
            Err(IndexError::VectorDispatch {
                retryable: false,
                category: "already_applied",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn retryable_callback_failure_keeps_snapshot_and_replays_same_job() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        let vectors = inputs("text-profile", [3; 32], false);
        let plan = add_plan(&service, &vectors).await;
        let draft = service.vector_job(&plan, "PRNT2345", "ATCH2345", &vectors).await.expect("vector job");
        let job_id = draft.plan.job_id;
        let snapshot = draft.plan.snapshot().expect("snapshot");
        let retry = dispatch_vector_job(&state, draft.clone(), |_plan| async {
            Err(IndexError::VectorDispatch {
                retryable: true,
                category: "transport",
                message: "temporary timeout".into(),
            })
        })
        .await;
        assert!(matches!(
            retry,
            Err(IndexError::VectorDispatch {
                retryable: true,
                ..
            })
        ));
        let retryable = state.job(job_id).await.expect("job lookup").expect("job row");
        assert_eq!(retryable.state, JobState::Retryable);
        assert_eq!(retryable.snapshot_json.as_deref(), Some(snapshot.as_str()));
        let active = state.collection_target(&scope).await.expect("scope lookup").expect("scope row");
        assert_eq!(active.active_job_id, Some(job_id));
        assert_eq!(active.applied_generation, 0);

        dispatch_vector_job(&state, draft, controlled_confirmation).await.expect("replayed dispatch");
        let applied = state.job(job_id).await.expect("job lookup").expect("job row");
        assert_eq!(applied.state, JobState::Applied);
        assert!(applied.snapshot_json.is_none());
    }

    #[tokio::test]
    async fn invalid_confirmation_fails_without_advancing_or_leaving_active_job() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        let vectors = inputs("text-profile", [3; 32], false);
        for mutation in ["partial", "stale_schema", "wrong_generation"] {
            let plan = add_plan(&service, &vectors).await;
            let draft = service.vector_job(&plan, "PRNT2345", "ATCH2345", &vectors).await.expect("vector job");
            let job_id = draft.plan.job_id;
            let invalid = dispatch_vector_job(&state, draft, move |plan| async move {
                let mut confirmation = confirmation(&plan);
                match mutation {
                    "partial" => confirmation.resulting_memberships.clear(),
                    "stale_schema" => confirmation.schema_digest[0] ^= 1,
                    "wrong_generation" => confirmation.target_generation += 1,
                    _ => unreachable!("fixed invalid-confirmation case"),
                }
                Ok(confirmation)
            })
            .await;
            assert!(matches!(invalid, Err(IndexError::Plan(_))));
            let failed = state.job(job_id).await.expect("job lookup").expect("job row");
            assert_eq!(failed.state, JobState::Failed);
            assert!(failed.snapshot_json.is_none());
            assert_eq!(failed.last_error_category.as_deref(), Some("invalid_confirmation"));
            let scope_record = state.collection_target(&scope).await.expect("scope lookup").expect("scope row");
            assert_eq!(scope_record.applied_generation, 0);
            assert!(scope_record.active_job_id.is_none());
            assert!(state.memberships(&scope).await.expect("memberships").is_empty());
        }
    }

    #[tokio::test]
    async fn vector_profile_drift_preserves_retired_pairs_and_payload_only_points_are_filtered() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;

        let no_inputs = BTreeMap::new();
        let no_input_plan = add_plan(&service, &no_inputs).await;
        assert_eq!(no_input_plan.status(), crate::semantic::planning::AggregateStatus::NoWork);
        assert!(!no_input_plan.requires_vector_execution());
        assert!(
            service.vector_job(&no_input_plan, "PRNT2345", "ATCH2345", &no_inputs).await.is_err(),
            "no-input targets must not create even a payload-only job"
        );

        let initial_vectors = inputs("text-profile", [3; 32], true);
        let initial_plan = add_plan(&service, &initial_vectors).await;
        let initial_draft = service
            .vector_job(&initial_plan, "PRNT2345", "ATCH2345", &initial_vectors)
            .await
            .expect("initial vector job");
        dispatch_vector_job(&state, initial_draft, controlled_confirmation).await.expect("initial controlled dispatch");

        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&storage.state_path)
            .create_if_missing(false)
            .foreign_keys(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("test-only ledger connection");
        sqlx::query(
            r#"UPDATE point_memberships SET lifecycle = 'retired'
               WHERE vector_name = 'legacy' AND collection_target_id = (
                   SELECT ct.collection_target_id FROM collection_targets ct
                   JOIN targets t ON t.target_id = ct.target_id
                   WHERE t.library_type = 'users' AND t.library_id = 42
                     AND t.parent_key = 'PRNT2345' AND t.attachment_key = 'ATCH2345'
                     AND ct.logical_collection = 'test-logical'
               )"#,
        )
        .execute(&pool)
        .await
        .expect("retire test membership");
        pool.close().await;

        let changed_vectors = inputs("text-profile-v2", [9; 32], false);
        let changed_plan = sync_plan(&service, &changed_vectors).await;
        let changed_draft = service
            .vector_job(&changed_plan, "PRNT2345", "ATCH2345", &changed_vectors)
            .await
            .expect("profile-drift vector job");
        assert!(changed_draft.plan.deletions.is_empty(), "retired vectors are not ordinary deletion candidates");
        assert!(changed_draft.plan.prior_memberships.iter().any(|membership| membership.vector_name == "legacy"));
        assert_eq!(changed_draft.plan.desired_points[0].vectors[0].embedding_profile, "text-profile-v2");
        assert_eq!(changed_draft.plan.desired_points[0].vectors[0].embedding_profile_digest, [9; 32]);
        dispatch_vector_job(&state, changed_draft, controlled_confirmation).await.expect("profile-drift dispatch");

        let only_retired_input = BTreeMap::new();
        let retired_plan = sync_plan(&service, &only_retired_input).await;
        let retired_draft = service
            .vector_job(&retired_plan, "PRNT2345", "ATCH2345", &only_retired_input)
            .await
            .expect("retired-only payload plan");
        assert_eq!(retired_draft.plan.desired_points.len(), 1);
        assert!(retired_draft.plan.desired_points[0].vectors.is_empty());
        assert!(retired_draft.plan.prior_memberships.iter().any(|membership| membership.vector_name == "legacy"));
        assert!(
            retired_draft.plan.deletions.iter().any(|deletion| { deletion.vector_name.as_deref() == Some("text") })
        );
        assert!(retired_draft.plan.deletions.iter().all(|deletion| deletion.vector_name.is_some()));
        dispatch_vector_job(&state, retired_draft, controlled_confirmation).await.expect("retired-only dispatch");

        let members = state.memberships(&scope).await.expect("retained membership rows");
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].vector_name, "legacy");
        assert_eq!(members[0].lifecycle, MembershipLifecycle::Retired);
    }

    #[tokio::test]
    async fn confirmed_remove_builds_explicit_whole_point_deletion() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        let vectors = inputs("text-profile", [3; 32], false);
        let add = add_plan(&service, &vectors).await;
        let draft = service.vector_job(&add, "PRNT2345", "ATCH2345", &vectors).await.expect("vector job");
        dispatch_vector_job(&state, draft, controlled_confirmation).await.expect("initial dispatch");

        let mut sync = sync_plan(&service, &vectors).await;
        sync.rows.clear();
        service
            .source_failure(
                &mut sync,
                "PRNT2345".into(),
                "ATCH2345".into(),
                &crate::zotero::indexing_service::IndexingSourceError::SourceUnavailable {
                    outcome: crate::zotero::indexing_source::SourceOutcome::ConfirmedTrashed,
                },
                Some(&state),
            )
            .await;
        assert_eq!(sync.rows[0].point_deletions, Some(1));
        assert_eq!(sync.rows[0].vectors.iter().filter_map(|work| work.count).sum::<usize>(), 1);
        let deletion = service.vector_job(&sync, "PRNT2345", "ATCH2345", &vectors).await.expect("deletion draft");
        assert_eq!(deletion.operation, JobOperation::Deletion);
        assert!(deletion.plan.desired_points.is_empty());
        assert_eq!(deletion.plan.deletions.len(), 1);
        assert!(deletion.plan.deletions[0].vector_name.is_none());
        dispatch_vector_job(&state, deletion, controlled_confirmation).await.expect("controlled deletion dispatch");
        assert!(state.memberships(&scope).await.expect("memberships after deletion").is_empty());
        assert_eq!(
            state.collection_target(&scope).await.expect("scope").expect("scope row").status,
            CollectionTargetStatus::Removed,
        );
    }

    #[tokio::test]
    async fn cache_loss_with_unavailable_source_preserves_applied_generation_and_memberships() {
        let root = tempfile::tempdir().expect("directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        let vectors = inputs("text-profile", [3; 32], true);
        let plan = add_plan(&service, &vectors).await;
        let draft = service.vector_job(&plan, "PRNT2345", "ATCH2345", &vectors).await.expect("initial job");
        dispatch_vector_job(&state, draft, controlled_confirmation).await.expect("applied job");
        let before_target = state.target(&scope.target).await.expect("target").expect("target row");
        let before_members = state.memberships(&scope).await.expect("memberships");
        let before_scope = state.collection_target(&scope).await.expect("scope").expect("scope row");
        let cache_key = before_target.artifact_bundle_identity.clone().expect("retained cache key");
        state.close().await;
        std::fs::remove_file(storage.cache_dir.join(format!("{cache_key}.zip"))).expect("test-owned cache loss");
        service.source.set_bytes_available(false);
        let retry = service
            .plan(Workflow::Extract, &SelectorUnion::new(&[], &["PRNT2345".into()], false), None, &BTreeMap::new())
            .await
            .expect("recovery plan");
        let outcomes = service
            .execute_extract(retry, &tokio_util::sync::CancellationToken::new())
            .await
            .expect("per-target unavailable outcome");
        assert!(outcomes.iter().all(|outcome| outcome.kind != crate::semantic::planning::TargetOutcomeKind::Applied));
        let after =
            SqliteIndexState::open_readonly(&storage.state_path).await.expect("readonly").expect("existing state");
        let target = after.target(&scope.target).await.expect("target").expect("target row");
        let collection = after.collection_target(&scope).await.expect("scope").expect("scope row");
        assert_eq!(target.indexed_at_ms, before_target.indexed_at_ms);
        assert_eq!(target.provider_document_identity, before_target.provider_document_identity);
        assert_eq!(target.artifact_bundle_identity, before_target.artifact_bundle_identity);
        assert_eq!(target.indexed_freshness_json, before_target.indexed_freshness_json);
        assert_eq!(target.indexed_payload_digest, before_target.indexed_payload_digest);
        assert_eq!(collection.applied_generation, before_scope.applied_generation);
        assert_eq!(after.memberships(&scope).await.expect("preserved memberships"), before_members);
        assert!(!storage.cache_dir.join(format!("{cache_key}.zip")).exists());
    }

    #[tokio::test]
    async fn ordinary_sync_deletes_a_point_only_without_desired_or_retired_vectors() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (service, storage) = extracted_fixture(root.path()).await;
        let (state, scope) = seeded_state(&storage).await;
        let vectors = inputs("text-profile", [3; 32], false);
        let add = add_plan(&service, &vectors).await;
        let draft = service.vector_job(&add, "PRNT2345", "ATCH2345", &vectors).await.expect("vector job");
        dispatch_vector_job(&state, draft, controlled_confirmation).await.expect("initial dispatch");

        let no_inputs = BTreeMap::new();
        let sync = sync_plan(&service, &no_inputs).await;
        let removal = service.vector_job(&sync, "PRNT2345", "ATCH2345", &no_inputs).await.expect("ordinary removal");
        assert!(removal.plan.desired_points.is_empty());
        assert_eq!(removal.plan.deletions.len(), 1);
        assert!(removal.plan.deletions[0].vector_name.is_none());
        dispatch_vector_job(&state, removal, controlled_confirmation).await.expect("ordinary removal dispatch");
        assert!(state.memberships(&scope).await.expect("memberships").is_empty());
    }
}
