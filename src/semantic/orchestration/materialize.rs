//! Pure provider materialization and selected-input comparison. This code never
//! opens a ledger, resolves credentials, or invokes an embedding/vector client.

use super::*;
use crate::semantic::Chunker;
use crate::semantic::extraction::mineru::{
    MineruChunkMaterialization, MineruChunker, MineruDocument, MineruProvenance, materialize_mineru_chunks,
};
use crate::semantic::planning::{DesiredPoint, DesiredVectorMembership};
use crate::semantic::provenance::{
    CanonicalProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, SourceTier,
};
use crate::semantic::state::{MembershipLifecycle, PointMembershipRecord};

pub(super) struct Summary {
    pub(super) chunk_count: usize,
    pub(super) chunker_identity: String,
    pub(super) desired_point_count: usize,
    pub(super) vectors: Vec<VectorWork>,
}

pub(super) struct Materialized {
    pub(super) chunk_count: usize,
    pub(super) chunker_identity: String,
    pub(super) points: Vec<DesiredPoint>,
}

pub(super) fn provenance(
    parent: &ResolvedParentItem,
    metadata: &ResolvedAttachmentMetadata,
    processing: &str,
) -> CanonicalProvenance {
    CanonicalProvenance {
        content: ContentProvenance {
            item_key: parent.key.clone(),
            attachment_key: Some(metadata.key.clone()),
            source_version: Some(metadata.version.0),
            source_tier: SourceTier::RichProvider,
        },
        // FIX: This needs to be supplied by the actual parts that produce the provenance. It should
        // be a trait bounded type instead. Perhaps even the above provenance should be abstracted and general. <04-11-2026>
        extraction: ExtractionProvenance {
            provider_kind: "mineru".into(),
            processing_identity: processing.into(),
            parser_schema: MINERU_PARSER_SCHEMA_ID.into(),
        },
        provider: PersistedProviderProvenance::Mineru(MineruProvenance {
            kind: None,
        }),
    }
}

// FIX: The chunker has to be abstracted and the contracts respected <04-11-2026>
pub(super) fn points(
    bundle: &dyn ProviderArtifactBundle,
    parent: &ResolvedParentItem,
    metadata: &ResolvedAttachmentMetadata,
    document_id: &str,
    processing: &str,
    vectors: &BTreeMap<String, VectorInput>,
    prior: &[PointMembershipRecord],
) -> Result<Materialized, IndexError> {
    let document = MineruDocument::from_bundle(document_id, bundle)?;
    let provenance = provenance(parent, metadata, processing);
    // The V1 native chunker has no user-configurable policy knobs.
    let chunker = MineruChunker::new(provenance.content, provenance.extraction, "{}");
    let chunks = chunker.chunk(&document);
    let chunker_identity = chunker.identity();
    let identity = format!("{}@{}:{}", chunker_identity.id, chunker_identity.version, chunker_identity.config_hash);
    let context = MineruChunkMaterialization {
        library: metadata.freshness.library,
        parent_key: &parent.key,
        attachment_key: &metadata.key,
        freshness: metadata.freshness.clone(),
        extraction_identity: processing,
        provider_document_id: document_id,
        chunker_identity: &chunker_identity,
    };
    let chunk_parts = materialize_mineru_chunks(&chunks, &context)?;
    let parent_part = parent.payload_part()?;
    let attachment_part = metadata.payload_part()?;
    let mut desired = Vec::new();
    for (inputs, chunk_part) in chunk_parts {
        let payload = compose_payload(&[parent_part.clone(), attachment_part.clone(), chunk_part])?;
        let mut selected = Vec::new();
        for (name, vector) in vectors {
            match string_at(&payload, &vector.path) {
                Some(input) => selected.push(DesiredVectorMembership {
                    name: name.clone(),
                    embedding_profile: vector.profile.clone(),
                    embedding_profile_digest: vector.profile_digest,
                    payload_path: vector.path.clone(),
                    input: input.into(),
                    input_digest: Sha256::digest(input.as_bytes()).into(),
                }),
                None if vector.required => {
                    return Err(IndexError::Configuration(format!(
                        "required vector input {} is absent or not a string",
                        vector.path
                    )));
                }
                None => {}
            }
        }
        // A new payload-only point must not enter the desired set. An existing
        // retired-only point may still receive a payload replacement, but it
        // must not acquire a vector input that was not selected above.
        let point_uuid = inputs.point_uuid().map_err(PlanContractError::from)?;
        let retains_retired_membership = prior
            .iter()
            .any(|member| member.point_uuid == point_uuid && member.lifecycle == MembershipLifecycle::Retired);
        if !selected.is_empty() || retains_retired_membership {
            desired.push(DesiredPoint {
                inputs,
                payload,
                vectors: selected,
            });
        }
    }
    Ok(Materialized {
        chunk_count: chunks.len(),
        chunker_identity: identity,
        points: desired,
    })
}

pub(super) fn summarize(
    bundle: Box<dyn ProviderArtifactBundle>,
    parent: &ResolvedParentItem,
    metadata: &ResolvedAttachmentMetadata,
    document_id: &str,
    processing: &str,
    vectors: &BTreeMap<String, VectorInput>,
    prior: &[PointMembershipRecord],
) -> Result<Summary, IndexError> {
    let materialized = points(bundle.as_ref(), parent, metadata, document_id, processing, vectors, prior)?;
    let mut counts: BTreeMap<(String, u8), usize> = BTreeMap::new();
    let mut desired_pairs = BTreeSet::new();
    for point in &materialized.points {
        let uuid = point.inputs.point_uuid().map_err(PlanContractError::from)?;
        for vector in &point.vectors {
            desired_pairs.insert((uuid, vector.name.clone()));
            let previous = prior.iter().find(|member| member.point_uuid == uuid && member.vector_name == vector.name);
            let action = match previous {
                // FIX: We should instead use the action enum here instead of the integers since the
                // results being numbers has no value or interpretation in later code. <04-11-2026>
                None => 0,
                Some(member)
                    if member.input_digest != vector.input_digest
                        || member.embedding_profile != vector.embedding_profile
                        || member.embedding_profile_digest != vector.embedding_profile_digest =>
                {
                    1
                }
                Some(_) => 3,
            };
            *counts.entry((vector.name.clone(), action)).or_default() += 1;
        }
    }
    for previous in prior.iter().filter(|member| member.lifecycle == MembershipLifecycle::Active) {
        if !desired_pairs.contains(&(previous.point_uuid, previous.vector_name.clone())) {
            *counts.entry((previous.vector_name.clone(), 2)).or_default() += 1;
        }
    }
    let vectors = counts
        .into_iter()
        .map(|((name, action), count)| VectorWork {
            name,
            action: match action {
                0 => VectorAction::Add,
                1 => VectorAction::Update,
                2 => VectorAction::Remove,
                _ => VectorAction::Unchanged,
            },
            count: Some(count),
        })
        .collect();
    Ok(Summary {
        desired_point_count: materialized.points.len(),
        chunk_count: materialized.chunk_count,
        chunker_identity: materialized.chunker_identity,
        vectors,
    })
}

fn string_at<'a>(payload: &'a serde_json::Value, path: &str) -> Option<&'a str> {
    let mut value = payload;
    for segment in path.split('.') {
        value = value.get(segment)?;
    }
    value.as_str()
}
