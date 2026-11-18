use super::operations::parse_string_list;
use super::types::validate_failure_diagnostic;
use super::*;

use sha2::{Digest, Sha256};

const SCHEMA_DIGEST_PREFIX: &[u8] = b"zotero-mcp.collection-schema.v1\0";

impl SqliteIndexState {
    /// Canonicalize and claim desired collection schema. Concurrent requests
    /// for the same active digest reuse one generation; a new digest cannot
    /// replace a pending/retrying/reconciling generation.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn claim_collection_schema(
        &self,
        logical_collection: &str,
        desired: &CollectionSchemaSnapshot,
    ) -> Result<SchemaClaimResult, StateError> {
        self.writable().await?;
        validate_nonempty_text("logical collection", logical_collection)?;
        validate_schema_snapshot(desired)?;
        let snapshot_json = canonical_serialized(desired)?;
        let digest = schema_digest(snapshot_json.as_bytes());
        let now = now_ms()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let existing = Self::schema_row(&mut tx, logical_collection).await?;

        let result = match existing {
            None => {
                sqlx::query!(
                    r#"INSERT INTO collection_schema_state
                           (logical_collection, desired_generation, desired_digest, desired_snapshot_json,
                            applied_generation, active_generation, state, updated_at_ms)
                       VALUES (?, 1, ?, ?, 0, 1, 'reconciling', ?)"#,
                    logical_collection,
                    digest.as_slice(),
                    snapshot_json,
                    now,
                )
                .execute(&mut *tx)
                .await?;
                SchemaClaimResult::Claimed {
                    generation: 1,
                    digest,
                }
            }
            Some(row)
                if row.active_generation.is_none() && row.applied_digest.as_deref() == Some(digest.as_slice()) =>
            {
                SchemaClaimResult::AlreadyApplied {
                    generation: from_sql_integer(row.applied_generation, "applied schema generation")?,
                    digest,
                }
            }
            Some(row) => {
                let active = row
                    .active_generation
                    .map(|value| from_sql_integer(value, "active schema generation"))
                    .transpose()?;
                if let Some(active_generation) = active {
                    let active_digest = row
                        .desired_digest
                        .as_deref()
                        .map(fixed_digest)
                        .transpose()?
                        .ok_or(StateError::CorruptValue("active desired schema digest"))?;
                    if active_digest != digest {
                        SchemaClaimResult::BusyRetryable {
                            generation: active_generation,
                            digest: active_digest,
                        }
                    } else {
                        match parse_schema_state(&row.state)? {
                            SchemaReconcileState::Failed => SchemaClaimResult::TerminalFailed {
                                generation: active_generation,
                                digest: active_digest,
                                reason: row
                                    .last_error_message
                                    .unwrap_or_else(|| "schema reconciliation failed".to_owned()),
                            },
                            SchemaReconcileState::Reconciling => SchemaClaimResult::BusyRetryable {
                                generation: active_generation,
                                digest: active_digest,
                            },
                            SchemaReconcileState::Pending | SchemaReconcileState::Retryable => {
                                let updated = sqlx::query!(
                                    r#"UPDATE collection_schema_state
                                       SET state = 'reconciling', updated_at_ms = ?
                                       WHERE logical_collection = ? AND active_generation = ?
                                         AND desired_digest = ? AND state IN ('pending', 'retryable')"#,
                                    now,
                                    logical_collection,
                                    to_sql_integer(active_generation, "active schema generation")?,
                                    active_digest.as_slice(),
                                )
                                .execute(&mut *tx)
                                .await?;
                                if updated.rows_affected() != 1 {
                                    return Err(StateError::Conflict("schema claim compare-and-set failed"));
                                }
                                SchemaClaimResult::Claimed {
                                    generation: active_generation,
                                    digest: active_digest,
                                }
                            }
                            SchemaReconcileState::Applied => {
                                return Err(StateError::CorruptValue("active applied schema state"));
                            }
                        }
                    }
                } else if row.desired_digest.as_deref() == Some(digest.as_slice()) {
                    let generation = from_sql_integer(row.desired_generation, "desired schema generation")?;
                    match parse_schema_state(&row.state)? {
                        SchemaReconcileState::Failed => SchemaClaimResult::TerminalFailed {
                            generation,
                            digest,
                            reason: row.last_error_message.unwrap_or_else(|| "schema reconciliation failed".to_owned()),
                        },
                        SchemaReconcileState::Applied => SchemaClaimResult::AlreadyApplied {
                            generation,
                            digest,
                        },
                        SchemaReconcileState::Pending | SchemaReconcileState::Retryable => {
                            let updated = sqlx::query!(
                                r#"UPDATE collection_schema_state
                                   SET state = 'reconciling', active_generation = desired_generation,
                                       updated_at_ms = ?
                                   WHERE logical_collection = ? AND desired_generation = ?
                                     AND desired_digest = ? AND active_generation IS NULL
                                     AND state IN ('pending', 'retryable')"#,
                                now,
                                logical_collection,
                                row.desired_generation,
                                digest.as_slice(),
                            )
                            .execute(&mut *tx)
                            .await?;
                            if updated.rows_affected() != 1 {
                                return Err(StateError::Conflict("schema claim compare-and-set failed"));
                            }
                            SchemaClaimResult::Claimed {
                                generation,
                                digest,
                            }
                        }
                        SchemaReconcileState::Reconciling => SchemaClaimResult::BusyRetryable {
                            generation,
                            digest,
                        },
                    }
                } else {
                    let generation = row
                        .desired_generation
                        .checked_add(1)
                        .ok_or(StateError::IntegerOverflow("next schema generation"))?;
                    let updated = sqlx::query!(
                        r#"UPDATE collection_schema_state
                           SET desired_generation = ?, desired_digest = ?, desired_snapshot_json = ?,
                               active_generation = ?, state = 'reconciling',
                               last_error_category = NULL, last_error_message = NULL, updated_at_ms = ?
                           WHERE logical_collection = ? AND desired_generation = ?
                             AND active_generation IS NULL"#,
                        generation,
                        digest.as_slice(),
                        snapshot_json,
                        generation,
                        now,
                        logical_collection,
                        row.desired_generation,
                    )
                    .execute(&mut *tx)
                    .await?;
                    if updated.rows_affected() != 1 {
                        return Err(StateError::Conflict("new schema generation allocation failed"));
                    }
                    SchemaClaimResult::Claimed {
                        generation: from_sql_integer(generation, "schema generation")?,
                        digest,
                    }
                }
            }
        };
        tx.commit().await?;
        Ok(result)
    }

    /// Record retryable or terminal reconciliation failure. Retryable state
    /// retains the active generation; terminal state releases it while keeping
    /// the desired snapshot for diagnostics and a later corrected generation.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn fail_collection_schema(
        &self,
        logical_collection: &str,
        generation: u64,
        digest: [u8; 32],
        failure: &SchemaFailure,
    ) -> Result<(), StateError> {
        self.writable().await?;
        validate_failure_diagnostic(&failure.category, &failure.message)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let state = match failure.disposition {
            FailureDisposition::Retryable => "retryable",
            FailureDisposition::Terminal => "failed",
        };
        let active = match failure.disposition {
            FailureDisposition::Retryable => Some(to_sql_integer(generation, "schema generation")?),
            FailureDisposition::Terminal => None,
        };
        let updated = sqlx::query!(
            r#"UPDATE collection_schema_state
               SET state = ?, active_generation = ?, last_error_category = ?,
                   last_error_message = ?, updated_at_ms = ?
               WHERE logical_collection = ? AND active_generation = ? AND desired_generation = ?
                 AND desired_digest = ? AND state IN ('reconciling', 'retryable', 'pending')"#,
            state,
            active,
            failure.category,
            failure.message,
            now_ms()?,
            logical_collection,
            to_sql_integer(generation, "schema generation")?,
            to_sql_integer(generation, "schema generation")?,
            digest.as_slice(),
        )
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(StateError::StaleSchemaConfirmation);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Atomically apply a matching collection-schema confirmation, merge the
    /// desired-vs-applied vector/index staleness into every target scope in the
    /// logical collection, and advance the applied snapshot.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn confirm_collection_schema(
        &self,
        logical_collection: &str,
        generation: u64,
        digest: [u8; 32],
    ) -> Result<(), StateError> {
        self.writable().await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row =
            Self::schema_row(&mut tx, logical_collection).await?.ok_or(StateError::NotFound("collection schema"))?;
        if row.active_generation != Some(to_sql_integer(generation, "schema generation")?)
            || row.desired_generation != to_sql_integer(generation, "schema generation")?
            || row.desired_digest.as_deref() != Some(digest.as_slice())
            || !matches!(row.state.as_str(), "reconciling" | "retryable" | "pending")
        {
            return Err(StateError::StaleSchemaConfirmation);
        }
        let desired_json = row
            .desired_snapshot_json
            .as_deref()
            .ok_or(StateError::CorruptValue("desired collection schema snapshot"))?;
        let desired: CollectionSchemaSnapshot = parse_canonical_schema(desired_json)?;
        let applied = match row.applied_snapshot_json.as_deref() {
            Some(snapshot) => parse_canonical_schema(snapshot)?,
            None => CollectionSchemaSnapshot::default(),
        };
        let added_vectors: Vec<String> =
            desired.vectors.keys().filter(|name| !applied.vectors.contains_key(*name)).cloned().collect();
        let changed_indexes: Vec<String> = desired
            .payload_indexes
            .iter()
            .filter(|(path, value)| applied.payload_indexes.get(*path) != Some(*value))
            .map(|(path, _)| path.clone())
            .chain(applied.payload_indexes.keys().filter(|path| !desired.payload_indexes.contains_key(*path)).cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let scopes = sqlx::query!(
            r#"SELECT collection_target_id, stale_vectors_json, stale_indexes_json
               FROM collection_targets WHERE logical_collection = ?"#,
            logical_collection,
        )
        .fetch_all(&mut *tx)
        .await?;
        for scope in scopes {
            let mut stale_vectors: BTreeSet<String> =
                parse_string_list(&scope.stale_vectors_json, "stale vector list")?.into_iter().collect();
            stale_vectors.extend(added_vectors.iter().cloned());
            let mut stale_indexes: BTreeSet<String> =
                parse_string_list(&scope.stale_indexes_json, "stale index list")?.into_iter().collect();
            stale_indexes.extend(changed_indexes.iter().cloned());
            let vectors_json = serde_json::to_string(&stale_vectors.into_iter().collect::<Vec<_>>())?;
            let indexes_json = serde_json::to_string(&stale_indexes.into_iter().collect::<Vec<_>>())?;
            let has_staleness = vectors_json != "[]" || indexes_json != "[]";
            sqlx::query!(
                r#"UPDATE collection_targets SET stale_vectors_json = ?, stale_indexes_json = ?,
                       status = CASE WHEN ? THEN 'stale' ELSE status END
                   WHERE collection_target_id = ?"#,
                vectors_json,
                indexes_json,
                has_staleness,
                scope.collection_target_id,
            )
            .execute(&mut *tx)
            .await?;
        }

        let updated = sqlx::query!(
            r#"UPDATE collection_schema_state
               SET applied_generation = ?, applied_digest = ?, applied_snapshot_json = ?,
                   active_generation = NULL, state = 'applied', last_error_category = NULL,
                   last_error_message = NULL, updated_at_ms = ?
               WHERE logical_collection = ? AND active_generation = ? AND desired_generation = ?
                 AND desired_digest = ?"#,
            to_sql_integer(generation, "schema generation")?,
            digest.as_slice(),
            desired_json,
            now_ms()?,
            logical_collection,
            to_sql_integer(generation, "schema generation")?,
            to_sql_integer(generation, "schema generation")?,
            digest.as_slice(),
        )
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(StateError::StaleSchemaConfirmation);
        }
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn collection_schema(
        &self,
        logical_collection: &str,
    ) -> Result<Option<CollectionSchemaRecord>, StateError> {
        let mut tx = self.pool.begin().await?;
        let row = Self::schema_row(&mut tx, logical_collection).await?;
        tx.commit().await?;
        row.map(|row| schema_record(logical_collection, row)).transpose()
    }

    async fn schema_row(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        logical_collection: &str,
    ) -> Result<Option<SchemaRow>, StateError> {
        let row = sqlx::query!(
            r#"SELECT desired_generation, desired_digest, desired_snapshot_json,
                      applied_generation, applied_digest, applied_snapshot_json,
                      active_generation, state, last_error_category, last_error_message
               FROM collection_schema_state WHERE logical_collection = ?"#,
            logical_collection,
        )
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row.map(|row| SchemaRow {
            desired_generation: row.desired_generation,
            desired_digest: row.desired_digest,
            desired_snapshot_json: row.desired_snapshot_json,
            applied_generation: row.applied_generation,
            applied_digest: row.applied_digest,
            applied_snapshot_json: row.applied_snapshot_json,
            active_generation: row.active_generation,
            state: row.state,
            last_error_category: row.last_error_category,
            last_error_message: row.last_error_message,
        }))
    }
}

#[derive(Debug)]
struct SchemaRow {
    desired_generation: i64,
    desired_digest: Option<Vec<u8>>,
    desired_snapshot_json: Option<String>,
    applied_generation: i64,
    applied_digest: Option<Vec<u8>>,
    applied_snapshot_json: Option<String>,
    active_generation: Option<i64>,
    state: String,
    last_error_category: Option<String>,
    last_error_message: Option<String>,
}

fn schema_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(SCHEMA_DIGEST_PREFIX);
    hasher.update(bytes);
    hasher.finalize().into()
}

fn validate_schema_snapshot(snapshot: &CollectionSchemaSnapshot) -> Result<(), StateError> {
    for (name, value) in &snapshot.vectors {
        validate_nonempty_text("vector name", name)?;
        canonical_json(value)?;
    }
    for (path, value) in &snapshot.payload_indexes {
        validate_nonempty_text("payload index path", path)?;
        canonical_json(value)?;
    }
    Ok(())
}

fn parse_canonical_schema(value: &str) -> Result<CollectionSchemaSnapshot, StateError> {
    let snapshot: CollectionSchemaSnapshot = serde_json::from_str(value)?;
    validate_schema_snapshot(&snapshot)?;
    if canonical_serialized(&snapshot)? != value {
        return Err(StateError::CorruptValue("non-canonical collection schema snapshot"));
    }
    Ok(snapshot)
}

fn parse_schema_state(value: &str) -> Result<SchemaReconcileState, StateError> {
    match value {
        "pending" => Ok(SchemaReconcileState::Pending),
        "reconciling" => Ok(SchemaReconcileState::Reconciling),
        "retryable" => Ok(SchemaReconcileState::Retryable),
        "applied" => Ok(SchemaReconcileState::Applied),
        "failed" => Ok(SchemaReconcileState::Failed),
        _ => Err(StateError::CorruptValue("collection schema state")),
    }
}

fn schema_record(logical_collection: &str, row: SchemaRow) -> Result<CollectionSchemaRecord, StateError> {
    let desired_generation = from_sql_integer(row.desired_generation, "desired schema generation")?;
    let desired_digest = row.desired_digest.as_deref().map(fixed_digest).transpose()?;
    validate_schema_pair(
        desired_generation,
        desired_digest,
        row.desired_snapshot_json.as_deref(),
        "desired collection schema",
    )?;
    let applied_generation = from_sql_integer(row.applied_generation, "applied schema generation")?;
    let applied_digest = row.applied_digest.as_deref().map(fixed_digest).transpose()?;
    validate_schema_pair(
        applied_generation,
        applied_digest,
        row.applied_snapshot_json.as_deref(),
        "applied collection schema",
    )?;
    if applied_generation > desired_generation {
        return Err(StateError::CorruptValue("collection schema generations"));
    }
    let active_generation =
        row.active_generation.map(|value| from_sql_integer(value, "active schema generation")).transpose()?;
    let state = parse_schema_state(&row.state)?;
    match (active_generation, state) {
        (
            Some(active),
            SchemaReconcileState::Pending | SchemaReconcileState::Reconciling | SchemaReconcileState::Retryable,
        ) if active == desired_generation => {}
        (None, SchemaReconcileState::Failed) => {}
        (None, SchemaReconcileState::Applied)
            if applied_generation == desired_generation && applied_digest == desired_digest => {}
        _ => return Err(StateError::CorruptValue("collection schema lifecycle")),
    }
    Ok(CollectionSchemaRecord {
        logical_collection: logical_collection.to_owned(),
        desired_generation,
        desired_digest,
        desired_snapshot_json: row.desired_snapshot_json,
        applied_generation,
        applied_digest,
        applied_snapshot_json: row.applied_snapshot_json,
        active_generation,
        state,
        last_error_category: row.last_error_category,
        last_error_message: row.last_error_message,
    })
}

fn validate_schema_pair(
    generation: u64,
    digest: Option<[u8; 32]>,
    snapshot_json: Option<&str>,
    field: &'static str,
) -> Result<(), StateError> {
    match (generation, digest, snapshot_json) {
        (0, None, None) => Ok(()),
        (generation, Some(digest), Some(snapshot)) if generation > 0 => {
            parse_canonical_schema(snapshot)?;
            if schema_digest(snapshot.as_bytes()) == digest {
                Ok(())
            } else {
                Err(StateError::CorruptValue(field))
            }
        }
        _ => Err(StateError::CorruptValue(field)),
    }
}
