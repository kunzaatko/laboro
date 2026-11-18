CREATE TABLE targets (
    target_id INTEGER PRIMARY KEY,
    library_type TEXT NOT NULL CHECK (library_type IN ('users', 'groups')),
    library_id INTEGER NOT NULL CHECK (typeof(library_id) = 'integer' AND library_id >= 0),
    parent_key TEXT NOT NULL CHECK (length(parent_key) = 8 AND parent_key NOT GLOB '*[^A-Z0-9]*'),
    attachment_key TEXT NOT NULL CHECK (length(attachment_key) = 8 AND attachment_key NOT GLOB '*[^A-Z0-9]*'),
    observation_source TEXT CHECK (observation_source IN ('local', 'web')),
    server_id TEXT,
    object_version INTEGER CHECK (object_version IS NULL OR (typeof(object_version) = 'integer' AND object_version >= 0)),
    current_payload_digest BLOB CHECK (current_payload_digest IS NULL OR (typeof(current_payload_digest) = 'blob' AND length(current_payload_digest) = 32)),
    current_freshness_json TEXT CHECK (current_freshness_json IS NULL OR (typeof(current_freshness_json) = 'text' AND json_valid(current_freshness_json))),
    indexed_payload_digest BLOB CHECK (indexed_payload_digest IS NULL OR (typeof(indexed_payload_digest) = 'blob' AND length(indexed_payload_digest) = 32)),
    indexed_freshness_json TEXT CHECK (indexed_freshness_json IS NULL OR (typeof(indexed_freshness_json) = 'text' AND json_valid(indexed_freshness_json))),
    indexed_object_version INTEGER CHECK (indexed_object_version IS NULL OR (typeof(indexed_object_version) = 'integer' AND indexed_object_version >= 0)),
    indexed_at_ms INTEGER CHECK (indexed_at_ms IS NULL OR (typeof(indexed_at_ms) = 'integer' AND indexed_at_ms >= 0)),
    extraction_processing_identity TEXT,
    artifact_bundle_identity TEXT,
    provider_document_identity TEXT,
    parser_identity TEXT,
    chunk_materialization_identity TEXT,
    chunk_manifest_digest BLOB CHECK (chunk_manifest_digest IS NULL OR (typeof(chunk_manifest_digest) = 'blob' AND length(chunk_manifest_digest) = 32)),
    rendering_materialization_identity TEXT,
    canonical_provenance_json TEXT CHECK (canonical_provenance_json IS NULL OR json_valid(canonical_provenance_json)),
    extraction_status TEXT NOT NULL DEFAULT 'never'
        CHECK (extraction_status IN ('never', 'current', 'stale', 'failed')),
    target_status TEXT NOT NULL DEFAULT 'available'
        CHECK (target_status IN ('available', 'removed')),
    observed_at_ms INTEGER CHECK (observed_at_ms IS NULL OR (typeof(observed_at_ms) = 'integer' AND observed_at_ms >= 0)),
    UNIQUE (library_type, library_id, parent_key, attachment_key),
    CHECK (
        (observation_source = 'local' AND server_id IS NOT NULL AND length(server_id) > 0)
        OR (observation_source = 'web' AND server_id IS NULL)
        OR observation_source IS NULL
    )
);

CREATE TABLE collection_targets (
    collection_target_id INTEGER PRIMARY KEY,
    target_id INTEGER NOT NULL REFERENCES targets(target_id) ON DELETE RESTRICT,
    logical_collection TEXT NOT NULL CHECK (length(logical_collection) > 0),
    qdrant_collection TEXT NOT NULL CHECK (length(qdrant_collection) > 0),
    desired_generation INTEGER NOT NULL DEFAULT 0 CHECK (typeof(desired_generation) = 'integer' AND desired_generation >= 0),
    applied_generation INTEGER NOT NULL DEFAULT 0 CHECK (typeof(applied_generation) = 'integer' AND applied_generation >= 0),
    active_job_id BLOB REFERENCES sync_jobs(job_id) DEFERRABLE INITIALLY DEFERRED,
    provider_payload_version INTEGER CHECK (provider_payload_version IS NULL OR (typeof(provider_payload_version) = 'integer' AND provider_payload_version >= 0)),
    status TEXT NOT NULL DEFAULT 'current'
        CHECK (status IN ('current', 'stale', 'deleting', 'removed')),
    stale_vectors_json TEXT NOT NULL DEFAULT '[]' CHECK (typeof(stale_vectors_json) = 'text' AND json_valid(stale_vectors_json)),
    stale_indexes_json TEXT NOT NULL DEFAULT '[]' CHECK (typeof(stale_indexes_json) = 'text' AND json_valid(stale_indexes_json)),
    last_success_at_ms INTEGER CHECK (last_success_at_ms IS NULL OR (typeof(last_success_at_ms) = 'integer' AND last_success_at_ms >= 0)),
    UNIQUE (target_id, logical_collection)
);

CREATE TABLE point_memberships (
    collection_target_id INTEGER NOT NULL
        REFERENCES collection_targets(collection_target_id) ON DELETE CASCADE,
    point_uuid BLOB NOT NULL CHECK (typeof(point_uuid) = 'blob' AND length(point_uuid) = 16),
    vector_name TEXT NOT NULL CHECK (length(vector_name) > 0),
    embedding_profile TEXT NOT NULL CHECK (length(embedding_profile) > 0),
    embedding_profile_digest BLOB NOT NULL CHECK (typeof(embedding_profile_digest) = 'blob' AND length(embedding_profile_digest) = 32),
    payload_path TEXT NOT NULL CHECK (length(payload_path) > 0),
    input_digest BLOB NOT NULL CHECK (typeof(input_digest) = 'blob' AND length(input_digest) = 32),
    applied_generation INTEGER NOT NULL CHECK (typeof(applied_generation) = 'integer' AND applied_generation >= 0),
    lifecycle TEXT NOT NULL CHECK (lifecycle IN ('active', 'retired')),
    PRIMARY KEY (collection_target_id, point_uuid, vector_name)
);

CREATE TABLE sync_jobs (
    job_id BLOB NOT NULL PRIMARY KEY CHECK (typeof(job_id) = 'blob' AND length(job_id) = 16),
    collection_target_id INTEGER NOT NULL
        REFERENCES collection_targets(collection_target_id) ON DELETE RESTRICT,
    target_generation INTEGER NOT NULL CHECK (typeof(target_generation) = 'integer' AND target_generation >= 0),
    operation TEXT NOT NULL CHECK (operation IN ('upsert', 'deletion')),
    plan_digest BLOB NOT NULL CHECK (typeof(plan_digest) = 'blob' AND length(plan_digest) = 32),
    snapshot_json TEXT CHECK (snapshot_json IS NULL OR (typeof(snapshot_json) = 'text' AND json_valid(snapshot_json))),
    snapshot_schema_version INTEGER NOT NULL CHECK (snapshot_schema_version = 1),
    state TEXT NOT NULL CHECK (state IN ('pending', 'dispatching', 'retryable', 'applied', 'failed')),
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (typeof(attempt_count) = 'integer' AND attempt_count >= 0),
    last_error_category TEXT CHECK (last_error_category IS NULL OR length(last_error_category) <= 64),
    last_error_message TEXT CHECK (last_error_message IS NULL OR length(last_error_message) <= 512),
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer' AND created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (typeof(updated_at_ms) = 'integer' AND updated_at_ms >= 0),
    UNIQUE (collection_target_id, target_generation),
    CHECK ((state IN ('pending', 'dispatching', 'retryable') AND snapshot_json IS NOT NULL)
        OR (state IN ('applied', 'failed') AND snapshot_json IS NULL))
);

CREATE INDEX sync_jobs_state_created_idx ON sync_jobs(state, created_at_ms);
CREATE INDEX point_memberships_point_idx ON point_memberships(point_uuid);

CREATE TABLE zotero_sync_cursors (
    source_kind TEXT NOT NULL CHECK (source_kind IN ('local', 'web')),
    server_identity TEXT NOT NULL,
    library_type TEXT NOT NULL CHECK (library_type IN ('users', 'groups')),
    library_id INTEGER NOT NULL CHECK (typeof(library_id) = 'integer' AND library_id >= 0),
    object_version INTEGER NOT NULL CHECK (typeof(object_version) = 'integer' AND object_version >= 0),
    last_success_at_ms INTEGER NOT NULL CHECK (typeof(last_success_at_ms) = 'integer' AND last_success_at_ms >= 0),
    PRIMARY KEY (source_kind, server_identity, library_type, library_id),
    CHECK ((source_kind = 'local' AND length(server_identity) > 0 AND server_identity <> 'web')
        OR (source_kind = 'web' AND server_identity = 'web'))
);

CREATE TABLE collection_schema_state (
    logical_collection TEXT PRIMARY KEY CHECK (length(logical_collection) > 0),
    desired_generation INTEGER NOT NULL DEFAULT 0 CHECK (typeof(desired_generation) = 'integer' AND desired_generation >= 0),
    desired_digest BLOB CHECK (desired_digest IS NULL OR (typeof(desired_digest) = 'blob' AND length(desired_digest) = 32)),
    desired_snapshot_json TEXT CHECK (desired_snapshot_json IS NULL OR (typeof(desired_snapshot_json) = 'text' AND json_valid(desired_snapshot_json))),
    applied_generation INTEGER NOT NULL DEFAULT 0 CHECK (typeof(applied_generation) = 'integer' AND applied_generation >= 0),
    applied_digest BLOB CHECK (applied_digest IS NULL OR (typeof(applied_digest) = 'blob' AND length(applied_digest) = 32)),
    applied_snapshot_json TEXT CHECK (applied_snapshot_json IS NULL OR (typeof(applied_snapshot_json) = 'text' AND json_valid(applied_snapshot_json))),
    active_generation INTEGER CHECK (active_generation IS NULL OR (typeof(active_generation) = 'integer' AND active_generation >= 0)),
    state TEXT NOT NULL DEFAULT 'applied'
        CHECK (state IN ('pending', 'reconciling', 'retryable', 'applied', 'failed')),
    last_error_category TEXT CHECK (last_error_category IS NULL OR length(last_error_category) <= 64),
    last_error_message TEXT CHECK (last_error_message IS NULL OR length(last_error_message) <= 512),
    updated_at_ms INTEGER NOT NULL CHECK (typeof(updated_at_ms) = 'integer' AND updated_at_ms >= 0),
    CHECK ((desired_generation = 0 AND desired_digest IS NULL AND desired_snapshot_json IS NULL)
        OR (desired_generation > 0 AND desired_digest IS NOT NULL AND desired_snapshot_json IS NOT NULL)),
    CHECK ((applied_generation = 0 AND applied_digest IS NULL AND applied_snapshot_json IS NULL)
        OR (applied_generation > 0 AND applied_digest IS NOT NULL AND applied_snapshot_json IS NOT NULL))
);

PRAGMA application_id = 1515012944;
