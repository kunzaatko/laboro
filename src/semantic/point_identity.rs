//! Deterministic Qdrant point identity.
//!
//! `qdrant-point-contract` fixes the complete multi-field,
//! transport-independent set of inputs that determines Qdrant point UUIDs:
//! library type, library ID, parent key, attachment key, canonical
//! [`AttachmentFreshnessIdentity`], provider ID, extraction-processing
//! identity, provider-document identity, chunker identity,
//! chunker-configuration digest, and ordinal. Point UUIDs are UUIDv5 over the
//! canonical byte preimage in the fixed application namespace; the schema is
//! deliberately versionless (no point-identity version field).
//!
//! This capability owns the contract and derivation. Provider-side production of
//! the inputs (ordinal discrimination from provider outputs) and the checked-in
//! golden fixture coverage are implemented (tasks 2.6/4.9); remaining
//! consumers are plan construction and orchestration.

// The point-identity contract landed ahead of its remaining orchestration
// consumers; the allowance expires as those consumers land.
#![allow(dead_code)]

use std::collections::HashSet;

use thiserror::Error;
use uuid::Uuid;

use crate::semantic::provider::ProviderId;
use crate::zotero::indexing_source::{
    AttachmentFreshnessIdentity, CanonicalLengthOverflow, LibraryIdentity, encode_length_prefixed_ascii,
    encode_length_prefixed_bytes, is_canonical_attachment_key,
};

/// Fixed application namespace for point identity: `UUIDv5` over
/// `UUID_NAMESPACE_URL` with the canonical URN string.
pub(crate) const POINT_NAMESPACE: Uuid = Uuid::NAMESPACE_URL;
pub(crate) const POINT_NAMESPACE_URN: &str = "urn:zotero-mcp:qdrant-point";

/// Errors from point-identity construction, batch validation, or derivation.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum PointIdentityError {
    #[error("parent key must be exactly eight canonical uppercase ASCII alphanumeric characters: {0:?}")]
    InvalidParentKey(String),
    #[error("attachment key must be exactly eight canonical uppercase ASCII alphanumeric characters: {0:?}")]
    InvalidAttachmentKey(String),
    #[error("point-identity library does not match attachment freshness library")]
    LibraryMismatch,
    #[error("point-identity field {field} must be a non-empty canonical string")]
    EmptyIdentityField {
        field: &'static str,
    },
    #[error("point-identity ordinal exceeds the checked u64 range: {0}")]
    OrdinalOverflow(usize),
    #[error("point-identity canonical encoding: {0}")]
    CanonicalEncoding(#[from] CanonicalLengthOverflow),
    #[error("freshness identity encoding: {0}")]
    Freshness(#[from] crate::zotero::indexing_source::FreshnessContractError),
    #[error("duplicate point-identity ordinal {ordinal} within one provider run: {extraction_identity}")]
    DuplicateOrdinal {
        ordinal: usize,
        extraction_identity: String,
    },
}

/// The complete deterministic identity of one Qdrant point.
///
/// Immutable snapshots serialize the identity; rehydration always routes
/// through its validating constructor rather than decoding unchecked fields.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct PointIdentityInputs {
    library: LibraryIdentity,
    parent_key: String,
    attachment_key: String,
    freshness: AttachmentFreshnessIdentity,
    provider: ProviderId,
    extraction_identity: String,
    provider_document_identity: String,
    chunker_identity: String,
    chunker_config_digest: String,
    ordinal: usize,
}

impl<'de> serde::Deserialize<'de> for PointIdentityInputs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Snapshot {
            library: LibraryIdentity,
            parent_key: String,
            attachment_key: String,
            freshness: AttachmentFreshnessIdentity,
            provider: ProviderId,
            extraction_identity: String,
            provider_document_identity: String,
            chunker_identity: String,
            chunker_config_digest: String,
            ordinal: usize,
        }
        let value = <Snapshot as serde::Deserialize>::deserialize(deserializer)?;
        Self::new(
            value.library,
            &value.parent_key,
            &value.attachment_key,
            value.freshness,
            value.provider,
            &value.extraction_identity,
            &value.provider_document_identity,
            &value.chunker_identity,
            &value.chunker_config_digest,
            value.ordinal,
        )
        .map_err(serde::de::Error::custom)
    }
}

impl PointIdentityInputs {
    /// Builds and validates point-identity inputs. `freshness` is validated
    /// during its own construction; `attachment_key` must match the identity
    /// encoded inside `freshness`, otherwise no canonical preimage exists.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        library: LibraryIdentity,
        parent_key: &str,
        attachment_key: &str,
        freshness: AttachmentFreshnessIdentity,
        provider: ProviderId,
        extraction_identity: &str,
        provider_document_identity: &str,
        chunker_identity: &str,
        chunker_config_digest: &str,
        ordinal: usize,
    ) -> Result<Self, PointIdentityError> {
        if library != freshness.library {
            return Err(PointIdentityError::LibraryMismatch);
        }
        if !is_canonical_attachment_key(parent_key) {
            return Err(PointIdentityError::InvalidParentKey(parent_key.to_owned()));
        }
        if !is_canonical_attachment_key(attachment_key) {
            return Err(PointIdentityError::InvalidAttachmentKey(attachment_key.to_owned()));
        }
        if attachment_key != freshness.attachment_key.as_str() {
            return Err(PointIdentityError::InvalidAttachmentKey(attachment_key.to_owned()));
        }
        let extraction_identity = require_non_empty(extraction_identity, "extraction identity")?;
        let provider_document_identity = require_non_empty(provider_document_identity, "provider-document identity")?;
        let chunker_identity = require_non_empty(chunker_identity, "chunker identity")?;
        let chunker_config_digest = require_non_empty(chunker_config_digest, "chunker-configuration digest")?;
        Ok(Self {
            library,
            parent_key: parent_key.to_owned(),
            attachment_key: attachment_key.to_owned(),
            freshness,
            provider,
            extraction_identity,
            provider_document_identity,
            chunker_identity,
            chunker_config_digest,
            ordinal,
        })
    }

    /// Checks ownership without exposing mutable canonical identity fields.
    pub(crate) fn is_for_target(&self, library: LibraryIdentity, parent_key: &str, attachment_key: &str) -> bool {
        self.library == library && self.parent_key == parent_key && self.attachment_key == attachment_key
    }

    /// Encodes the canonical point-identity byte preimage in the fixed field
    /// order. Textual values are validated canonical UTF-8 prefixed by u32
    /// big-endian length; the freshness identity enters as its complete
    /// canonical byte sequence prefixed by u32 big-endian length; the ordinal
    /// is u64 big-endian bytes (usize conversion is checked, never saturating).
    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, PointIdentityError> {
        let ordinal_u64 = u64::try_from(self.ordinal).map_err(|_| PointIdentityError::OrdinalOverflow(self.ordinal))?;
        let mut out = Vec::new();
        encode_length_prefixed_ascii(&mut out, "library type", self.library.library_type.as_str())?;
        out.extend_from_slice(&self.library.library_id.to_be_bytes());
        encode_length_prefixed_ascii(&mut out, "parent key", &self.parent_key)?;
        encode_length_prefixed_ascii(&mut out, "attachment key", &self.attachment_key)?;
        let freshness = self.freshness.canonical_bytes()?;
        encode_length_prefixed_bytes(&mut out, "freshness identity", &freshness)?;
        encode_length_prefixed_ascii(&mut out, "provider", self.provider.as_str())?;
        encode_length_prefixed_ascii(&mut out, "extraction identity", &self.extraction_identity)?;
        encode_length_prefixed_ascii(&mut out, "provider document identity", &self.provider_document_identity)?;
        encode_length_prefixed_ascii(&mut out, "chunker identity", &self.chunker_identity)?;
        encode_length_prefixed_ascii(&mut out, "chunker config digest", &self.chunker_config_digest)?;
        out.extend_from_slice(&ordinal_u64.to_be_bytes());
        Ok(out)
    }

    /// Derives the deterministic Qdrant point UUID: `UUIDv5` of the canonical
    /// preimage bytes in [`POINT_NAMESPACE`].
    pub(crate) fn point_uuid(&self) -> Result<Uuid, PointIdentityError> {
        let namespace = Uuid::new_v5(&POINT_NAMESPACE, POINT_NAMESPACE_URN.as_bytes());
        let preimage = self.canonical_bytes()?;
        Ok(Uuid::new_v5(&namespace, &preimage))
    }
}

/// Validates a provider/chunker run before materialization: every ordinal
/// (within one provider-document/chunker identity run) must convert to u64 and
/// be deterministic-unique. Ordinals need not be contiguous.
pub(crate) fn validate_batch(inputs: &[PointIdentityInputs]) -> Result<(), PointIdentityError> {
    let mut seen: HashSet<(&str, &str, &str, &str, usize)> = HashSet::new();
    for input in inputs {
        // checked usize -> u64 conversion; failure is an identity error, not saturation
        if u64::try_from(input.ordinal).is_err() {
            return Err(PointIdentityError::OrdinalOverflow(input.ordinal));
        }
        let key = (
            input.extraction_identity.as_str(),
            input.provider_document_identity.as_str(),
            input.chunker_identity.as_str(),
            input.chunker_config_digest.as_str(),
            input.ordinal,
        );
        if !seen.insert(key) {
            return Err(PointIdentityError::DuplicateOrdinal {
                ordinal: input.ordinal,
                extraction_identity: input.extraction_identity.clone(),
            });
        }
    }
    Ok(())
}

fn require_non_empty(value: &str, field: &'static str) -> Result<String, PointIdentityError> {
    if value.is_empty() {
        return Err(PointIdentityError::EmptyIdentityField {
            field,
        });
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::indexing_source::LibraryType;

    fn freshness(key: &str) -> AttachmentFreshnessIdentity {
        AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            key,
            "Report.pdf",
            Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"),
            Some("1699999999999"),
            Some(2048),
        )
        .expect("valid freshness fixture")
    }

    fn inputs(ordinal: usize) -> PointIdentityInputs {
        PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT01",
            "ATTACH01",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "mineru@1.0.0::args=abc",
            "doc-identity-1",
            "native-v1",
            "digest-1",
            ordinal,
        )
        .expect("valid inputs fixture")
    }

    #[test]
    fn derives_deterministic_point_uuid() {
        let expected = inputs(0).point_uuid().expect("derivation should succeed");
        let again = inputs(0).point_uuid().expect("derivation should succeed");
        assert_eq!(expected, again, "UUIDv5 derivation must be deterministic");
        assert_ne!(expected, inputs(1).point_uuid().expect("derivation"));
        assert_ne!(expected, Uuid::new_v5(&POINT_NAMESPACE, b"urn:zotero-mcp:qdrant-point"));
    }

    #[test]
    fn canonical_preimage_is_stable_and_order_sensitive() {
        let base = inputs(3).canonical_bytes().expect("canonical bytes");
        let again = inputs(3).canonical_bytes().expect("canonical bytes");
        assert_eq!(base, again);
        // ordinal participates as final u64 BE bytes
        let tail = &base[base.len() - 8..];
        assert_eq!(tail, &3u64.to_be_bytes());
        // changing the parent key changes the preimage
        let other = PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT02",
            "ATTACH01",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "mineru@1.0.0::args=abc",
            "doc-identity-1",
            "native-v1",
            "digest-1",
            3,
        )
        .expect("valid inputs")
        .canonical_bytes()
        .expect("canonical bytes");
        assert_ne!(base, other);
    }

    #[test]
    fn rejects_cross_field_attachment_mismatch_and_empty_fields() {
        let err = PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT01",
            "ATTACH02",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "i",
            "d",
            "c",
            "g",
            0,
        )
        .expect_err("mismatched attachment key");
        assert!(matches!(err, PointIdentityError::InvalidAttachmentKey(_)));
        let err = PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT01",
            "ATTACH01",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "",
            "d",
            "c",
            "g",
            0,
        )
        .expect_err("empty extraction identity");
        assert_eq!(
            err,
            PointIdentityError::EmptyIdentityField {
                field: "extraction identity"
            }
        );
    }

    #[test]
    fn validates_batch_ordinal_uniqueness_within_one_run() {
        assert!(validate_batch(&[inputs(0), inputs(1), inputs(2)]).is_ok());
        assert!(validate_batch(&[inputs(0), inputs(0)]).is_err());
        // the same ordinal in different runs is legal (different document identity)
        let other_run = PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT01",
            "ATTACH01",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "mineru@1.0.0::args=abc",
            "doc-identity-2",
            "native-v1",
            "digest-1",
            0,
        )
        .expect("valid inputs");
        assert!(validate_batch(&[inputs(0), other_run]).is_ok());
    }

    #[test]
    fn validates_ordinal_against_checked_u64_range() {
        // On 64-bit targets every usize fits u64; conversion is checked, never
        // saturating, and 32-bit targets exercise the overflow branch in the
        // point-identity verification phase.
        for ordinal in [0usize, 1, 12345, usize::MAX] {
            assert!(validate_batch(&[inputs(ordinal)]).is_ok(), "64-bit ordinals must validate");
        }
    }
}

#[cfg(test)]
mod golden_tests {
    use super::*;
    use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

    fn inputs(ordinal: usize) -> PointIdentityInputs {
        PointIdentityInputs::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            "PARENT01",
            "ATTACH01",
            freshness("ATTACH01"),
            ProviderId::Mineru,
            "mineru@1.0.0::args=abc",
            "doc-identity-1",
            "native-v1",
            "digest-1",
            ordinal,
        )
        .expect("valid inputs fixture")
    }

    fn freshness(key: &str) -> AttachmentFreshnessIdentity {
        AttachmentFreshnessIdentity::new(
            LibraryIdentity::new(LibraryType::Users, 42),
            key,
            "Report.pdf",
            Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"),
            Some("1699999999999"),
            Some(2048),
        )
        .expect("valid freshness fixture")
    }

    /// Golden canonical freshness bytes: fixed field order, presence bytes,
    /// and big-endian widths. Computed independently of the Rust encoder.
    #[test]
    fn freshness_golden_bytes() {
        let bytes = freshness("ATTACH01").canonical_bytes().expect("canonical");
        assert_eq!(bytes.len(), 78);
        assert_eq!(
            bytes,
            [
                // library type "users" (u32 BE len 5) + 5 bytes
                0x00, 0x00, 0x00, 0x05, 0x75, 0x73, 0x65, 0x72, 0x73, // library id 42 (u64 BE)
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2a, // attachment key "ATTACH01"
                0x00, 0x00, 0x00, 0x08, 0x41, 0x54, 0x54, 0x41, 0x43, 0x48, 0x30, 0x31,
                // filename "Report.pdf"
                0x00, 0x00, 0x00, 0x0a, 0x52, 0x65, 0x70, 0x6f, 0x72, 0x74, 0x2e, 0x70, 0x64, 0x66,
                // md5 present + 16 canonical bytes
                0x01, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6, 0x07, 0x18, 0x29, 0x3a, 0x4b, 0x5c, 0x6d, 0x7e, 0x8f, 0x90,
                // mtime present + u64 BE 1699999999999
                0x01, 0x00, 0x00, 0x01, 0x8b, 0xcf, 0xe5, 0x67, 0xff, // byte length present + u64 BE 2048
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00,
            ]
        );
    }

    /// Golden point-identity preimage and derived UUID: the fixed namespace
    /// plus the complete field order. These values pin the point-contract
    /// encoding — any canonical change breaks them by design.
    #[test]
    fn point_uuid_golden_preimage_and_namespace() {
        let namespace = Uuid::new_v5(&POINT_NAMESPACE, POINT_NAMESPACE_URN.as_bytes());
        assert_eq!(namespace, Uuid::parse_str("2cc6c0e4-b510-5967-ad91-2886416c3958").expect("golden namespace"));
        let identity = inputs(7);
        let preimage = identity.canonical_bytes().expect("canonical");
        assert_eq!(preimage.len(), 210);
        let expected = identity.point_uuid().expect("uuid");
        assert_eq!(expected, Uuid::parse_str("f453f49a-16fb-5344-a206-112374e71172").expect("golden uuid"));
    }

    /// Task 4.9: optional freshness-field combinations produce distinct
    /// UUIDs; identical combinations reproduce identical UUIDs; changing only
    /// a present optional component changes the UUID.
    #[test]
    fn optional_freshness_combinations_distinguish_and_reproduce_uuids() {
        type FreshnessCombo<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<u64>);
        let combos: [FreshnessCombo; 4] = [
            ("Report.pdf", None, None, None),
            ("Report.pdf", Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"), None, None),
            ("Report.pdf", None, Some("1699999999999"), None),
            ("Report.pdf", None, None, Some(2048)),
        ];
        let mut uuids = Vec::new();
        for (filename, md5, mtime, length) in combos {
            let freshness = AttachmentFreshnessIdentity::new(
                LibraryIdentity::new(LibraryType::Users, 42),
                "ATTACH01",
                filename,
                md5,
                mtime,
                length,
            )
            .expect("freshness");
            let identity = PointIdentityInputs::new(
                LibraryIdentity::new(LibraryType::Users, 42),
                "PARENT01",
                "ATTACH01",
                freshness.clone(),
                ProviderId::Mineru,
                "mineru@1.0.0::args=abc",
                "doc-identity-1",
                "native-v1",
                "digest-1",
                0,
            )
            .expect("valid inputs");
            uuids.push(identity.point_uuid().expect("uuid"));
            // Equal combination rebuilt -> identical UUID.
            let rebuilt = PointIdentityInputs::new(
                LibraryIdentity::new(LibraryType::Users, 42),
                "PARENT01",
                "ATTACH01",
                freshness,
                ProviderId::Mineru,
                "mineru@1.0.0::args=abc",
                "doc-identity-1",
                "native-v1",
                "digest-1",
                0,
            )
            .expect("valid inputs");
            assert_eq!(uuids.last().copied(), Some(rebuilt.point_uuid().expect("uuid")));
        }
        // Every optional combination produced a distinct UUID.
        for i in 0..uuids.len() {
            for j in (i + 1)..uuids.len() {
                assert_ne!(uuids[i], uuids[j], "combinations {i} and {j} must be distinct");
            }
        }
    }

    /// Task 4.9: the freshness contract is NFC-by-construction — non-NFC
    /// filenames are rejected at construction (they can never reach point
    /// identity), and NFC filenames canonicalize deterministically.
    #[test]
    fn nfc_filenames_are_required_at_freshness_construction() {
        let nfc = "café.pdf";
        let nfd = "cafe\u{0301}.pdf";
        assert_ne!(nfc, nfd, "fixture sanity: the two forms differ as strings");
        let build = |filename: &str| {
            AttachmentFreshnessIdentity::new(
                LibraryIdentity::new(LibraryType::Users, 42),
                "ATTACH01",
                filename,
                None,
                None,
                None,
            )
        };
        assert!(build(nfc).is_ok(), "an NFC filename constructs a freshness identity");
        assert!(build(nfd).is_err(), "a non-NFC filename is rejected before it can reach point identity");
        // NFC input canonicalizes deterministically: equal input, equal UUID.
        let uuid = |filename: &str| {
            let freshness = build(filename).expect("freshness");
            let identity = PointIdentityInputs::new(
                LibraryIdentity::new(LibraryType::Users, 42),
                "PARENT01",
                "ATTACH01",
                freshness,
                ProviderId::Mineru,
                "mineru@1.0.0::args=abc",
                "doc-identity-1",
                "native-v1",
                "digest-1",
                0,
            )
            .expect("valid inputs");
            identity.point_uuid().expect("uuid")
        };
        assert_eq!(uuid(nfc), uuid(nfc), "equal NFC input reproduces the point UUID");
    }
}
