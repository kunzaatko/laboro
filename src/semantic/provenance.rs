//! Provenance contracts for invalidation and synchronization.
//!
//! This module owns the nested provenance model required by
//! `provenance-invalidation-model`/spec.md and `ocr-chunking-abstractions`/
//! spec.md: a canonical provenance contract that serves *only* invalidation,
//! cache-reuse, and synchronization decisions — it is not the primary carrier
//! of artifact-bundle references, chunk-location values, or full Zotero
//! metadata.
//!
//! ## Typed provider-local and concrete persisted forms
//!
//! Provider-local processing uses [`ChunkProvenance<T>`], a generic composition
//! where `T: ProviderProvenance` supplies the common provider-independent
//! behavior. This generic form is **limited to statically typed provider
//! paths** — it is never used at a durable boundary where `T` would be unknown
//! at deserialization.
//!
//! For orchestrator-owned persisted invalidation state, the provider converts
//! its `T` into the concrete, explicitly tagged [`PersistedProviderProvenance`]
//! union. That union is deliberately **closed** for built-in providers: adding
//! a provider requires an explicit variant and serialization tests. It is not a
//! Qdrant payload contract: payload parts project independently owned JSON facts,
//! and retrieval does not deserialize those facts through this union.
//!
//! ## Isolation note
//!
//! [`PersistedProviderProvenance`] is the single convergence point that must
//! name every built-in provider's provenance type, so it references
//! `crate::semantic::extraction::mineru::MineruProvenance`. This is the
//! deliberate, documented exception to "shared modules must not depend on
//! provider types": the union is closed and exists precisely to enumerate the
//! built-in providers.

use crate::semantic::extraction::mineru::MineruProvenance;

/// Which source tier produced the indexed content.
///
/// Identifies the *semantic origin* of a record (rich provider extraction,
/// Zotero full text, or metadata-only fallback) distinct from the provider
/// runtime mode (`provenance-invalidation-model` spec: "source tier SHALL
/// identify whether indexed content came from rich provider extraction, Zotero
/// full text, or metadata-only fallback").
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceTier {
    /// Rich document-extraction provider (e.g. MinerU) output.
    RichProvider,
    /// Raw Zotero full text (no provider layout).
    ZoteroFullText,
    /// Metadata-only fallback (no extracted content).
    MetadataOnly,
}

/// Which Zotero item/attachment/version (or equivalent source identity) a
/// semantic record depends on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ContentProvenance {
    /// The Zotero item key this record derives from.
    pub(crate) item_key: String,
    /// The attachment key, when content came from an attachment.
    pub(crate) attachment_key: Option<String>,
    /// The relevant Zotero source version (for invalidation comparison).
    pub(crate) source_version: Option<i64>,
    /// The source tier (rich provider / Zotero full text / metadata-only) this
    /// record's content came from.
    pub(crate) source_tier: SourceTier,
}

/// Which provider + processing identity + parser schema produced the source
/// document. The provider runtime mode (managed `uvx` vs external HTTP) is
/// deliberately NOT a provenance dimension: an equivalent pinned provider run
/// served by either mode must remain eligible for equivalent reuse
/// (`provenance-invalidation-model` spec: "runtime mode ... SHALL NOT change
/// semantic provenance when the extraction-processing identity is equivalent").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtractionProvenance {
    /// Provider kind discriminator (e.g. `"mineru"`).
    pub(crate) provider_kind: String,
    /// Provider/processing identity (pinned provider version, options).
    pub(crate) processing_identity: String,
    /// Parser/projection schema version that produced the provider document.
    pub(crate) parser_schema: String,
}

/// Common provider-independent provenance behavior and serialization contract.
///
/// Implemented by each built-in provider's local provenance type so that
/// generic invalidation logic can obtain the concrete persisted representation
/// without interpreting provider-specific fields. This generic composition
/// (`ChunkProvenance<T>`) is limited to statically typed provider paths.
///
/// The provider discriminator is not an additional method here: it is expressed
/// by the concrete [`PersistedProviderProvenance`] variant returned from
/// [`ProviderProvenance::persisted`] and by `ExtractionProvenance.provider_kind`.
pub(crate) trait ProviderProvenance:
    std::fmt::Debug + Clone + PartialEq + serde::Serialize + serde::de::DeserializeOwned + Send + Sync
{
    /// Convert this provider-local provenance into the one concrete closed
    /// persisted union, used at all durable boundaries.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    fn persisted(&self) -> PersistedProviderProvenance;
}

/// Generic provider-local provenance composition (`T` is the provider's local
/// provenance type). Only valid within a statically typed provider path; it is
/// converted to [`PersistedProviderProvenance`] before any durable boundary.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct ChunkProvenance<T: ProviderProvenance> {
    /// Source-content provenance (which Zotero identity this depends on).
    pub(crate) content: ContentProvenance,
    /// Extraction-processing provenance.
    pub(crate) extraction: ExtractionProvenance,
    /// Provider-local provenance facts.
    pub(crate) provider: T,
}

impl<'de, T> serde::Deserialize<'de> for ChunkProvenance<T>
where
    T: ProviderProvenance,
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Deserialize implemented manually: the `ProviderProvenance` supertrait
        // provides `T: DeserializeOwned`, which serde's derive cannot resolve
        // transitively for the generic struct's `Deserialize<'de>` impl. Simple
        // three-field struct keeps the manual impl trivial.
        #[derive(serde::Deserialize)]
        struct Raw<T> {
            content: ContentProvenance,
            extraction: ExtractionProvenance,
            provider: T,
        }
        let raw = Raw::<T>::deserialize(deserializer)?;
        Ok(Self {
            content: raw.content,
            extraction: raw.extraction,
            provider: raw.provider,
        })
    }
}

impl<T: ProviderProvenance> ChunkProvenance<T> {
    /// Convert this provider-local provenance into the closed persisted union,
    /// producing the concrete canonical provenance used by the SQLite ledger
    /// (Qdrant payloads carry provider-projected JSON facts instead — see
    /// `zotero-payload`/`chunk` payload parts).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn into_persisted(self) -> CanonicalProvenance {
        CanonicalProvenance {
            content: self.content,
            extraction: self.extraction,
            provider: self.provider.persisted(),
        }
    }
}

/// The one concrete, closed, explicitly tagged provider-provenance union.
///
/// This is what the SQLite ledger persists and deserializes. It is
/// deliberately closed — adding a provider requires an explicit new variant
/// here plus serialization tests. Deserializing an unknown provider tag fails
/// explicitly (no silent fallthrough, no untagged decoding).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub(crate) enum PersistedProviderProvenance {
    /// MinerU provider-local provenance.
    Mineru(MineruProvenance),
    /// Text-only (Zotero full-text) provider-local provenance.
    TextOnly(crate::semantic::extraction::text_only::TextOnlyProvenance),
}

/// The canonical nested provenance contract shared by the SQLite ledger.
///
/// Concrete (not a trait) because it is the persisted data contract; it nests
/// shared content provenance, extraction provenance, and the closed provider-
/// provenance union (see `design.md` "Use one canonical provenance model").
/// Qdrant payloads do NOT serialize this type: providers project only
/// agent-useful facts into their flat `chunk` payload parts
/// (`provenance-invalidation-model`: typed local/ledger forms persist, the
/// payload carries projected JSON).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CanonicalProvenance {
    /// Which Zotero source identity this record depends on.
    pub(crate) content: ContentProvenance,
    /// Which provider processing produced the source document.
    pub(crate) extraction: ExtractionProvenance,
    /// Closed, tagged provider-specific provenance.
    pub(crate) provider: PersistedProviderProvenance,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::mineru::MineruProvenance;

    fn content() -> ContentProvenance {
        ContentProvenance {
            item_key: "ABC123".to_string(),
            attachment_key: Some("ATT1".to_string()),
            source_version: Some(42),
            source_tier: SourceTier::RichProvider,
        }
    }

    fn extraction() -> ExtractionProvenance {
        ExtractionProvenance {
            provider_kind: "mineru".to_string(),
            processing_identity: "mineru@2.6.0/rev=1".to_string(),
            parser_schema: "content_list_v2/1".to_string(),
        }
    }

    #[test]
    fn source_tier_roundtrips_all_tiers() {
        // Source tier is part of the canonical provenance contract and must be
        // serializable/deserializable for every tier (provenance spec).
        for tier in [SourceTier::RichProvider, SourceTier::ZoteroFullText, SourceTier::MetadataOnly] {
            let cp = ContentProvenance {
                item_key: "I".to_string(),
                attachment_key: None,
                source_version: None,
                source_tier: tier,
            };
            let json = serde_json::to_string(&cp).unwrap();
            let back: ContentProvenance = serde_json::from_str(&json).unwrap();
            assert_eq!(back.source_tier, tier);
        }
    }

    #[test]
    fn content_provenance_roundtrips() {
        let cp = content();
        let json = serde_json::to_string(&cp).unwrap();
        let back: ContentProvenance = serde_json::from_str(&json).unwrap();
        assert_eq!(cp, back);
    }

    #[test]
    fn extraction_provenance_excludes_runtime_mode() {
        // Runtime mode is not a provenance dimension; only semantic processing
        // identity and parser schema are recorded.
        let ep = extraction();
        let json = serde_json::to_value(&ep).unwrap();
        let obj = json.as_object().unwrap();
        assert!(!obj.contains_key("runtime_mode"), "runtime mode must not be a provenance dimension");
    }

    #[test]
    fn chunk_provenance_local_composition_roundtrips() {
        // Task 4.4a: ChunkProvenance<T> is the typed provider-local composition
        // and is fully serializable (used only within statically typed provider
        // paths).
        let local = ChunkProvenance {
            content: content(),
            extraction: extraction(),
            provider: MineruProvenance {
                kind: Some("v2".to_string()),
            },
        };
        let json = serde_json::to_string(&local).unwrap();
        let back: ChunkProvenance<MineruProvenance> = serde_json::from_str(&json).unwrap();
        assert_eq!(local, back);
    }

    #[test]
    fn chunk_provenance_converts_to_closed_persisted_union() {
        // Materialization converts provider-local composition into the closed
        // tagged union.
        let local = ChunkProvenance {
            content: content(),
            extraction: extraction(),
            provider: MineruProvenance {
                kind: None,
            },
        };
        let canonical = local.into_persisted();
        assert_eq!(canonical.content, content());
        assert_eq!(
            canonical.provider,
            PersistedProviderProvenance::Mineru(MineruProvenance {
                kind: None
            })
        );
    }

    #[test]
    fn persisted_provenance_union_roundtrips_with_tag() {
        // Task 4.4a: the ONE concrete tagged persisted union round-trips with an
        // explicit provider discriminator.
        let canonical = CanonicalProvenance {
            content: content(),
            extraction: extraction(),
            provider: PersistedProviderProvenance::Mineru(MineruProvenance {
                kind: Some("v2".to_string()),
            }),
        };
        let json = serde_json::to_value(&canonical).unwrap();
        let obj = json.as_object().unwrap();
        let provider = obj.get("provider").unwrap().as_object().unwrap();
        assert_eq!(provider.get("provider").unwrap(), "mineru", "union must carry explicit provider tag");

        let back: CanonicalProvenance = serde_json::from_value(json).unwrap();
        assert_eq!(back, canonical);
    }

    #[test]
    fn unknown_provider_tag_is_rejected() {
        // Task 4.4a: deserializing an unknown provider tag fails explicitly
        // (closed union, no silent fallthrough / no untagged decoding).
        let raw = serde_json::json!({
            "provider": "docling",
            "layout": null,
        });
        let res: Result<PersistedProviderProvenance, _> = serde_json::from_value(raw);
        assert!(res.is_err(), "unknown provider tag in closed union must fail");
    }
}
