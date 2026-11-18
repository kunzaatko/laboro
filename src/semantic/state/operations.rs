use std::collections::{BTreeMap, BTreeSet};

use super::types::validate_failure_diagnostic;
use super::*;
use crate::zotero::indexing_source::LibraryIdentity;

impl SqliteIndexState {
    /// Enumerate tracked scopes for ledger-first sync planning without creating
    /// targets or changing successful membership state.
    pub(crate) async fn tracked_scopes(
        &self,
        library: LibraryIdentity,
        logical_collection: Option<&str>,
    ) -> Result<Vec<ScopeIdentity>, StateError> {
        let kind = library_type_text(library.library_type);
        let id = to_sql_integer(library.library_id, "library id")?;
        let rows = sqlx::query!(
            r#"SELECT t.parent_key AS "parent_key!", t.attachment_key AS "attachment_key!",
                      c.logical_collection AS "logical_collection!"
               FROM collection_targets c JOIN targets t ON t.target_id = c.target_id
               WHERE t.library_type = ? AND t.library_id = ?
                 AND (? IS NULL OR c.logical_collection = ?) AND c.status <> 'removed'
               ORDER BY t.parent_key, t.attachment_key, c.logical_collection"#,
            kind,
            id,
            logical_collection,
            logical_collection,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let target = TargetIdentity::new(library, row.parent_key, row.attachment_key)?;
                ScopeIdentity::new(target, row.logical_collection).map_err(StateError::from)
            })
            .collect()
    }

    /// Ensure a collection-target synchronization scope exists without
    /// changing successful generations or point memberships.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn ensure_collection_target(
        &self,
        identity: &ScopeIdentity,
        qdrant_collection: &str,
        provider_payload_version: Option<u64>,
    ) -> Result<CollectionTargetRecord, StateError> {
        self.writable().await?;
        validate_nonempty_text("Qdrant collection", qdrant_collection)?;
        let payload_version =
            provider_payload_version.map(|value| to_sql_integer(value, "provider payload version")).transpose()?;
        let library_type = library_type_text(identity.target.library.library_type);
        let library_id = to_sql_integer(identity.target.library.library_id, "library id")?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query!(
            r#"INSERT INTO targets (library_type, library_id, parent_key, attachment_key)
               VALUES (?, ?, ?, ?)
               ON CONFLICT(library_type, library_id, parent_key, attachment_key) DO NOTHING"#,
            library_type,
            library_id,
            identity.target.parent_key,
            identity.target.attachment_key,
        )
        .execute(&mut *tx)
        .await?;
        let target = sqlx::query!(
            r#"SELECT target_id FROM targets
               WHERE library_type = ? AND library_id = ? AND parent_key = ? AND attachment_key = ?"#,
            library_type,
            library_id,
            identity.target.parent_key,
            identity.target.attachment_key,
        )
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query!(
            r#"INSERT INTO collection_targets
                   (target_id, logical_collection, qdrant_collection, provider_payload_version)
               VALUES (?, ?, ?, ?)
               ON CONFLICT(target_id, logical_collection) DO NOTHING"#,
            target.target_id,
            identity.logical_collection,
            qdrant_collection,
            payload_version,
        )
        .execute(&mut *tx)
        .await?;
        let scope = sqlx::query!(
            r#"SELECT qdrant_collection, provider_payload_version
               FROM collection_targets WHERE target_id = ? AND logical_collection = ?"#,
            target.target_id,
            identity.logical_collection,
        )
        .fetch_one(&mut *tx)
        .await?;
        if scope.qdrant_collection != qdrant_collection {
            return Err(StateError::Conflict("logical collection already maps to another Qdrant collection"));
        }
        if provider_payload_version.is_some() && scope.provider_payload_version != payload_version {
            sqlx::query!(
                r#"UPDATE collection_targets SET provider_payload_version = ?
                   WHERE target_id = ? AND logical_collection = ?"#,
                payload_version,
                target.target_id,
                identity.logical_collection,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.collection_target(identity).await?.ok_or(StateError::NotFound("collection target"))
    }

    pub(crate) async fn collection_target(
        &self,
        identity: &ScopeIdentity,
    ) -> Result<Option<CollectionTargetRecord>, StateError> {
        let library_type = library_type_text(identity.target.library.library_type);
        let library_id = to_sql_integer(identity.target.library.library_id, "library id")?;
        let row = sqlx::query!(
            r#"SELECT ct.qdrant_collection, ct.desired_generation, ct.applied_generation,
                      ct.active_job_id, ct.provider_payload_version, ct.status,
                      ct.stale_vectors_json, ct.stale_indexes_json, ct.last_success_at_ms
               FROM collection_targets ct
               JOIN targets t ON t.target_id = ct.target_id
               WHERE t.library_type = ? AND t.library_id = ? AND t.parent_key = ? AND t.attachment_key = ?
                 AND ct.logical_collection = ?"#,
            library_type,
            library_id,
            identity.target.parent_key,
            identity.target.attachment_key,
            identity.logical_collection,
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(CollectionTargetRecord {
                identity: identity.clone(),
                qdrant_collection: row.qdrant_collection,
                desired_generation: from_sql_integer(row.desired_generation, "desired generation")?,
                applied_generation: from_sql_integer(row.applied_generation, "applied generation")?,
                active_job_id: row
                    .active_job_id
                    .as_deref()
                    .map(|bytes| Uuid::from_slice(bytes).map_err(|_| StateError::CorruptValue("active job id")))
                    .transpose()?,
                provider_payload_version: row
                    .provider_payload_version
                    .map(|value| from_sql_integer(value, "provider payload version"))
                    .transpose()?,
                status: parse_collection_status(&row.status)?,
                stale_vectors: parse_string_list(&row.stale_vectors_json, "stale vector list")?,
                stale_indexes: parse_string_list(&row.stale_indexes_json, "stale index list")?,
                last_success_at_ms: row
                    .last_success_at_ms
                    .map(|value| from_sql_integer(value, "scope success timestamp"))
                    .transpose()?,
            })
        })
        .transpose()
    }

    /// Return all active and retired rows for one collection-target scope.
    pub(crate) async fn memberships(&self, identity: &ScopeIdentity) -> Result<Vec<PointMembershipRecord>, StateError> {
        let library_type = library_type_text(identity.target.library.library_type);
        let library_id = to_sql_integer(identity.target.library.library_id, "library id")?;
        let rows = sqlx::query!(
            r#"SELECT pm.point_uuid, pm.vector_name, pm.embedding_profile,
                      pm.embedding_profile_digest, pm.payload_path,
                      pm.input_digest, pm.applied_generation, pm.lifecycle
               FROM point_memberships pm
               JOIN collection_targets ct ON ct.collection_target_id = pm.collection_target_id
               JOIN targets t ON t.target_id = ct.target_id
               WHERE t.library_type = ? AND t.library_id = ? AND t.parent_key = ? AND t.attachment_key = ?
                 AND ct.logical_collection = ?
               ORDER BY pm.point_uuid, pm.vector_name"#,
            library_type,
            library_id,
            identity.target.parent_key,
            identity.target.attachment_key,
            identity.logical_collection,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(PointMembershipRecord {
                    point_uuid: Uuid::from_slice(&row.point_uuid)
                        .map_err(|_| StateError::CorruptValue("point UUID"))?,
                    vector_name: row.vector_name,
                    embedding_profile: row.embedding_profile,
                    embedding_profile_digest: fixed_digest(&row.embedding_profile_digest)?,
                    payload_path: row.payload_path,
                    input_digest: fixed_digest(&row.input_digest)?,
                    applied_generation: from_sql_integer(row.applied_generation, "membership generation")?,
                    lifecycle: parse_membership_lifecycle(&row.lifecycle)?,
                })
            })
            .collect()
    }

    /// Insert or idempotently reuse one immutable desired plan. The plan's
    /// target generation is checked against the next collection-target
    /// generation, and its schema binding must still be applied.
    pub(crate) async fn enqueue_plan(&self, plan: &VectorSyncPlan) -> Result<EnqueueResult, StateError> {
        self.enqueue_draft(&ImmutableJobDraft::upsert(plan.clone())).await
    }

    /// Persist an authoritative target-deletion plan through the same job,
    /// claim, failure, confirmation, and pruning lifecycle as ordinary upserts.
    pub(crate) async fn enqueue_deletion_plan(&self, plan: &VectorSyncPlan) -> Result<EnqueueResult, StateError> {
        self.enqueue_draft(&ImmutableJobDraft::deletion(plan.clone())).await
    }

    async fn enqueue_draft(&self, draft: &ImmutableJobDraft) -> Result<EnqueueResult, StateError> {
        self.writable().await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (job_id, created) = Self::enqueue_in_transaction(&mut tx, draft, now_ms()?).await?;
        tx.commit().await?;
        let job = self.job(job_id).await?.ok_or(StateError::NotFound("enqueued job"))?;
        Ok(if created {
            EnqueueResult::Created(job)
        } else {
            EnqueueResult::Reused(job)
        })
    }

    /// Persist every required immutable job for one stable source interval and
    /// compare-and-set its cursor in the same transaction. Any rejected plan
    /// or cursor race rolls back all earlier job drafts in the interval.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn commit_source_interval(
        &self,
        interval: &StableSourceInterval,
    ) -> Result<Vec<EnqueueResult>, StateError> {
        self.writable().await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if Self::cursor_in_transaction(&mut tx, &interval.partition).await? != interval.expected_cursor {
            return Err(StateError::Conflict("source cursor compare-and-set failed"));
        }
        let now = now_ms()?;
        let mut keys = Vec::with_capacity(interval.jobs.len());
        for job in &interval.jobs {
            keys.push((Self::enqueue_in_transaction(&mut tx, job, now).await?, job.plan.job_id));
        }
        let candidate = to_sql_integer(interval.candidate_cursor, "source cursor")?;
        let source = source_text(interval.partition.source);
        let library_type = library_type_text(interval.partition.library.library_type);
        let library_id = to_sql_integer(interval.partition.library.library_id, "library id")?;
        match interval.expected_cursor {
            None => {
                let inserted = sqlx::query!(
                    r#"INSERT INTO zotero_sync_cursors
                           (source_kind, server_identity, library_type, library_id, object_version, last_success_at_ms)
                       VALUES (?, ?, ?, ?, ?, ?)
                       ON CONFLICT(source_kind, server_identity, library_type, library_id) DO NOTHING"#,
                    source,
                    interval.partition.server_identity,
                    library_type,
                    library_id,
                    candidate,
                    now,
                )
                .execute(&mut *tx)
                .await?;
                if inserted.rows_affected() != 1 {
                    return Err(StateError::Conflict("source cursor appeared during interval commit"));
                }
            }
            Some(expected) => {
                let expected = to_sql_integer(expected, "expected source cursor")?;
                let updated = sqlx::query!(
                    r#"UPDATE zotero_sync_cursors
                       SET object_version = ?, last_success_at_ms = ?
                       WHERE source_kind = ? AND server_identity = ? AND library_type = ? AND library_id = ?
                         AND object_version = ?"#,
                    candidate,
                    now,
                    source,
                    interval.partition.server_identity,
                    library_type,
                    library_id,
                    expected,
                )
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() != 1 {
                    return Err(StateError::Conflict("source cursor compare-and-set failed"));
                }
            }
        }
        tx.commit().await?;
        let mut results = Vec::with_capacity(keys.len());
        for ((_, created), job_id) in keys {
            let job = self.job(job_id).await?.ok_or(StateError::NotFound("committed interval job"))?;
            results.push(if created {
                EnqueueResult::Created(job)
            } else {
                EnqueueResult::Reused(job)
            });
        }
        Ok(results)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn cursor(&self, partition: &CursorPartition) -> Result<Option<u64>, StateError> {
        let source = source_text(partition.source);
        let library_type = library_type_text(partition.library.library_type);
        let library_id = to_sql_integer(partition.library.library_id, "library id")?;
        let value = sqlx::query_scalar!(
            r#"SELECT object_version FROM zotero_sync_cursors
               WHERE source_kind = ? AND server_identity = ? AND library_type = ? AND library_id = ?"#,
            source,
            partition.server_identity,
            library_type,
            library_id,
        )
        .fetch_optional(&self.pool)
        .await?;
        value.map(|version| from_sql_integer(version, "source cursor")).transpose()
    }

    /// Atomically claim a pending/retryable job. The persisted plan digest,
    /// active-scope slot, target generation and applied schema fence are all
    /// checked before the compare-and-set to `dispatching`.
    pub(crate) async fn claim_job(&self, job_id: Uuid) -> Result<ClaimResult, StateError> {
        self.writable().await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query!(
            r#"SELECT j.state, j.target_generation, j.plan_digest, j.snapshot_json,
                      j.collection_target_id, ct.active_job_id
               FROM sync_jobs j JOIN collection_targets ct
                 ON ct.collection_target_id = j.collection_target_id
               WHERE j.job_id = ?"#,
            job_id.as_bytes().as_slice(),
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(ClaimResult::NotFound);
        };
        match parse_job_state(&row.state)? {
            JobState::Applied => return Err(StateError::Conflict("applied job cannot be claimed")),
            JobState::Failed => {
                tx.rollback().await?;
                return Ok(ClaimResult::TerminalFailed(
                    self.job(job_id).await?.ok_or(StateError::NotFound("failed job"))?,
                ));
            }
            JobState::Dispatching => {
                tx.rollback().await?;
                return Ok(ClaimResult::BusyRetryable(
                    self.job(job_id).await?.ok_or(StateError::NotFound("dispatching job"))?,
                ));
            }
            JobState::Pending | JobState::Retryable => {}
        }
        if row.active_job_id.as_deref() != Some(job_id.as_bytes().as_slice()) {
            return Err(StateError::Conflict("job is not the active scope generation"));
        }
        let snapshot = row.snapshot_json.as_deref().ok_or(StateError::CorruptValue("replayable job snapshot"))?;
        let plan = VectorSyncPlan::from_snapshot(snapshot)?;
        if plan.job_id != job_id
            || plan.target_generation != from_sql_integer(row.target_generation, "target generation")?
            || plan.digest()? != fixed_digest(&row.plan_digest)?
        {
            return Err(StateError::CorruptValue("immutable plan snapshot identity"));
        }
        Self::require_applied_schema(&mut tx, &plan.logical_collection, plan.schema_generation, plan.schema_digest)
            .await?;
        let updated = sqlx::query!(
            r#"UPDATE sync_jobs SET state = 'dispatching', attempt_count = attempt_count + 1, updated_at_ms = ?
               WHERE job_id = ? AND state IN ('pending', 'retryable')
                 AND target_generation = ? AND plan_digest = ?"#,
            now_ms()?,
            job_id.as_bytes().as_slice(),
            row.target_generation,
            row.plan_digest,
        )
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(StateError::Conflict("job dispatch claim compare-and-set failed"));
        }
        tx.commit().await?;
        Ok(ClaimResult::Claimed(self.job(job_id).await?.ok_or(StateError::NotFound("claimed job"))?))
    }

    /// Persist a transient or terminal outcome only for the matching active
    /// job/generation/digest. Terminal failure releases the slot and prunes the
    /// snapshot; transient failure preserves the exact replay snapshot.
    pub(crate) async fn fail_job(
        &self,
        job_id: Uuid,
        target_generation: u64,
        digest: [u8; 32],
        failure: &JobFailure,
    ) -> Result<SyncJobRecord, StateError> {
        self.writable().await?;
        validate_failure_diagnostic(&failure.category, &failure.message)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query!(
            r#"SELECT j.collection_target_id, j.target_generation, j.plan_digest, j.state, ct.active_job_id
               FROM sync_jobs j JOIN collection_targets ct
                 ON ct.collection_target_id = j.collection_target_id
               WHERE j.job_id = ?"#,
            job_id.as_bytes().as_slice(),
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StateError::NotFound("sync job"))?;
        if row.active_job_id.as_deref() != Some(job_id.as_bytes().as_slice())
            || from_sql_integer(row.target_generation, "target generation")? != target_generation
            || fixed_digest(&row.plan_digest)? != digest
            || !matches!(row.state.as_str(), "pending" | "dispatching" | "retryable")
        {
            return Err(StateError::Conflict("failure does not match the active immutable job"));
        }
        let now = now_ms()?;
        let updated = match failure.disposition {
            FailureDisposition::Retryable => {
                sqlx::query!(
                    r#"UPDATE sync_jobs SET state = 'retryable', last_error_category = ?,
                       last_error_message = ?, updated_at_ms = ?
                   WHERE job_id = ? AND target_generation = ? AND plan_digest = ?
                     AND state IN ('pending', 'dispatching', 'retryable')"#,
                    failure.category,
                    failure.message,
                    now,
                    job_id.as_bytes().as_slice(),
                    row.target_generation,
                    row.plan_digest,
                )
                .execute(&mut *tx)
                .await?
            }
            FailureDisposition::Terminal => {
                sqlx::query!(
                    r#"UPDATE sync_jobs SET state = 'failed', snapshot_json = NULL,
                       last_error_category = ?, last_error_message = ?, updated_at_ms = ?
                   WHERE job_id = ? AND target_generation = ? AND plan_digest = ?
                     AND state IN ('pending', 'dispatching', 'retryable')"#,
                    failure.category,
                    failure.message,
                    now,
                    job_id.as_bytes().as_slice(),
                    row.target_generation,
                    row.plan_digest,
                )
                .execute(&mut *tx)
                .await?
            }
        };
        if updated.rows_affected() != 1 {
            return Err(StateError::Conflict("job failure compare-and-set failed"));
        }
        if failure.disposition == FailureDisposition::Terminal {
            let released = sqlx::query!(
                r#"UPDATE collection_targets SET active_job_id = NULL,
                       status = CASE WHEN status = 'deleting' THEN
                           CASE WHEN stale_vectors_json <> '[]' OR stale_indexes_json <> '[]' THEN 'stale' ELSE 'current' END
                           ELSE status END
                   WHERE collection_target_id = ? AND active_job_id = ?"#,
                row.collection_target_id,
                job_id.as_bytes().as_slice(),
            )
            .execute(&mut *tx)
            .await?;
            if released.rows_affected() != 1 {
                return Err(StateError::Conflict("terminal job could not release active scope"));
            }
        }
        tx.commit().await?;
        self.job(job_id).await?.ok_or(StateError::NotFound("updated sync job"))
    }

    pub(crate) async fn job(&self, job_id: Uuid) -> Result<Option<SyncJobRecord>, StateError> {
        let row = sqlx::query!(
            r#"SELECT j.job_id, j.target_generation, j.operation, j.plan_digest,
                      j.snapshot_json, j.state, j.attempt_count, j.last_error_category,
                      j.last_error_message, j.created_at_ms, j.updated_at_ms,
                      t.library_type, t.library_id, t.parent_key, t.attachment_key, ct.logical_collection
               FROM sync_jobs j
               JOIN collection_targets ct ON ct.collection_target_id = j.collection_target_id
               JOIN targets t ON t.target_id = ct.target_id
               WHERE j.job_id = ?"#,
            job_id.as_bytes().as_slice(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let row_id = Uuid::from_slice(&row.job_id).map_err(|_| StateError::CorruptValue("job UUID"))?;
            if row_id != job_id {
                return Err(StateError::CorruptValue("job identity"));
            }
            Ok(SyncJobRecord {
                job_id,
                scope: ScopeIdentity {
                    target: TargetIdentity {
                        library: LibraryIdentity {
                            library_type: library_type(&row.library_type)?,
                            library_id: from_sql_integer(row.library_id, "library id")?,
                        },
                        parent_key: row.parent_key,
                        attachment_key: row.attachment_key,
                    },
                    logical_collection: row.logical_collection,
                },
                target_generation: from_sql_integer(row.target_generation, "target generation")?,
                operation: parse_job_operation(&row.operation)?,
                plan_digest: fixed_digest(&row.plan_digest)?,
                snapshot_json: row.snapshot_json,
                state: parse_job_state(&row.state)?,
                attempt_count: from_sql_integer(row.attempt_count, "attempt count")?,
                last_error_category: row.last_error_category,
                last_error_message: row.last_error_message,
                created_at_ms: from_sql_integer(row.created_at_ms, "job creation timestamp")?,
                updated_at_ms: from_sql_integer(row.updated_at_ms, "job update timestamp")?,
            })
        })
        .transpose()
    }

    /// Enumerate immutable plans that can be dispatched or replayed after a
    /// restart, in stable creation/job-ID order. Snapshots remain available for
    /// every returned row by the database state constraint.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn replayable_jobs(&self) -> Result<Vec<SyncJobRecord>, StateError> {
        let rows = sqlx::query!(
            "SELECT job_id FROM sync_jobs WHERE state IN ('pending', 'retryable') ORDER BY created_at_ms, job_id"
        )
        .fetch_all(&self.pool)
        .await?;
        let mut jobs = Vec::with_capacity(rows.len());
        for row in rows {
            let job_id = Uuid::from_slice(&row.job_id).map_err(|_| StateError::CorruptValue("replayable job UUID"))?;
            jobs.push(self.job(job_id).await?.ok_or(StateError::NotFound("replayable job"))?);
        }
        Ok(jobs)
    }

    async fn enqueue_in_transaction(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        draft: &ImmutableJobDraft,
        now: i64,
    ) -> Result<(Uuid, bool), StateError> {
        let plan = &draft.plan;
        let snapshot = plan.snapshot()?;
        if VectorSyncPlan::from_snapshot(&snapshot)? != *plan {
            return Err(StateError::CorruptValue("non-replayable immutable plan"));
        }
        let digest = plan.digest()?;
        let target_generation = to_sql_integer(plan.target_generation, "target generation")?;
        let library_type = library_type_text(plan.library.library_type);
        let library_id = to_sql_integer(plan.library.library_id, "library id")?;
        let operation = match draft.operation {
            JobOperation::Upsert => "upsert",
            JobOperation::Deletion => "deletion",
        };

        // Check immutable ID reuse before current-generation or membership
        // fences. Applied jobs have pruned snapshots and their memberships may
        // have changed since confirmation; the stored digest remains the
        // immutable identity for that already-existing job.
        let existing = sqlx::query!(
            r#"SELECT j.target_generation, j.operation, j.plan_digest, j.snapshot_json, j.state,
                      t.library_type, t.library_id, t.parent_key, t.attachment_key,
                      ct.logical_collection, ct.qdrant_collection
               FROM sync_jobs j
               JOIN collection_targets ct ON ct.collection_target_id = j.collection_target_id
               JOIN targets t ON t.target_id = ct.target_id
               WHERE j.job_id = ?"#,
            plan.job_id.as_bytes().as_slice(),
        )
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(existing) = existing {
            let same_scope = existing.library_type == library_type
                && from_sql_integer(existing.library_id, "library id")? == plan.library.library_id
                && existing.parent_key == plan.parent_key
                && existing.attachment_key == plan.attachment_key
                && existing.logical_collection == plan.logical_collection
                && existing.qdrant_collection == plan.qdrant_collection;
            let same_immutable_job = from_sql_integer(existing.target_generation, "target generation")?
                == plan.target_generation
                && existing.operation == operation
                && fixed_digest(&existing.plan_digest)? == digest;
            if !same_scope || !same_immutable_job {
                return Err(StateError::Conflict("job ID already belongs to a different immutable plan or scope"));
            }
            match existing.snapshot_json.as_deref() {
                Some(existing_snapshot) if existing_snapshot != snapshot => {
                    return Err(StateError::Conflict("job ID snapshot differs from its stored immutable plan"));
                }
                None if existing.state != "applied" && existing.state != "failed" => {
                    return Err(StateError::CorruptValue("missing replayable immutable job snapshot"));
                }
                _ => {}
            }
            return Ok((plan.job_id, false));
        }

        if draft.operation == JobOperation::Deletion
            && (!plan.desired_points.is_empty()
                || plan.deletions.is_empty()
                || !plan.expected_memberships()?.is_empty())
        {
            return Err(StateError::Contract(StateContractError::Invalid(
                "target deletion plan must remove all retained memberships",
            )));
        }

        sqlx::query!(
            r#"INSERT INTO targets (library_type, library_id, parent_key, attachment_key)
               VALUES (?, ?, ?, ?)
               ON CONFLICT(library_type, library_id, parent_key, attachment_key) DO NOTHING"#,
            library_type,
            library_id,
            plan.parent_key,
            plan.attachment_key,
        )
        .execute(&mut **tx)
        .await?;
        let target = sqlx::query!(
            r#"SELECT target_id FROM targets WHERE library_type = ? AND library_id = ?
                 AND parent_key = ? AND attachment_key = ?"#,
            library_type,
            library_id,
            plan.parent_key,
            plan.attachment_key,
        )
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query!(
            r#"INSERT INTO collection_targets (target_id, logical_collection, qdrant_collection)
               VALUES (?, ?, ?)
               ON CONFLICT(target_id, logical_collection) DO NOTHING"#,
            target.target_id,
            plan.logical_collection,
            plan.qdrant_collection,
        )
        .execute(&mut **tx)
        .await?;
        let scope = sqlx::query!(
            r#"SELECT collection_target_id, qdrant_collection, desired_generation, active_job_id, status
               FROM collection_targets WHERE target_id = ? AND logical_collection = ?"#,
            target.target_id,
            plan.logical_collection,
        )
        .fetch_one(&mut **tx)
        .await?;
        if scope.qdrant_collection != plan.qdrant_collection {
            return Err(StateError::Conflict("logical collection maps to another Qdrant collection"));
        }
        if scope.active_job_id.is_some() {
            return Err(StateError::Conflict("collection target already has an active immutable job"));
        }

        let existing_memberships = scoped_memberships(tx, scope.collection_target_id).await?;
        validate_plan_priors(plan, draft.operation, &existing_memberships)?;
        Self::require_applied_schema(tx, &plan.logical_collection, plan.schema_generation, plan.schema_digest).await?;

        let next_generation =
            scope.desired_generation.checked_add(1).ok_or(StateError::IntegerOverflow("next target generation"))?;
        if next_generation != target_generation {
            return Err(StateError::Conflict("plan target generation is not the next scope generation"));
        }
        sqlx::query!(
            r#"INSERT INTO sync_jobs
                   (job_id, collection_target_id, target_generation, operation, plan_digest,
                    snapshot_json, snapshot_schema_version, state, created_at_ms, updated_at_ms)
               VALUES (?, ?, ?, ?, ?, ?, 1, 'pending', ?, ?)"#,
            plan.job_id.as_bytes().as_slice(),
            scope.collection_target_id,
            target_generation,
            operation,
            digest.as_slice(),
            snapshot,
            now,
            now,
        )
        .execute(&mut **tx)
        .await?;
        let status = if operation == "deletion" {
            "deleting"
        } else if scope.status == "removed" {
            "current"
        } else {
            scope.status.as_str()
        };
        let updated = sqlx::query!(
            r#"UPDATE collection_targets
               SET desired_generation = ?, active_job_id = ?, status = ?
               WHERE collection_target_id = ? AND desired_generation = ? AND active_job_id IS NULL"#,
            target_generation,
            plan.job_id.as_bytes().as_slice(),
            status,
            scope.collection_target_id,
            scope.desired_generation,
        )
        .execute(&mut **tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(StateError::Conflict("scope generation allocation compare-and-set failed"));
        }
        Ok((plan.job_id, true))
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn cursor_in_transaction(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        partition: &CursorPartition,
    ) -> Result<Option<u64>, StateError> {
        let value = sqlx::query_scalar!(
            r#"SELECT object_version FROM zotero_sync_cursors
               WHERE source_kind = ? AND server_identity = ? AND library_type = ? AND library_id = ?"#,
            source_text(partition.source),
            partition.server_identity,
            library_type_text(partition.library.library_type),
            to_sql_integer(partition.library.library_id, "library id")?,
        )
        .fetch_optional(&mut **tx)
        .await?;
        value.map(|version| from_sql_integer(version, "source cursor")).transpose()
    }

    pub(super) async fn require_applied_schema(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        logical_collection: &str,
        generation: u64,
        digest: [u8; 32],
    ) -> Result<(), StateError> {
        let row = sqlx::query!(
            r#"SELECT applied_generation, applied_digest FROM collection_schema_state
               WHERE logical_collection = ?"#,
            logical_collection,
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(StateError::Conflict("collection schema has no applied state"))?;
        if from_sql_integer(row.applied_generation, "applied schema generation")? != generation
            || row.applied_digest.as_deref() != Some(digest.as_slice())
        {
            return Err(StateError::Conflict("collection schema generation/digest fence is stale"));
        }
        Ok(())
    }
}

async fn scoped_memberships(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    collection_target_id: i64,
) -> Result<BTreeMap<(Uuid, String), MembershipLifecycle>, StateError> {
    let rows = sqlx::query!(
        "SELECT point_uuid, vector_name, lifecycle FROM point_memberships WHERE collection_target_id = ?",
        collection_target_id,
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut memberships = BTreeMap::new();
    for row in rows {
        let point_uuid = Uuid::from_slice(&row.point_uuid).map_err(|_| StateError::CorruptValue("point UUID"))?;
        let key = (point_uuid, row.vector_name);
        let lifecycle = parse_membership_lifecycle(&row.lifecycle)?;
        if memberships.insert(key, lifecycle).is_some() {
            return Err(StateError::CorruptValue("duplicate collection membership"));
        }
    }
    Ok(memberships)
}

fn validate_plan_priors(
    plan: &VectorSyncPlan,
    operation: JobOperation,
    current: &BTreeMap<(Uuid, String), MembershipLifecycle>,
) -> Result<(), StateError> {
    let supplied: BTreeSet<(Uuid, String)> =
        plan.prior_memberships.iter().map(|prior| (prior.point_uuid, prior.vector_name.clone())).collect();
    let persisted: BTreeSet<(Uuid, String)> = current.keys().cloned().collect();
    if supplied.len() != plan.prior_memberships.len() || supplied != persisted {
        return Err(StateError::Conflict("plan prior memberships do not exactly match the collection scope"));
    }

    for deletion in &plan.deletions {
        let affected: Vec<MembershipLifecycle> = match deletion.vector_name.as_ref() {
            Some(vector_name) => {
                current.get(&(deletion.point_uuid, vector_name.clone())).copied().into_iter().collect()
            }
            None => current
                .iter()
                .filter_map(|((point_uuid, _), lifecycle)| (*point_uuid == deletion.point_uuid).then_some(*lifecycle))
                .collect(),
        };
        if affected.is_empty() {
            return Err(StateError::Conflict("deletion is not grounded in a current scoped membership"));
        }
        if operation == JobOperation::Upsert && affected.contains(&MembershipLifecycle::Retired) {
            return Err(StateError::Conflict("ordinary upsert cannot delete retired memberships"));
        }
    }
    Ok(())
}

// FIX: This should instead be a FromString or some trait bound. This is not idiomatic. <04-11-2026>
fn parse_collection_status(value: &str) -> Result<CollectionTargetStatus, StateError> {
    match value {
        "current" => Ok(CollectionTargetStatus::Current),
        "stale" => Ok(CollectionTargetStatus::Stale),
        "deleting" => Ok(CollectionTargetStatus::Deleting),
        "removed" => Ok(CollectionTargetStatus::Removed),
        _ => Err(StateError::CorruptValue("collection-target status")),
    }
}

pub(super) fn parse_membership_lifecycle(value: &str) -> Result<MembershipLifecycle, StateError> {
    match value {
        "active" => Ok(MembershipLifecycle::Active),
        "retired" => Ok(MembershipLifecycle::Retired),
        _ => Err(StateError::CorruptValue("membership lifecycle")),
    }
}

fn parse_job_operation(value: &str) -> Result<JobOperation, StateError> {
    match value {
        "upsert" => Ok(JobOperation::Upsert),
        "deletion" => Ok(JobOperation::Deletion),
        _ => Err(StateError::CorruptValue("job operation")),
    }
}

fn parse_job_state(value: &str) -> Result<JobState, StateError> {
    match value {
        "pending" => Ok(JobState::Pending),
        "dispatching" => Ok(JobState::Dispatching),
        "retryable" => Ok(JobState::Retryable),
        "applied" => Ok(JobState::Applied),
        "failed" => Ok(JobState::Failed),
        _ => Err(StateError::CorruptValue("job state")),
    }
}

pub(super) fn parse_string_list(value: &str, field: &'static str) -> Result<Vec<String>, StateError> {
    let list: Vec<String> = serde_json::from_str(value).map_err(|_| StateError::CorruptValue(field))?;
    if list.iter().any(|entry| entry.trim().is_empty()) {
        return Err(StateError::CorruptValue(field));
    }
    let unique: Vec<String> = list.iter().cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if unique != list {
        return Err(StateError::CorruptValue(field));
    }
    Ok(list)
}

#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn source_text(source: ObservationSource) -> &'static str {
    match source {
        ObservationSource::Local => "local",
        ObservationSource::Web => "web",
    }
}
