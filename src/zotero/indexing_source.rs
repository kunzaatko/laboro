//! Curated Zotero indexing-source contracts.
//!
//! This module holds the Zotero-side contracts that semantic orchestration
//! consumes as plain curated values (never generated SDK response types or
//! routing internals):
//!
//! - [`LibraryIdentity`] — the configured library identity in the canonical
//!   `users`/`groups` form used by freshness, cache, and point identity.
//! - [`AttachmentFreshnessIdentity`] — transport-independent attachment file
//!   freshness with the canonical byte encoding fixed by
//!   `zotero-indexing-source-contract` (used verbatim by extraction cache keys
//!   and Qdrant point-identity preimages).
//! - Typed MIME helpers for the curated attachment content type, so target
//!   eligibility is `application/pdf` as a typed MIME media range rather than a
//!   string comparison.
//!
//! Phase 2 extends this module with `ResolvedParentItem`,
//! `ResolvedAttachmentTarget`, and `AttachmentSource`; Phase 1 only fixes the
//! identity/MIME foundation those records will reuse.

// Phase 1 ships the curated indexing-source records (freshness identity,
// typed MIME field) ahead of their Phase 2 consumers (target resolution and
// eligibility); the allowance expires as those consumers land.

use std::fmt;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub(crate) use crate::zotero::payload_fields::{
    AttachmentPayloadFields, CollectionMembership, CuratedCreator, CuratedLink, CuratedTag, ParentPayloadFields,
};

/// Canonical ASCII library-type identity values (`users` or `groups`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryType {
    Users,
    Groups,
}

impl LibraryType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Groups => "groups",
        }
    }
}

impl fmt::Display for LibraryType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The configured Zotero library identity in validated canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct LibraryIdentity {
    pub library_type: LibraryType,
    pub library_id: u64,
}

impl LibraryIdentity {
    /// Builds the identity from an already-validated canonical library type
    /// and non-negative numeric library ID.
    pub const fn new(library_type: LibraryType, library_id: u64) -> Self {
        Self {
            library_type,
            library_id,
        }
    }
}

/// Errors produced while validating or canonically encoding the curated
/// attachment freshness identity.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum FreshnessContractError {
    #[error("attachment key must be exactly eight canonical uppercase ASCII alphanumeric characters: {value:?}")]
    InvalidAttachmentKey {
        value: String,
    },
    #[error("attachment filename must be non-empty and Unicode NFC: {value:?}")]
    InvalidFilename {
        value: String,
    },
    #[error("attachment md5 must be exactly 32 ASCII hexadecimal digits: {value:?}")]
    InvalidMd5 {
        value: String,
    },
    #[error("attachment mtime must be a non-negative decimal millisecond value: {value:?}")]
    InvalidMtime {
        value: String,
    },
    #[error(transparent)]
    CanonicalEncoding(#[from] CanonicalLengthOverflow),
}

/// Transport-independent Zotero attachment file freshness identity.
///
/// Uses configured library identity, attachment key, filename, optional Zotero
/// `md5`, optional `mtime`, and byte length when metadata exposes it, encoding
/// absence explicitly and deterministically. Any change to a present component
/// invalidates extraction reuse. Local/Web source kind and server observations
/// are deliberately excluded (they belong to `ZoteroObservationIdentity`).
///
/// Deserialization goes through the validating constructor, including NFC,
/// canonical key, digest and timestamp validation; it never decodes unchecked
/// fields directly into the domain value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AttachmentFreshnessIdentity {
    pub(crate) library: LibraryIdentity,
    pub(crate) attachment_key: String,
    pub(crate) filename: String,
    /// Decoded MD5 digest, absent when Zotero metadata carries a null/empty value. Serialized as
    /// the canonical lowercase hex string under `md5_hex`.
    #[serde(rename = "md5_hex", serialize_with = "serialize_md5_hex")]
    pub(crate) md5: Option<[u8; 16]>,
    pub(crate) mtime_ms: Option<u64>,
    pub(crate) byte_length: Option<u64>,
}

// FIX: Why is this necessary? Shouldn't we be able to derive the whole deserialize without creating
// this custom implementation? <12-11-2026>
impl<'de> serde::Deserialize<'de> for AttachmentFreshnessIdentity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Snapshot {
            library: LibraryIdentity,
            attachment_key: String,
            filename: String,
            md5_hex: Option<String>,
            mtime_ms: Option<u64>,
            byte_length: Option<u64>,
        }
        let value = <Snapshot as serde::Deserialize>::deserialize(deserializer)?;
        let mtime = value.mtime_ms.map(|value| value.to_string());
        Self::new(
            value.library,
            &value.attachment_key,
            &value.filename,
            value.md5_hex.as_deref(),
            mtime.as_deref(),
            value.byte_length,
        )
        .map_err(serde::de::Error::custom)
    }
}

impl AttachmentFreshnessIdentity {
    /// Builds and validates a freshness identity from metadata strings.
    ///
    /// `md5` accepts the raw Zotero representation (null/empty become absent;
    /// otherwise exactly 32 ASCII hexadecimal digits, canonicalized
    /// lowercase). `mtime_ms` accepts Zotero decimal milliseconds as a string.
    pub(crate) fn new(
        library: LibraryIdentity,
        attachment_key: &str,
        filename: &str,
        md5: Option<&str>,
        mtime_ms: Option<&str>,
        byte_length: Option<u64>,
    ) -> Result<Self, FreshnessContractError> {
        if !is_canonical_attachment_key(attachment_key) {
            return Err(FreshnessContractError::InvalidAttachmentKey {
                value: attachment_key.to_owned(),
            });
        }
        if filename.is_empty() || !filename.chars().eq(filename.nfc()) {
            return Err(FreshnessContractError::InvalidFilename {
                value: filename.to_owned(),
            });
        }
        let md5 = match md5 {
            None | Some("") => None,
            Some(value) => Some(parse_md5(value)?),
        };
        let mtime_ms = match mtime_ms {
            None | Some("") => None,
            Some(value) => {
                let parsed = value.parse::<u64>().map_err(|_| FreshnessContractError::InvalidMtime {
                    value: value.to_owned(),
                })?;
                Some(parsed)
            }
        };
        Ok(Self {
            library,
            attachment_key: attachment_key.to_owned(),
            filename: filename.to_owned(),
            md5,
            mtime_ms,
            byte_length,
        })
    }

    /// Encodes the canonical freshness byte sequence fixed by
    /// `zotero-indexing-source-contract`:
    ///
    /// | Field | Bytes |
    /// |---|---|
    /// | library type | `users`/`groups` ASCII, u32 big-endian length prefix |
    /// | library ID | u64 big-endian |
    /// | attachment key | 8 canonical uppercase ASCII bytes, u32 BE length prefix |
    /// | filename | NFC UTF-8, u32 BE length prefix |
    /// | `md5` | presence byte then decoded 16 bytes |
    /// | `mtime` | presence byte then u64 big-endian milliseconds |
    /// | byte length | presence byte then u64 big-endian |
    ///
    /// Absent optional values encode a zero presence byte; invalid present
    /// values never reach this point because construction validates them.
    /// The only failure is a field exceeding a `u32` length prefix, which is
    /// checked, never saturated.
    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, FreshnessContractError> {
        let mut out = Vec::new();
        encode_length_prefixed_ascii(&mut out, "library type", self.library.library_type.as_str())?;
        out.extend_from_slice(&self.library.library_id.to_be_bytes());
        encode_length_prefixed_ascii(&mut out, "attachment key", &self.attachment_key)?;
        encode_length_prefixed_ascii(&mut out, "filename", &self.filename)?;
        match &self.md5 {
            None => out.push(0u8),
            Some(digest) => {
                out.push(1u8);
                out.extend_from_slice(digest);
            }
        }
        match self.mtime_ms {
            None => out.push(0u8),
            Some(value) => {
                out.push(1u8);
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        match self.byte_length {
            None => out.push(0u8),
            Some(value) => {
                out.push(1u8);
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        Ok(out)
    }
}

/// Returns true when `value` is exactly eight canonical uppercase ASCII
/// alphanumeric characters (the Zotero persisted item-key shape).
pub(crate) fn is_canonical_attachment_key(value: &str) -> bool {
    value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// A curated Zotero-domain view of declared attachment media-type metadata:
/// the raw `contentType` string as Zotero exposes it plus the decoded typed
/// [`mime::Mime`] field. `application/pdf` metadata drives target eligibility
/// while MinerU parsing remains the sole content-validity boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachmentMediaType {
    pub(crate) declared: Option<String>,
    pub(crate) typed: Option<mime::Mime>,
}

impl AttachmentMediaType {
    /// Builds the curated field from the declared Zotero `contentType` string.
    /// Unrecognized/absent declarations decode to absent typed values (never
    /// errors — eligibility treats them as incompatible, not invalid input).
    pub(crate) fn from_declared(declared: Option<&str>) -> Self {
        Self {
            declared: declared.map(str::to_owned),
            typed: typed_attachment_mime(declared),
        }
    }

    /// `application/pdf` metadata marks the attachment eligible as an
    /// MinerU extraction target.
    pub(crate) fn is_pdf_extraction_target(&self) -> bool {
        self.typed.as_ref().map(is_pdf_extraction_target).unwrap_or(false)
    }
}

/// Parses a Zotero `md5` metadata string (null/empty input is normalized to absent by the caller):
/// exactly 32 ASCII hexadecimal digits in either case.
fn parse_md5(value: &str) -> Result<[u8; 16], FreshnessContractError> {
    let mut digest = [0u8; 16];
    hex::decode_to_slice(value, &mut digest).map_err(|_| FreshnessContractError::InvalidMd5 {
        value: value.to_owned(),
    })?;
    Ok(digest)
}

/// Serializes the digest as canonical lowercase hex (`null` when absent), the persisted layout.
fn serialize_md5_hex<S: serde::Serializer>(md5: &Option<[u8; 16]>, serializer: S) -> Result<S::Ok, S::Error> {
    match md5 {
        Some(digest) => serializer.serialize_str(&hex::encode(digest)),
        None => serializer.serialize_none(),
    }
}

/// Appends one `u32 big-endian length prefix + raw bytes` pair to a canonical
/// contract preimage. This primitive is shared by the freshness and point
/// identity contracts, which must produce identical byte shapes. The prefix
/// is checked, never saturating; an oversized field is a contract encoding
/// error.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("canonical field {field:?} exceeds the u32 length prefix")]
pub(crate) struct CanonicalLengthOverflow {
    pub(crate) field: &'static str,
}

pub(crate) fn encode_length_prefixed_ascii(
    out: &mut Vec<u8>,
    field: &'static str,
    value: &str,
) -> Result<(), CanonicalLengthOverflow> {
    encode_length_prefixed_bytes(out, field, value.as_bytes())
}

pub(crate) fn encode_length_prefixed_bytes(
    out: &mut Vec<u8>,
    field: &'static str,
    bytes: &[u8],
) -> Result<(), CanonicalLengthOverflow> {
    let len = u32::try_from(bytes.len()).map_err(|_| CanonicalLengthOverflow {
        field,
    })?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

/// Parses a curated Zotero attachment `contentType` metadata string into a
/// typed MIME media range.
///
/// Zotero reports content types as RFC-compliant type/subtype pairs (`mime`
/// crate parsing handles parameters such as `; charset=utf-8`). Unparseable or
/// empty declarations yield `None` so callers can classify the target as
/// incompatible rather than treating it as a PDF.
pub(crate) fn typed_attachment_mime(content_type: Option<&str>) -> Option<mime::Mime> {
    let raw = content_type.map(str::trim).filter(|value| !value.is_empty())?;
    raw.parse::<mime::Mime>().ok()
}

/// Returns true only for the typed `application/pdf` media range, the sole V1
/// extraction target eligibility rule. Filename extension heuristics are
/// presentation/write-path concerns and never determine extraction target
/// eligibility; MinerU parsing remains the content-validity boundary.
pub(crate) fn is_pdf_extraction_target(mime: &mime::Mime) -> bool {
    mime == &mime::APPLICATION_PDF
}

// --- Phase 2: item selectors, curated indexing-source records, observations,
// --- and structured source outcomes (`zotero-indexing-source-contract`).

/// The exact normalized form of an `--item` selector title.
///
/// Constructed only through [`TitleSelector::normalize`], which applies the
/// contract's normalization pipeline: Unicode NFC, trim of leading/trailing
/// Unicode `White_Space`, collapse of each interior `White_Space` run to one
/// ASCII space, and Unicode default case folding. Punctuation and accents are
/// preserved. Input is a `&str`, so it is structurally valid Unicode; bytes
/// that cannot decode to UTF-8 fail at the decode boundary before reaching
/// this constructor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TitleSelector {
    pub(crate) normalized: String,
}

impl TitleSelector {
    /// Normalizes an item-selector title into its exact comparison form.
    ///
    /// The stored payload title is never rewritten: comparison uses the
    /// normalized value while display and payload values keep the
    /// API-provided casing.
    pub(crate) fn normalize(input: &str) -> Self {
        use unicode_casefold::UnicodeCaseFold;
        use unicode_normalization::UnicodeNormalization;

        let nfc: String = input.nfc().collect();
        let trimmed = nfc.trim();
        let mut normalized = String::with_capacity(trimmed.len());
        let mut in_whitespace_run = false;
        for ch in trimmed.chars() {
            if ch.is_whitespace() {
                in_whitespace_run = true;
                continue;
            }
            if in_whitespace_run {
                normalized.push(' ');
                in_whitespace_run = false;
            }
            normalized.push(ch);
        }
        Self {
            normalized: normalized.case_fold().collect(),
        }
    }

    /// Compares a Zotero item title against this selector's normalized form.
    pub(crate) fn matches(&self, stored_title: &str) -> bool {
        *self == Self::normalize(stored_title)
    }
}

/// A brief disambiguator for an ambiguous title match (`zotero-indexing-
/// source-contract`): reported with the item key, title, item type, creators,
/// and date/year, never selecting the first API result silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TitleDisambiguator {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) item_type: String,
    pub(crate) creators: String,
    pub(crate) date: String,
}

impl std::fmt::Display for TitleDisambiguator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}] {:?} by {} ({})", self.key, self.item_type, self.title, self.creators, self.date)
    }
}

/// An `--item` selector: a canonical item key (direct lookup) or an exact
/// normalized title (searched resolution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ItemSelector {
    /// A syntactically valid Zotero item-key candidate; resolved by direct
    /// lookup without search.
    Key(String),
    /// A title resolved by exact normalized comparison over search results.
    ExactTitle(TitleSelector),
}

impl ItemSelector {
    /// Classifies a raw CLI selector value: an eight-character canonical item
    /// key candidate takes the direct-lookup path; everything else takes the
    /// exact normalized title path.
    pub(crate) fn parse(value: &str) -> Self {
        if is_canonical_attachment_key(value) {
            Self::Key(value.to_owned())
        } else {
            Self::ExactTitle(TitleSelector::normalize(value))
        }
    }
}

/// The read transport that produced one observation (`zotero` local API or
/// the authenticated web API). Observation/cursor identity uses this, while
/// extraction cache and point identities deliberately do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObservationSource {
    Local,
    Web,
}

/// The `Zotero-Server-ID` of the local Zotero instance that produced an
/// observation. Web reads carry no server identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServerId(pub(crate) String);

impl std::fmt::Display for ServerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A Zotero object (item or collection) version as reported by the API.
/// Object versions are distinct from library versions (the
/// `Last-Modified-Version` of multi-object reads, used as a library
/// cursor); only the latter stays a plain `i64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ObjectVersion(pub(crate) i64);

impl std::fmt::Display for ObjectVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Transport-specific observation identity retained for source cursors and
/// metadata-refresh decisions only.
///
/// Local object versions are per-Zotero-instance and are only meaningful
/// alongside the `Zotero-Server-ID` that produced them; web object versions
/// are library-scoped. The two partitions are never compared, and none of
/// these values enters extraction cache identity or Qdrant point UUIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ZoteroObservationIdentity {
    pub(crate) source: ObservationSource,
    pub(crate) object_version: Option<ObjectVersion>,
    /// The `Zotero-Server-ID` of the local instance that produced the
    /// observation. Present only for `ObservationSource::Local`.
    pub(crate) server_id: Option<ServerId>,
}

impl ZoteroObservationIdentity {
    /// Builds the observation identity, enforcing the partition invariant
    /// that only local observations carry a server identity.
    pub(crate) fn new(
        source: ObservationSource,
        object_version: Option<ObjectVersion>,
        server_id: Option<ServerId>,
    ) -> Self {
        Self {
            source,
            object_version,
            server_id: if source == ObservationSource::Local {
                server_id
            } else {
                None
            },
        }
    }
}

/// Typed outcome of resolving an attachment source.
///
/// Timeouts, connection failures, rate limits, server errors, authorization
/// failures, missing local files, and an isolated item/file `404` classify as
/// retryable or missing-byte states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceOutcome {
    /// A transient failure (transport, rate limit, server error) that a
    /// later retry may resolve.
    RetryablyUnavailable {
        reason: String,
    },
    /// The transport is not configured (e.g. no web API key) for this read.
    NotConfigured,
    /// Metadata exists but the file bytes could not be resolved.
    MissingBytes {
        reason: String,
    },
    /// The item is not an extraction target (not a PDF attachment of the
    /// parent, or trashed).
    IncompatibleAttachment {
        reason: String,
    },
}

/// One readable collection membership: the collection's display name and its
/// full human-readable hierarchical path (root-to-leaf names joined with
/// `" / "`). Used for curated payload membership metadata; internal
/// collection keys remain resolver/ledger values.
impl CollectionMembership {
    pub(crate) fn new(name: String, path: String) -> Self {
        Self {
            name,
            path,
        }
    }
}

/// One resolved parent item: stable identity plus its curated payload field
/// set. Local numeric database IDs never cross this boundary; item keys are
/// the persisted identity.
///
/// The optional `selected_attachment_key` records an attachment-first
/// observation: the resolved parent was reached through an attachment whose
/// `parentItem` named it, so later attachment resolution pins exactly that
/// child instead of an arbitrary compatible sibling. The value is resolver
/// metadata for planning; it never enters any payload or point identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedParentItem {
    pub(crate) key: String,
    pub(crate) version: ObjectVersion,
    pub(crate) observation: ZoteroObservationIdentity,
    pub(crate) payload: ParentPayloadFields,
    /// The attachment key that referred to this parent during an
    /// attachment-first resolution, when one did.
    pub(crate) selected_attachment_key: Option<String>,
}

impl ResolvedParentItem {
    pub(crate) fn new(
        key: String,
        version: ObjectVersion,
        observation: ZoteroObservationIdentity,
        payload: ParentPayloadFields,
        selected_attachment_key: Option<String>,
    ) -> Self {
        Self {
            key,
            version,
            observation,
            payload,
            selected_attachment_key,
        }
    }
}

/// How the resolved attachment's bytes are obtained at execution time
/// (`zotero-indexing-source-contract`).
///
/// `LocalStored` names an already validated local filesystem path (an
/// imported file in Zotero-managed storage, or the user's own linked file —
/// linked files are never described as Zotero-managed downloads).
/// `WebBinary` defers byte retrieval to execution, which streams the SDK
/// binary response into the extraction workspace's private temporary file.
/// URL-only attachments never trigger arbitrary URL download in V1.
///
/// Temporary materialization paths never enter freshness, cache, provenance,
/// or point identities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttachmentSource {
    /// A validated local path; execution stages a private copy into the
    /// extraction workspace before invoking the extractor.
    LocalStored {
        path: std::path::PathBuf,
    },
    /// Web storage bytes, materialized into a private temporary file only
    /// during execution; planning and dry-run never download them.
    WebBinary {
        filename: Option<String>,
        content_type: Option<String>,
        byte_length: Option<u64>,
    },
}

impl AttachmentSource {}

/// A metadata-only observation of one attachment under a verified parent.
///
/// This deliberately carries no local path or byte stream: the semantic
/// planner can compare freshness and reuse cached extraction before asking the
/// source to resolve bytes for an actual cache miss or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAttachmentMetadata {
    pub(crate) key: String,
    pub(crate) parent_key: String,
    pub(crate) version: ObjectVersion,
    pub(crate) observation: ZoteroObservationIdentity,
    pub(crate) freshness: AttachmentFreshnessIdentity,
    pub(crate) payload: AttachmentPayloadFields,
}

impl ResolvedAttachmentMetadata {
    // TODO: The method should use return types of the caller supplied parameter "fetchers" so that
    // there doesn't need to be double deconstruction and construction. <05-11-2026>
    /// Validates the freshness identity (key, NFC filename, md5, mtime) while retaining only the
    /// fields needed for cache planning and later byte resolution. `key`, `parent_key` and
    /// `version` come from the same source item as `payload`; the adapter, not this constructor,
    /// guarantees they agree.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        library: LibraryIdentity,
        key: String,
        parent_key: String,
        version: ObjectVersion,
        observation: ZoteroObservationIdentity,
        payload: AttachmentPayloadFields,
        md5: Option<&str>,
        mtime_ms: Option<&str>,
        byte_length: Option<u64>,
    ) -> Result<Self, FreshnessContractError> {
        let filename = payload.filename.as_deref().unwrap_or("");
        let freshness = AttachmentFreshnessIdentity::new(library, &key, filename, md5, mtime_ms, byte_length)?;
        Ok(Self {
            key,
            parent_key,
            version,
            observation,
            freshness,
            payload,
        })
    }
}

/// One resolved attachment target: validated parent relationship, freshness
/// metadata, and the resolved byte source. `parent_key` is verified against
/// the attachment's own `parentItem`; a count or navigation link never
/// substitutes for that relationship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAttachmentTarget {
    pub(crate) key: String,
    pub(crate) parent_key: String,
    pub(crate) version: ObjectVersion,
    pub(crate) observation: ZoteroObservationIdentity,
    pub(crate) media: AttachmentMediaType,
    pub(crate) filename: Option<String>,
    pub(crate) payload: AttachmentPayloadFields,
    pub(crate) freshness: AttachmentFreshnessIdentity,
    pub(crate) link_mode: Option<String>,
    pub(crate) source: AttachmentSource,
}

impl ResolvedAttachmentTarget {
    /// Adds the resolved byte source to a metadata-only observation. Media type, filename and link
    /// mode are derived from the payload, so the target cannot disagree with its metadata.
    pub(crate) fn from_metadata(metadata: &ResolvedAttachmentMetadata, source: AttachmentSource) -> Self {
        Self {
            key: metadata.key.clone(),
            parent_key: metadata.parent_key.clone(),
            version: metadata.version,
            observation: metadata.observation.clone(),
            media: AttachmentMediaType::from_declared(metadata.payload.content_type.as_deref()),
            filename: metadata.payload.filename.clone(),
            payload: metadata.payload.clone(),
            freshness: metadata.freshness.clone(),
            link_mode: metadata.payload.link_mode.clone(),
            source,
        }
    }

    /// Test-only compatibility constructor for older identity-focused tests.
    /// Production adapters use `from_metadata` with the generated complete projection.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        library: LibraryIdentity,
        key: String,
        parent_key: String,
        version: ObjectVersion,
        observation: ZoteroObservationIdentity,
        media: AttachmentMediaType,
        filename: Option<String>,
        md5: Option<String>,
        mtime_ms: Option<String>,
        byte_length: Option<u64>,
        link_mode: Option<String>,
        source: AttachmentSource,
    ) -> Result<Self, FreshnessContractError> {
        let payload = AttachmentPayloadFields {
            key: Some(key.clone()),
            item_type: Some("attachment".into()),
            parent_item: Some(parent_key.clone()),
            link_mode: link_mode.clone(),
            content_type: media.declared.clone(),
            filename: filename.clone(),
            version: u64::try_from(version.0).ok(),
            ..Default::default()
        };
        let metadata = ResolvedAttachmentMetadata::new(
            library,
            key,
            parent_key,
            version,
            observation,
            payload,
            md5.as_deref(),
            mtime_ms.as_deref(),
            byte_length,
        )?;
        Ok(Self::from_metadata(&metadata, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(key: &str, filename: &str) -> AttachmentFreshnessIdentity {
        AttachmentFreshnessIdentity::new(LibraryIdentity::new(LibraryType::Users, 42), key, filename, None, None, None)
            .expect("valid identity fixture")
    }

    #[test]
    fn typed_media_type_field_tracks_declaration_and_eligibility() {
        let pdf = AttachmentMediaType::from_declared(Some("application/pdf"));
        assert_eq!(pdf.declared.as_deref(), Some("application/pdf"));
        assert_eq!(pdf.typed.as_ref(), Some(&mime::APPLICATION_PDF));
        assert!(pdf.is_pdf_extraction_target());

        let unknown = AttachmentMediaType::from_declared(Some("x-not-a-mime"));
        assert_eq!(unknown.declared.as_deref(), Some("x-not-a-mime"));
        assert_eq!(unknown.typed, None);
        assert!(!unknown.is_pdf_extraction_target());

        let html = AttachmentMediaType::from_declared(Some("text/html"));
        assert!(html.typed.is_some());
        assert!(!html.is_pdf_extraction_target());

        assert!(!AttachmentMediaType::from_declared(None).is_pdf_extraction_target());
        assert_eq!(AttachmentMediaType::from_declared(None).declared, None);
    }

    #[test]
    fn resolved_attachment_target_validates_and_binds_freshness() {
        let library = LibraryIdentity::new(LibraryType::Users, 42);
        let observation = ZoteroObservationIdentity::new(
            ObservationSource::Local,
            Some(ObjectVersion(7)),
            Some(ServerId("server-1".into())),
        );
        let target = ResolvedAttachmentTarget::new(
            library,
            "ATTACH34".to_owned(),
            "PARENTAB".to_owned(),
            ObjectVersion(7),
            observation.clone(),
            AttachmentMediaType::from_declared(Some("application/pdf")),
            Some("Paper.pdf".to_owned()),
            Some("a1b2c3d4e5f60718293a4b5c6d7e8f90".to_owned()),
            Some("1699999999999".to_owned()),
            Some(2048),
            Some("imported_file".to_owned()),
            AttachmentSource::LocalStored {
                path: std::path::PathBuf::from("/tmp/irrelevant"),
            },
        )
        .expect("valid target");
        assert_eq!(target.key, "ATTACH34");
        assert_eq!(target.parent_key, "PARENTAB");
        assert_eq!(target.freshness.filename, "Paper.pdf");
        assert_eq!(target.freshness.md5.map(hex::encode).as_deref(), Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
        assert_eq!(target.observation.server_id, Some(ServerId("server-1".to_owned())));

        // A non-NFC filename fails source validation.
        let non_nfc = "\u{0065}\u{0301}cole.pdf";
        let error = ResolvedAttachmentTarget::new(
            library,
            "ATTACH34".to_owned(),
            "PARENTAB".to_owned(),
            ObjectVersion(7),
            observation,
            AttachmentMediaType::from_declared(Some("application/pdf")),
            Some(non_nfc.to_owned()),
            None,
            None,
            None,
            None,
            AttachmentSource::WebBinary {
                filename: None,
                content_type: None,
                byte_length: None,
            },
        )
        .expect_err("non-NFC filename must fail");
        assert!(matches!(error, FreshnessContractError::InvalidFilename { .. }));
    }

    #[test]
    fn observation_identity_keeps_server_id_local_only() {
        let local = ZoteroObservationIdentity::new(
            ObservationSource::Local,
            Some(ObjectVersion(5)),
            Some(ServerId("server-1".to_owned())),
        );
        assert_eq!(local.server_id, Some(ServerId("server-1".to_owned())));
        let web = ZoteroObservationIdentity::new(
            ObservationSource::Web,
            Some(ObjectVersion(5)),
            Some(ServerId("server-1".to_owned())),
        );
        assert_eq!(web.server_id, None, "web observations never carry a local server identity");
    }

    #[test]
    fn parses_canonical_library_types_only() {
        let parse = |value: &str| serde_json::from_value::<LibraryType>(serde_json::json!(value)).ok();
        assert_eq!(parse("users"), Some(LibraryType::Users));
        assert_eq!(parse("groups"), Some(LibraryType::Groups));
        assert_eq!(parse("user"), None);
        assert_eq!(parse("USERS"), None);
    }

    #[test]
    fn encodes_canonical_freshness_bytes_with_absent_optionals() {
        let identity = identity("ABCD1234", "Report.pdf");
        let bytes = identity.canonical_bytes().expect("valid canonical bytes");
        // library type "users" prefixed by u32 BE length 5
        assert_eq!(&bytes[0..4], &[0, 0, 0, 5]);
        assert_eq!(&bytes[4..9], b"users");
        // library id 42 as u64 BE
        assert_eq!(&bytes[9..17], &42u64.to_be_bytes());
        // attachment key "ABCD1234" prefixed by u32 BE length 8
        assert_eq!(&bytes[17..21], &[0, 0, 0, 8]);
        assert_eq!(&bytes[21..29], b"ABCD1234");
        // filename "Report.pdf" (NFC, 10 bytes) prefixed by u32 BE length 10
        assert_eq!(&bytes[29..33], &[0, 0, 0, 10]);
        assert_eq!(&bytes[33..43], b"Report.pdf");
        // md5 absent, mtime absent, byte length absent
        assert_eq!(&bytes[43..], &[0, 0, 0]);
    }

    #[test]
    fn freshness_golden_bytes_and_json_layout_are_stable() {
        let identity = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            Some("A1B2C3D4E5F60718293A4B5C6D7E8F90"),
            Some("1699999999999"),
            Some(2048),
        )
        .expect("valid identity");
        assert_eq!(
            hex::encode(identity.canonical_bytes().expect("canonical bytes")),
            "000000057573657273000000000000002a0000000841424344313233340000000a5265706f72742e70646601\
             a1b2c3d4e5f60718293a4b5c6d7e8f90010000018bcfe567ff010000000000000800"
        );
        let json = serde_json::to_value(&identity).expect("serializes");
        assert_eq!(json["md5_hex"], "a1b2c3d4e5f60718293a4b5c6d7e8f90");
        let round_trip: AttachmentFreshnessIdentity = serde_json::from_value(json).expect("deserializes");
        assert_eq!(round_trip, identity);
        let absent = serde_json::to_value(self::identity("ABCD1234", "Report.pdf")).expect("serializes");
        assert!(absent["md5_hex"].is_null());
    }

    #[test]
    fn canonicalizes_uppercase_md5_and_differs_from_absent() {
        let absent_a = identity("ABCD1234", "Report.pdf").canonical_bytes().expect("valid canonical bytes");
        let present = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            Some("A1B2C3D4E5F60718293A4B5C6D7E8F90"),
            None,
            None,
        )
        .expect("valid md5")
        .canonical_bytes()
        .expect("valid canonical bytes");
        assert_ne!(absent_a, present);
        // local representation decodes to 16 lowercase-canonical bytes
        let with_md5 = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            Some("A1B2C3D4E5F60718293A4B5C6D7E8F90"),
            None,
            None,
        )
        .expect("valid md5");
        assert_eq!(with_md5.md5.map(hex::encode).as_deref(), Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
    }

    #[test]
    fn empty_md5_normalizes_to_absent() {
        let null_form = identity("ABCD1234", "Report.pdf");
        let empty_form = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            Some(""),
            None,
            None,
        )
        .expect("empty md5 tolerated");
        assert_eq!(null_form, empty_form);
    }

    #[test]
    fn rejects_short_attachment_keys_and_non_nfc_filenames() {
        let err = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "SHORT",
            "Report.pdf",
            None,
            None,
            None,
        )
        .expect_err("short key rejected");
        assert_eq!(
            err,
            FreshnessContractError::InvalidAttachmentKey {
                value: "SHORT".to_owned()
            }
        );
        // lowercase is not canonical uppercase and is rejected
        let err = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "abcd1234",
            "Report.pdf",
            None,
            None,
            None,
        )
        .expect_err("lowercase key rejected");
        assert!(matches!(err, FreshnessContractError::InvalidAttachmentKey { .. }));
        // NFC-unstable filename: "e" followed by combining acute accent
        let non_nfc = "\u{0065}\u{0301}.pdf";
        let err = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            non_nfc,
            None,
            None,
            None,
        )
        .expect_err("non-NFC filename rejected");
        assert!(matches!(err, FreshnessContractError::InvalidFilename { .. }));
    }

    #[test]
    fn rejects_short_md5_and_bad_mtime() {
        let err = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            Some("a1b2"),
            None,
            None,
        )
        .expect_err("short md5 rejected");
        assert!(matches!(err, FreshnessContractError::InvalidMd5 { .. }));
        let err = AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "ABCD1234",
            "Report.pdf",
            None,
            Some("-4"),
            None,
        )
        .expect_err("negative mtime rejected");
        assert!(matches!(err, FreshnessContractError::InvalidMtime { .. }));
    }

    #[test]
    fn types_attachment_content_mime_and_pdf_eligibility() {
        assert_eq!(typed_attachment_mime(Some("application/pdf")), Some(mime::APPLICATION_PDF));
        assert_eq!(typed_attachment_mime(Some("APPLICATION/PDF")), Some(mime::APPLICATION_PDF));
        assert_eq!(typed_attachment_mime(Some("text/html; charset=utf-8")), Some(mime::TEXT_HTML_UTF_8));
        assert_eq!(typed_attachment_mime(Some("")), None);
        assert_eq!(typed_attachment_mime(Some("not a mime")), None);
        assert_eq!(typed_attachment_mime(None), None);
        assert!(is_pdf_extraction_target(&mime::APPLICATION_PDF));
        assert!(!is_pdf_extraction_target(&mime::TEXT_HTML));
    }
}
