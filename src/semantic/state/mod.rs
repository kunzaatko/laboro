//! Orchestrator-owned durable indexing ledger.
//!
//! This is intentionally a private capability. The adapter exposes concrete
//! records and focused transitions, not a public pool or a generic repository
//! abstraction. All multi-row state changes use short `BEGIN IMMEDIATE`
//! transactions; external Zotero, cache, embedding, and Qdrant work belongs
//! outside those transactions.

mod confirmation;
mod operations;
mod schema;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use types::*;

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{ConnectOptions, Connection, Row, Sqlite, SqliteConnection, SqlitePool};
use thiserror::Error;
use uuid::Uuid;

use crate::semantic::planning::{PlanContractError, VectorSyncPlan, canonical_json};
use crate::zotero::indexing_source::{LibraryType, ObservationSource};

const APPLICATION_ID: i64 = 1_515_012_944;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const LEDGER_TABLES: [&str; 6] = [
    "targets",
    "collection_targets",
    "point_memberships",
    "sync_jobs",
    "zotero_sync_cursors",
    "collection_schema_state",
];
const MIGRATION_VERSION: i64 = 20_261_103_000_000;
const LEDGER_COLUMNS: [(&str, &[&str]); 6] = [
    (
        "targets",
        &[
            "target_id",
            "library_type",
            "library_id",
            "parent_key",
            "attachment_key",
            "observation_source",
            "server_id",
            "object_version",
            "current_payload_digest",
            "current_freshness_json",
            "indexed_payload_digest",
            "indexed_freshness_json",
            "indexed_object_version",
            "indexed_at_ms",
            "extraction_processing_identity",
            "artifact_bundle_identity",
            "provider_document_identity",
            "parser_identity",
            "chunk_materialization_identity",
            "chunk_manifest_digest",
            "rendering_materialization_identity",
            "canonical_provenance_json",
            "extraction_status",
            "target_status",
            "observed_at_ms",
        ],
    ),
    (
        "collection_targets",
        &[
            "collection_target_id",
            "target_id",
            "logical_collection",
            "qdrant_collection",
            "desired_generation",
            "applied_generation",
            "active_job_id",
            "provider_payload_version",
            "status",
            "stale_vectors_json",
            "stale_indexes_json",
            "last_success_at_ms",
        ],
    ),
    (
        "point_memberships",
        &[
            "collection_target_id",
            "point_uuid",
            "vector_name",
            "embedding_profile",
            "embedding_profile_digest",
            "payload_path",
            "input_digest",
            "applied_generation",
            "lifecycle",
        ],
    ),
    (
        "sync_jobs",
        &[
            "job_id",
            "collection_target_id",
            "target_generation",
            "operation",
            "plan_digest",
            "snapshot_json",
            "snapshot_schema_version",
            "state",
            "attempt_count",
            "last_error_category",
            "last_error_message",
            "created_at_ms",
            "updated_at_ms",
        ],
    ),
    (
        "zotero_sync_cursors",
        &["source_kind", "server_identity", "library_type", "library_id", "object_version", "last_success_at_ms"],
    ),
    (
        "collection_schema_state",
        &[
            "logical_collection",
            "desired_generation",
            "desired_digest",
            "desired_snapshot_json",
            "applied_generation",
            "applied_digest",
            "applied_snapshot_json",
            "active_generation",
            "state",
            "last_error_category",
            "last_error_message",
            "updated_at_ms",
        ],
    ),
];

#[derive(Debug, Error)]
pub(crate) enum StateError {
    #[error("SQLite ledger I/O failed: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("SQLite migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("ledger filesystem operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("ledger writer guard task failed: {0}")]
    WriterGuardTask(#[from] tokio::task::JoinError),
    #[error("ledger JSON is invalid or non-canonical: {0}")]
    Json(#[from] serde_json::Error),
    #[error("plan contract rejected ledger operation: {0}")]
    Plan(#[from] PlanContractError),
    #[error("invalid ledger contract: {0}")]
    Contract(#[from] StateContractError),
    #[error("refusing to modify an existing database that is not a Zotero index ledger")]
    UnmanagedDatabase,
    #[error("existing Zotero ledger schema is incomplete or inconsistent")]
    InvalidDatabaseIdentity,
    #[error("Zotero index ledger already has an active writer")]
    WriterBusy,
    #[error("ledger path must name a file")]
    InvalidLedgerPath,
    #[error("read-only SQLite WAL view requires an existing shared-memory sidecar")]
    ReadOnlyWalNeedsSharedMemory,
    #[error("ledger value cannot be represented by SQLite INTEGER: {0}")]
    IntegerOverflow(&'static str),
    #[error("ledger contains malformed {0}")]
    CorruptValue(&'static str),
    #[error("stale or conflicting ledger operation: {0}")]
    Conflict(&'static str),
    #[error("ledger row was not found: {0}")]
    NotFound(&'static str),
    #[error("job confirmation does not match the currently active immutable job")]
    StaleConfirmation,
    #[error("collection schema confirmation does not match the active reconciliation")]
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    StaleSchemaConfirmation,
}

/// SQLx adapter with a single-connection pool and a process-wide writer guard
/// held for the lifetime of writable instances. Read-only open never creates,
/// migrates, configures WAL, takes the guard, or performs restart recovery.
pub(crate) struct SqliteIndexState {
    path: PathBuf,
    pool: SqlitePool,
    readonly: bool,
    // Kept open for the full writable state lifetime. Dropping this file
    // releases the OS lock; its lock inode is deliberately never unlinked.
    writer_guard: Option<File>,
}

impl std::fmt::Debug for SqliteIndexState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteIndexState")
            .field("path", &self.path)
            .field("readonly", &self.readonly)
            .finish_non_exhaustive()
    }
}

impl SqliteIndexState {
    /// Opens or creates the ledger, returning [`StateError::WriterBusy`] when
    /// another writable instance owns it. Ownership is validated before any
    /// persistent PRAGMA/migration write; the OS guard remains held through
    /// recovery and until this state is dropped.
    pub(crate) async fn open(path: impl AsRef<Path>) -> Result<Self, StateError> {
        let path = canonical_writable_path(path.as_ref()).await?;
        let guard_path = writer_guard_path(&path)?;
        let guard_already_exists = tokio::fs::try_exists(&guard_path).await?;
        let existed_before_guard = tokio::fs::try_exists(&path).await?;
        if existed_before_guard && !guard_already_exists {
            validate_sqlite_header(&path).await?;
            // Validate existing user data before creating the permanent lock
            // inode. The preflight is read-only and also understands a WAL
            // that needs its transient shared-memory index reconstructed.
            if let Err(preflight_error) = preflight_database(&path, false).await {
                // A first owner may have acquired its guard and begun a
                // migration after our initial existence check. Prefer the
                // retryable busy classification over a transient read error,
                // without creating a guard inode for an unmanaged database.
                drop(try_existing_writer_guard(&path).await?);
                return Err(preflight_error);
            }
        }

        // If a guard inode already exists, try it before even reading the
        // database. In particular, a competing opener cannot inspect or
        // recover a database whose first writer is still migrating it.
        let writer_guard = acquire_writer_guard(&path).await?;
        if tokio::fs::try_exists(&path).await? {
            // Revalidate after acquiring the guard to close the race between
            // the first preflight and ownership of the writer lifetime.
            validate_sqlite_header(&path).await?;
            preflight_database(&path, false).await?;
        } else {
            // An absent database is initialized only after this process owns
            // the per-ledger writer lock.
            SqliteConnectOptions::new().filename(&path).create_if_missing(true).connect().await?;
            preflight_database(&path, false).await?;
        }

        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(false)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full);
        let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await?;

        sqlx::migrate!("./migrations").run(&pool).await?;
        // The value is an application-owned compile-time constant; PRAGMA does
        // not accept a bind parameter.
        sqlx::query("PRAGMA application_id = 1515012944").execute(&pool).await?;
        validate_owned_schema(&pool).await?;

        let state = Self {
            path,
            pool,
            readonly: false,
            writer_guard: Some(writer_guard),
        };
        state.recover_interrupted().await?;
        Ok(state)
    }

    /// Opens an existing, migrated ledger without any writes. Returns `None`
    /// when the path does not exist; callers can use that result for genuinely
    /// empty dry-run planning without creating a database or journal.
    pub(crate) async fn open_readonly(path: impl AsRef<Path>) -> Result<Option<Self>, StateError> {
        let path = path.as_ref().to_path_buf();
        if !tokio::fs::try_exists(&path).await? {
            return Ok(None);
        }
        validate_sqlite_header(&path).await?;
        preflight_database(&path, true).await?;

        let options = readonly_options(&path, true).await?;
        let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await?;
        validate_owned_schema(&pool).await?;
        Ok(Some(Self {
            path,
            pool,
            readonly: true,
            writer_guard: None,
        }))
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Finish SQLite shutdown/checkpointing before releasing writer ownership.
    /// Callers completing an execution pass must not expose a closing WAL view
    /// to their immediately following read-only plan.
    pub(crate) async fn close(self) {
        self.pool.close().await;
    }

    async fn writable(&self) -> Result<(), StateError> {
        if self.readonly || self.writer_guard.is_none() {
            Err(StateError::Conflict("read-only ledger view cannot write"))
        } else {
            Ok(())
        }
    }

    /// Convert interrupted external dispatch into replayable immutable jobs
    /// before a new desired generation may be allocated. No external I/O is
    /// performed while this immediate transaction is held.
    async fn recover_interrupted(&self) -> Result<(), StateError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let now = now_ms()?;
        sqlx::query!(
            r#"UPDATE sync_jobs
               SET state = 'retryable', updated_at_ms = ?
               WHERE state = 'dispatching'"#,
            now
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            r#"UPDATE collection_schema_state
               SET state = 'retryable', updated_at_ms = ?
               WHERE state = 'reconciling'"#,
            now
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Persist the latest source observation without modifying successful
    /// extraction identities, membership rows, or applied generations.
    pub(crate) async fn record_target_observation(&self, observation: &TargetObservation) -> Result<(), StateError> {
        self.writable().await?;
        validate_observation(observation)?;
        let library_type = library_type_text(observation.target.library.library_type);
        let library_id = to_sql_integer(observation.target.library.library_id, "library id")?;
        let object_version =
            observation.object_version.map(|value| to_sql_integer(value, "Zotero object version")).transpose()?;
        let observed_at_ms = to_sql_integer(observation.observed_at_ms, "observation timestamp")?;
        let freshness_json = canonical_serialized(&observation.freshness)?;
        let (source, server_id) = match observation.source {
            ObservationSource::Local => ("local", observation.server_id.as_ref().map(|value| value.0.as_str())),
            ObservationSource::Web => ("web", None),
        };

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query!(
            r#"UPDATE collection_targets SET status = 'stale'
               WHERE status IN ('current','stale') AND target_id IN (
                 SELECT target_id FROM targets WHERE library_type = ? AND library_id = ?
                   AND parent_key = ? AND attachment_key = ?
                   AND (current_payload_digest IS NOT ? OR current_freshness_json IS NOT ?)
               )"#,
            library_type,
            library_id,
            observation.target.parent_key,
            observation.target.attachment_key,
            observation.payload_digest.as_slice(),
            &freshness_json,
        )
        .execute(&mut *tx)
        .await?;

        sqlx::query!(
            r#"INSERT INTO targets (
                   library_type, library_id, parent_key, attachment_key,
                   observation_source, server_id, object_version,
                   current_payload_digest, current_freshness_json, observed_at_ms,
                   target_status
               ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'available')
               ON CONFLICT(library_type, library_id, parent_key, attachment_key) DO UPDATE SET
                   observation_source = excluded.observation_source,
                   server_id = excluded.server_id,
                   object_version = excluded.object_version,
                   current_payload_digest = excluded.current_payload_digest,
                   current_freshness_json = excluded.current_freshness_json,
                   observed_at_ms = excluded.observed_at_ms,
                   extraction_status = CASE
                       WHEN indexed_freshness_json IS NULL THEN extraction_status
                       WHEN indexed_freshness_json = excluded.current_freshness_json THEN 'current'
                       ELSE 'stale' END,
                   target_status = 'available'"#,
            library_type,
            library_id,
            observation.target.parent_key,
            observation.target.attachment_key,
            source,
            server_id,
            object_version,
            observation.payload_digest.as_slice(),
            &freshness_json,
            observed_at_ms,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Record failure only for the still-current observation; successful
    /// identities and applied collection memberships remain untouched.
    pub(crate) async fn record_extraction_failure(&self, observation: &TargetObservation) -> Result<(), StateError> {
        self.writable().await?;
        validate_observation(observation)?;
        let kind = library_type_text(observation.target.library.library_type);
        let id = to_sql_integer(observation.target.library.library_id, "library id")?;
        let version = observation.object_version.map(|value| to_sql_integer(value, "object version")).transpose()?;
        let freshness = canonical_serialized(&observation.freshness)?;
        let changed = sqlx::query!(
            r#"UPDATE targets SET extraction_status = 'failed'
               WHERE library_type = ? AND library_id = ? AND parent_key = ? AND attachment_key = ?
                 AND current_payload_digest = ? AND current_freshness_json = ? AND object_version IS ?"#,
            kind,
            id,
            observation.target.parent_key,
            observation.target.attachment_key,
            observation.payload_digest.as_slice(),
            freshness,
            version,
        )
        .execute(&self.pool)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(StateError::Conflict("target observation changed during extraction"));
        }
        Ok(())
    }

    /// Record extraction-stage completion after the caller has durably
    /// published and validated the complete cache bundle. Failed extraction
    /// must not call this method; it leaves the previous successful identities
    /// untouched.
    pub(crate) async fn record_extraction_success(
        &self,
        target: &TargetIdentity,
        success: &ExtractionSuccess,
    ) -> Result<(), StateError> {
        self.writable().await?;
        validate_success(target, success)?;
        let library_type = library_type_text(target.library.library_type);
        let library_id = to_sql_integer(target.library.library_id, "library id")?;
        let indexed_object_version = success
            .indexed_object_version
            .map(|value| to_sql_integer(value, "indexed Zotero object version"))
            .transpose()?;
        let indexed_at_ms = to_sql_integer(success.indexed_at_ms, "index timestamp")?;
        let freshness_json = canonical_serialized(&success.freshness)?;
        let provenance_json = canonical_serialized(&success.provenance)?;

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query!(
            r#"UPDATE collection_targets SET status = 'stale'
               WHERE status IN ('current','stale') AND target_id IN (
                 SELECT target_id FROM targets WHERE library_type = ? AND library_id = ?
                   AND parent_key = ? AND attachment_key = ?
                   AND (extraction_processing_identity IS NOT ? OR provider_document_identity IS NOT ?
                        OR parser_identity IS NOT ?)
               )"#,
            library_type,
            library_id,
            target.parent_key,
            target.attachment_key,
            success.extraction_processing_identity,
            success.provider_document_identity,
            success.parser_identity,
        )
        .execute(&mut *tx)
        .await?;

        let result = sqlx::query!(
            r#"UPDATE targets SET
                   indexed_payload_digest = ?, indexed_freshness_json = ?,
                   indexed_object_version = ?, indexed_at_ms = ?,
                   extraction_processing_identity = ?, artifact_bundle_identity = ?,
                   provider_document_identity = ?, parser_identity = ?,
                   chunk_materialization_identity = ?, chunk_manifest_digest = ?,
                   rendering_materialization_identity = ?, canonical_provenance_json = ?,
                   extraction_status = 'current', target_status = 'available'
               WHERE library_type = ? AND library_id = ? AND parent_key = ? AND attachment_key = ?
                 AND current_payload_digest = ? AND current_freshness_json = ? AND object_version IS ?"#,
            success.payload_digest.as_slice(),
            &freshness_json,
            indexed_object_version,
            indexed_at_ms,
            success.extraction_processing_identity,
            success.artifact_bundle_identity,
            success.provider_document_identity,
            success.parser_identity,
            success.chunk_materialization_identity,
            success.chunk_manifest_digest.as_ref().map(|value| value.as_slice()),
            success.rendering_materialization_identity,
            provenance_json,
            library_type,
            library_id,
            target.parent_key,
            target.attachment_key,
            success.payload_digest.as_slice(),
            &freshness_json,
            indexed_object_version,
        )
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 {
            return Err(StateError::NotFound("target observation before extraction completion"));
        }
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn target(&self, identity: &TargetIdentity) -> Result<Option<TargetRecord>, StateError> {
        let library_type = library_type_text(identity.library.library_type);
        let library_id = to_sql_integer(identity.library.library_id, "library id")?;
        let row = sqlx::query!(
            r#"SELECT observation_source, server_id, object_version,
                      current_payload_digest, current_freshness_json,
                      indexed_payload_digest, indexed_freshness_json,
                      indexed_object_version, indexed_at_ms,
                      extraction_processing_identity, artifact_bundle_identity,
                      provider_document_identity, parser_identity,
                      chunk_materialization_identity, chunk_manifest_digest,
                      rendering_materialization_identity, canonical_provenance_json,
                      extraction_status, target_status
               FROM targets
               WHERE library_type = ? AND library_id = ? AND parent_key = ? AND attachment_key = ?"#,
            library_type,
            library_id,
            identity.parent_key,
            identity.attachment_key,
        )
        .fetch_optional(&self.pool)
        .await?;

        row.map(|row| {
            validate_canonical_json_text(row.current_freshness_json.as_deref(), "current freshness")?;
            validate_canonical_json_text(row.indexed_freshness_json.as_deref(), "indexed freshness")?;
            validate_canonical_json_text(row.canonical_provenance_json.as_deref(), "canonical provenance")?;
            Ok(TargetRecord {
                identity: identity.clone(),
                observation_source: row.observation_source.as_deref().map(parse_observation_source).transpose()?,
                server_id: row.server_id,
                object_version: row
                    .object_version
                    .map(|value| from_sql_integer(value, "object version"))
                    .transpose()?,
                current_payload_digest: row.current_payload_digest.as_deref().map(fixed_digest).transpose()?,
                current_freshness_json: row.current_freshness_json,
                indexed_payload_digest: row.indexed_payload_digest.as_deref().map(fixed_digest).transpose()?,
                indexed_freshness_json: row.indexed_freshness_json,
                indexed_object_version: row
                    .indexed_object_version
                    .map(|value| from_sql_integer(value, "indexed object version"))
                    .transpose()?,
                indexed_at_ms: row
                    .indexed_at_ms
                    .map(|value| from_sql_integer(value, "indexed timestamp"))
                    .transpose()?,
                extraction_processing_identity: row.extraction_processing_identity,
                artifact_bundle_identity: row.artifact_bundle_identity,
                provider_document_identity: row.provider_document_identity,
                parser_identity: row.parser_identity,
                chunk_materialization_identity: row.chunk_materialization_identity,
                chunk_manifest_digest: row.chunk_manifest_digest.as_deref().map(fixed_digest).transpose()?,
                rendering_materialization_identity: row.rendering_materialization_identity,
                provenance_json: row.canonical_provenance_json,
                extraction_status: parse_extraction_status(&row.extraction_status)?,
                target_status: parse_target_status(&row.target_status)?,
            })
        })
        .transpose()
    }
}

async fn canonical_writable_path(path: &Path) -> Result<PathBuf, StateError> {
    if tokio::fs::try_exists(path).await? {
        return Ok(tokio::fs::canonicalize(path).await?);
    }

    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(parent).await?;
    let canonical_parent = tokio::fs::canonicalize(parent).await?;
    let file_name = path.file_name().ok_or(StateError::InvalidLedgerPath)?;
    Ok(canonical_parent.join(file_name))
}

fn writer_guard_path(ledger_path: &Path) -> Result<PathBuf, StateError> {
    let mut file_name = ledger_path.file_name().ok_or(StateError::InvalidLedgerPath)?.to_os_string();
    file_name.push(".writer.lock");
    Ok(ledger_path.with_file_name(file_name))
}

async fn acquire_writer_guard(ledger_path: &Path) -> Result<File, StateError> {
    let guard_path = writer_guard_path(ledger_path)?;
    tokio::task::spawn_blocking(move || -> Result<File, StateError> {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(guard_path)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(StateError::WriterBusy),
            Err(TryLockError::Error(error)) => Err(StateError::Io(error)),
        }
    })
    .await?
}

async fn try_existing_writer_guard(ledger_path: &Path) -> Result<Option<File>, StateError> {
    let guard_path = writer_guard_path(ledger_path)?;
    tokio::task::spawn_blocking(move || -> Result<Option<File>, StateError> {
        let file = match OpenOptions::new().read(true).write(true).truncate(false).open(guard_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(StateError::Io(error)),
        };
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Err(StateError::WriterBusy),
            Err(TryLockError::Error(error)) => Err(StateError::Io(error)),
        }
    })
    .await?
}

async fn validate_sqlite_header(path: &Path) -> Result<(), StateError> {
    use tokio::io::AsyncReadExt;

    let mut file = tokio::fs::File::open(path).await?;
    let mut header = [0_u8; 16];
    match file.read_exact(&mut header).await {
        Ok(_) if &header == b"SQLite format 3\0" => Ok(()),
        Ok(_) => Err(StateError::UnmanagedDatabase),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Err(StateError::UnmanagedDatabase),
        Err(error) => Err(StateError::Io(error)),
    }
}

async fn preflight_database(path: &Path, forbid_sidecar_creation: bool) -> Result<(), StateError> {
    let options = readonly_options(path, forbid_sidecar_creation).await?;
    let mut connection = SqliteConnection::connect_with(&options).await?;
    let application_id: i64 = sqlx::query_scalar("PRAGMA application_id").fetch_one(&mut connection).await?;
    let objects =
        sqlx::query("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name")
            .fetch_all(&mut connection)
            .await?;
    let known_tables: BTreeSet<&str> = LEDGER_TABLES.into_iter().chain(["_sqlx_migrations"]).collect();
    let known_indexes = ["point_memberships_point_idx", "sync_jobs_state_created_idx"];
    let mut names = BTreeSet::new();
    let mut indexes = BTreeSet::new();
    for object in objects {
        let object_type: String = object.try_get("type")?;
        let object_name: String = object.try_get("name")?;
        if object_type == "table" && known_tables.contains(object_name.as_str()) {
            names.insert(object_name);
        } else if object_type == "index" && known_indexes.contains(&object_name.as_str()) {
            indexes.insert(object_name);
        } else {
            return Err(StateError::UnmanagedDatabase);
        }
    }
    if application_id == APPLICATION_ID {
        for table in LEDGER_TABLES {
            if !names.contains(table) {
                return Err(StateError::InvalidDatabaseIdentity);
            }
        }
        if !names.contains("_sqlx_migrations") {
            return Err(StateError::InvalidDatabaseIdentity);
        }
        if known_indexes.iter().any(|name| !indexes.contains(*name)) {
            return Err(StateError::InvalidDatabaseIdentity);
        }
        for (table, expected_columns) in LEDGER_COLUMNS {
            let actual_columns = sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                .bind(table)
                .fetch_all(&mut connection)
                .await?;
            if actual_columns.iter().map(String::as_str).ne(expected_columns.iter().copied()) {
                return Err(StateError::InvalidDatabaseIdentity);
            }
        }
        let installed_migration =
            sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations WHERE version = ? AND success = 1")
                .bind(MIGRATION_VERSION)
                .fetch_optional(&mut connection)
                .await?;
        if installed_migration != Some(MIGRATION_VERSION) {
            return Err(StateError::InvalidDatabaseIdentity);
        }
    } else if application_id != 0 || !names.is_empty() {
        // Existing tables or an unrelated application marker are never
        // silently adopted, migrated, or altered.
        return Err(StateError::UnmanagedDatabase);
    }
    Ok(())
}

fn sqlite_sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut file_name = path.as_os_str().to_os_string();
    file_name.push(suffix);
    PathBuf::from(file_name)
}

async fn readonly_options(path: &Path, forbid_sidecar_creation: bool) -> Result<SqliteConnectOptions, StateError> {
    let wal_exists = tokio::fs::try_exists(sqlite_sidecar_path(path, "-wal")).await?;
    let shm_exists = tokio::fs::try_exists(sqlite_sidecar_path(path, "-shm")).await?;
    let immutable = if wal_exists && shm_exists {
        false
    } else if wal_exists && forbid_sidecar_creation {
        // SQLite needs the existing WAL shared-memory index to read a WAL
        // without creating `-shm`. Fail closed rather than mutating the
        // read-only planning view or returning a stale main-file snapshot.
        return Err(StateError::ReadOnlyWalNeedsSharedMemory);
    } else {
        // With no WAL, immutable read-only mode prevents SQLite from creating
        // an empty WAL/SHM pair merely because the database's persistent mode
        // is WAL. Writable open uses the non-strict preflight path only to
        // inspect an existing WAL before deciding whether the database is
        // owned; it does not change persistent database settings here.
        !wal_exists
    };
    Ok(SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(true)
        .immutable(immutable)
        .foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT))
}

async fn validate_owned_schema(pool: &SqlitePool) -> Result<(), StateError> {
    let application_id: i64 = sqlx::query_scalar("PRAGMA application_id").fetch_one(pool).await?;
    if application_id != APPLICATION_ID {
        return Err(StateError::InvalidDatabaseIdentity);
    }
    for table in LEDGER_TABLES {
        let exists: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table)
            .fetch_one(pool)
            .await?;
        if exists != 1 {
            return Err(StateError::InvalidDatabaseIdentity);
        }
    }
    let violations = sqlx::query("PRAGMA foreign_key_check").fetch_all(pool).await?;
    if !violations.is_empty() {
        return Err(StateError::InvalidDatabaseIdentity);
    }
    Ok(())
}

fn validate_observation(observation: &TargetObservation) -> Result<(), StateError> {
    TargetIdentity::new(
        observation.target.library,
        &observation.target.parent_key,
        &observation.target.attachment_key,
    )?;
    if observation.freshness.library != observation.target.library
        || observation.freshness.attachment_key != observation.target.attachment_key
    {
        return Err(StateError::Contract(StateContractError::Invalid("freshness identity does not match target")));
    }
    if observation.observed_at_ms > i64::MAX as u64
        || observation.object_version.is_some_and(|version| version > i64::MAX as u64)
    {
        return Err(StateError::IntegerOverflow("source observation"));
    }
    match (observation.source, observation.server_id.as_ref()) {
        (ObservationSource::Local, Some(server)) if !server.0.is_empty() => {}
        (ObservationSource::Web, None) => {}
        (ObservationSource::Local, _) => {
            return Err(StateError::Contract(StateContractError::Invalid(
                "local observation requires Zotero-Server-ID",
            )));
        }
        (ObservationSource::Web, Some(_)) => {
            return Err(StateError::Contract(StateContractError::Invalid(
                "Web observation cannot carry Zotero-Server-ID",
            )));
        }
    }
    Ok(())
}

fn validate_success(target: &TargetIdentity, success: &ExtractionSuccess) -> Result<(), StateError> {
    TargetIdentity::new(target.library, &target.parent_key, &target.attachment_key)?;
    if success.freshness.library != target.library || success.freshness.attachment_key != target.attachment_key {
        return Err(StateError::Contract(StateContractError::Invalid(
            "successful extraction freshness does not match target",
        )));
    }
    for (name, value) in [
        ("extraction processing identity", &success.extraction_processing_identity),
        ("artifact bundle identity", &success.artifact_bundle_identity),
        ("provider document identity", &success.provider_document_identity),
        ("parser identity", &success.parser_identity),
    ] {
        validate_nonempty_text(name, value)?;
    }
    if success.indexed_at_ms > i64::MAX as u64
        || success.indexed_object_version.is_some_and(|version| version > i64::MAX as u64)
    {
        return Err(StateError::IntegerOverflow("successful extraction"));
    }
    Ok(())
}

fn canonical_serialized(value: &impl serde::Serialize) -> Result<String, StateError> {
    let value = serde_json::to_value(value)?;
    Ok(canonical_json(&value)?)
}

fn validate_canonical_json_text(value: Option<&str>, field: &'static str) -> Result<(), StateError> {
    let Some(value) = value else {
        return Ok(());
    };
    let parsed: serde_json::Value = serde_json::from_str(value).map_err(|_| StateError::CorruptValue(field))?;
    if canonical_json(&parsed)? != value {
        return Err(StateError::CorruptValue(field));
    }
    Ok(())
}

fn now_ms() -> Result<i64, StateError> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| StateError::CorruptValue("system clock"))?
        .as_millis();
    i64::try_from(millis).map_err(|_| StateError::IntegerOverflow("current timestamp"))
}

fn to_sql_integer(value: u64, field: &'static str) -> Result<i64, StateError> {
    i64::try_from(value).map_err(|_| StateError::IntegerOverflow(field))
}

fn from_sql_integer(value: i64, field: &'static str) -> Result<u64, StateError> {
    u64::try_from(value).map_err(|_| StateError::CorruptValue(field))
}

fn fixed_digest(value: &[u8]) -> Result<[u8; 32], StateError> {
    value.try_into().map_err(|_| StateError::CorruptValue("SHA-256 digest"))
}

fn library_type_text(value: LibraryType) -> &'static str {
    match value {
        LibraryType::Users => "users",
        LibraryType::Groups => "groups",
    }
}

fn library_type(value: &str) -> Result<LibraryType, StateError> {
    LibraryType::parse_canonical(value).ok_or(StateError::CorruptValue("library type"))
}

fn parse_observation_source(value: &str) -> Result<ObservationSource, StateError> {
    match value {
        "local" => Ok(ObservationSource::Local),
        "web" => Ok(ObservationSource::Web),
        _ => Err(StateError::CorruptValue("observation source")),
    }
}

fn parse_extraction_status(value: &str) -> Result<ExtractionStatus, StateError> {
    match value {
        "never" => Ok(ExtractionStatus::Never),
        "current" => Ok(ExtractionStatus::Current),
        "stale" => Ok(ExtractionStatus::Stale),
        "failed" => Ok(ExtractionStatus::Failed),
        _ => Err(StateError::CorruptValue("extraction status")),
    }
}

fn parse_target_status(value: &str) -> Result<TargetStatus, StateError> {
    match value {
        "available" => Ok(TargetStatus::Available),
        "removed" => Ok(TargetStatus::Removed),
        _ => Err(StateError::CorruptValue("target status")),
    }
}
