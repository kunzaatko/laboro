use super::operations::{parse_membership_lifecycle, parse_string_list};
use super::*;

use std::collections::{BTreeMap, BTreeSet};

use crate::semantic::planning::{ConfirmedVectorSync, DesiredVectorMembership, PlanContractError};

impl SqliteIndexState {
    /// Validate and commit a vector-sync confirmation. The caller must pass
    /// the same plan that was durably enqueued; this transaction checks the
    /// active job, target generation, digest, library/target/collection,
    /// applied schema fence, and exact final membership set before mutation.
    pub(crate) async fn confirm_plan(
        &self,
        plan: &VectorSyncPlan,
        confirmation: &ConfirmedVectorSync,
    ) -> Result<(), StateError> {
        self.writable().await?;
        confirmation.validate_against(plan)?;
        let expected = plan.expected_memberships()?;
        let mut expected_keys: BTreeSet<(Uuid, String)> = BTreeSet::new();
        for membership in expected {
            if !expected_keys.insert((membership.point_uuid, membership.vector_name)) {
                return Err(StateError::CorruptValue("duplicate expected membership"));
            }
        }
        let confirmed_keys: BTreeSet<(Uuid, String)> = confirmation
            .resulting_memberships
            .iter()
            .map(|membership| (membership.point_uuid, membership.vector_name.clone()))
            .collect();
        if expected_keys != confirmed_keys {
            return Err(StateError::StaleConfirmation);
        }

        let plan_digest = plan.digest()?;
        let target_generation = to_sql_integer(plan.target_generation, "target generation")?;
        if confirmation.target_generation != plan.target_generation
            || confirmation.schema_generation != plan.schema_generation
            || confirmation.schema_digest != plan.schema_digest
        {
            return Err(StateError::StaleConfirmation);
        }

        let desired_vectors = desired_vector_map(plan)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let job = sqlx::query!(
            r#"SELECT j.collection_target_id, j.target_generation, j.plan_digest,
                      j.state, j.operation, ct.active_job_id, ct.logical_collection,
                      ct.qdrant_collection,
                      t.library_type, t.library_id, t.parent_key, t.attachment_key
               FROM sync_jobs j
               JOIN collection_targets ct ON ct.collection_target_id = j.collection_target_id
               JOIN targets t ON t.target_id = ct.target_id
               WHERE j.job_id = ?"#,
            plan.job_id.as_bytes().as_slice(),
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StateError::StaleConfirmation)?;
        let matching_identity = job.library_type == library_type_text(plan.library.library_type)
            && from_sql_integer(job.library_id, "library id")? == plan.library.library_id
            && job.parent_key == plan.parent_key
            && job.attachment_key == plan.attachment_key
            && job.logical_collection == plan.logical_collection
            && job.qdrant_collection == plan.qdrant_collection;
        if !matching_identity
            || job.active_job_id.as_deref() != Some(plan.job_id.as_bytes().as_slice())
            || from_sql_integer(job.target_generation, "target generation")? != plan.target_generation
            || fixed_digest(&job.plan_digest)? != plan_digest
            || job.state != "dispatching"
        {
            return Err(StateError::StaleConfirmation);
        }
        Self::require_applied_schema(&mut tx, &plan.logical_collection, plan.schema_generation, plan.schema_digest)
            .await?;

        let existing_rows = sqlx::query!(
            r#"SELECT point_uuid, vector_name, embedding_profile, embedding_profile_digest,
                      payload_path,
                      input_digest, lifecycle
               FROM point_memberships WHERE collection_target_id = ?"#,
            job.collection_target_id,
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut existing = BTreeMap::new();
        for row in existing_rows {
            let point = Uuid::from_slice(&row.point_uuid).map_err(|_| StateError::CorruptValue("point UUID"))?;
            let lifecycle = parse_membership_lifecycle(&row.lifecycle)?;
            existing.insert(
                (point, row.vector_name.clone()),
                ExistingMembership {
                    embedding_profile: row.embedding_profile,
                    embedding_profile_digest: fixed_digest(&row.embedding_profile_digest)?,
                    payload_path: row.payload_path,
                    input_digest: fixed_digest(&row.input_digest)?,
                    lifecycle,
                },
            );
        }

        let is_deletion = job.operation == "deletion";
        // Retired vector memberships are a safety fence against whole-point
        // deletion and survive ordinary sync. An authoritative target
        // deletion is the only operation allowed to prune retired rows too.
        if is_deletion {
            sqlx::query!("DELETE FROM point_memberships WHERE collection_target_id = ?", job.collection_target_id,)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query!(
                "DELETE FROM point_memberships WHERE collection_target_id = ? AND lifecycle = 'active'",
                job.collection_target_id,
            )
            .execute(&mut *tx)
            .await?;
        }
        for (point_uuid, vector_name) in &expected_keys {
            let (profile, profile_digest, path, input_digest, lifecycle) =
                match desired_vectors.get(&(*point_uuid, vector_name.clone())) {
                    Some(vector) => (
                        vector.embedding_profile.as_str(),
                        vector.embedding_profile_digest.as_slice(),
                        vector.payload_path.as_str(),
                        vector.input_digest.as_slice(),
                        MembershipLifecycle::Active,
                    ),
                    None => {
                        let retained =
                            existing.get(&(*point_uuid, vector_name.clone())).ok_or(StateError::StaleConfirmation)?;
                        (
                            retained.embedding_profile.as_str(),
                            retained.embedding_profile_digest.as_slice(),
                            retained.payload_path.as_str(),
                            retained.input_digest.as_slice(),
                            retained.lifecycle,
                        )
                    }
                };
            let lifecycle_text = match lifecycle {
                MembershipLifecycle::Active => "active",
                MembershipLifecycle::Retired => "retired",
            };
            sqlx::query!(
                r#"INSERT INTO point_memberships
                           (collection_target_id, point_uuid, vector_name, embedding_profile,
                            embedding_profile_digest, payload_path, input_digest, applied_generation, lifecycle)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(collection_target_id, point_uuid, vector_name) DO UPDATE SET
                       embedding_profile = excluded.embedding_profile,
                       embedding_profile_digest = excluded.embedding_profile_digest,
                       payload_path = excluded.payload_path,
                       input_digest = excluded.input_digest,
                       applied_generation = excluded.applied_generation,
                       lifecycle = excluded.lifecycle"#,
                job.collection_target_id,
                point_uuid.as_bytes().as_slice(),
                vector_name,
                profile,
                profile_digest,
                path,
                input_digest,
                target_generation,
                lifecycle_text,
            )
            .execute(&mut *tx)
            .await?;
        }

        let now = now_ms()?;
        let updated_job = sqlx::query!(
            r#"UPDATE sync_jobs SET state = 'applied', snapshot_json = NULL,
                   last_error_category = NULL, last_error_message = NULL, updated_at_ms = ?
               WHERE job_id = ? AND target_generation = ? AND plan_digest = ? AND state = 'dispatching'"#,
            now,
            plan.job_id.as_bytes().as_slice(),
            target_generation,
            plan_digest.as_slice(),
        )
        .execute(&mut *tx)
        .await?;
        if updated_job.rows_affected() != 1 {
            return Err(StateError::StaleConfirmation);
        }

        let existing_scope = sqlx::query!(
            "SELECT stale_vectors_json, stale_indexes_json FROM collection_targets WHERE collection_target_id = ?",
            job.collection_target_id,
        )
        .fetch_one(&mut *tx)
        .await?;
        let mut stale_vectors: BTreeSet<String> =
            parse_string_list(&existing_scope.stale_vectors_json, "stale vector list")?.into_iter().collect();
        // The applied schema generation/digest was fenced in this transaction.
        // Complete payload replacement satisfies its index marks; a newer
        // schema confirmation would have failed that fence rather than losing
        // its staleness. Still reject malformed stored marker JSON.
        let _ = parse_string_list(&existing_scope.stale_indexes_json, "stale index list")?;
        if !is_deletion {
            stale_vectors.retain(|name| !desired_vectors.values().any(|vector| vector.name == *name));
        }
        let stale_vectors_json = serde_json::to_string(&stale_vectors.into_iter().collect::<Vec<_>>())?;
        let scope_status = if is_deletion {
            "removed"
        } else if stale_vectors_json == "[]" {
            "current"
        } else {
            "stale"
        };
        let updated_scope = sqlx::query!(
            r#"UPDATE collection_targets
                SET active_job_id = NULL, applied_generation = ?, stale_vectors_json = ?, stale_indexes_json = '[]',
                   status = ?, last_success_at_ms = ?
               WHERE collection_target_id = ? AND active_job_id = ? AND desired_generation = ?"#,
            target_generation,
            stale_vectors_json,
            scope_status,
            now,
            job.collection_target_id,
            plan.job_id.as_bytes().as_slice(),
            target_generation,
        )
        .execute(&mut *tx)
        .await?;
        if updated_scope.rows_affected() != 1 {
            return Err(StateError::StaleConfirmation);
        }
        if is_deletion {
            sqlx::query!(
                r#"UPDATE targets SET target_status = 'removed'
                   WHERE target_id = (SELECT target_id FROM collection_targets WHERE collection_target_id = ?)
                     AND NOT EXISTS (
                         SELECT 1 FROM collection_targets other
                         WHERE other.target_id = targets.target_id AND other.status <> 'removed'
                     )"#,
                job.collection_target_id,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Debug)]
struct ExistingMembership {
    embedding_profile: String,
    embedding_profile_digest: [u8; 32],
    payload_path: String,
    input_digest: [u8; 32],
    lifecycle: MembershipLifecycle,
}

fn desired_vector_map(plan: &VectorSyncPlan) -> Result<BTreeMap<(Uuid, String), DesiredVectorMembership>, StateError> {
    let mut desired = BTreeMap::new();
    for point in &plan.desired_points {
        let point_uuid = point.inputs.point_uuid().map_err(PlanContractError::from)?;
        for vector in &point.vectors {
            let key = (point_uuid, vector.name.clone());
            if desired.insert(key, vector.clone()).is_some() {
                return Err(StateError::CorruptValue("duplicate desired vector membership"));
            }
        }
    }
    Ok(desired)
}
