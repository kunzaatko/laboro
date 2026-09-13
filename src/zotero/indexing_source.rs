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
#![allow(dead_code)]

use std::fmt;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

/// Canonical ASCII library-type identity values (`users` or `groups`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LibraryType {
    Users,
    Groups,
}

impl LibraryType {
    /// Parses the canonical ASCII form used by contract encodings and the
    /// application configuration grammar.
    pub(crate) fn parse_canonical(value: &str) -> Option<Self> {
        match value {
            "users" => Some(Self::Users),
            "groups" => Some(Self::Groups),
            _ => None,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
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
pub(crate) struct LibraryIdentity {
    library_type: LibraryType,
    library_id: u64,
}

impl LibraryIdentity {
    /// Builds the identity from an already-validated canonical library type
    /// and non-negative numeric library ID.
    pub(crate) const fn new(library_type: LibraryType, library_id: u64) -> Self {
        Self {
            library_type,
            library_id,
        }
    }

    pub(crate) const fn library_type(&self) -> LibraryType {
        self.library_type
    }

    pub(crate) const fn library_id(&self) -> u64 {
        self.library_id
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
    #[error("library type must be canonical ASCII `users` or `groups`: {value}")]
    InvalidLibraryType {
        value: String,
    },
}

/// Transport-independent Zotero attachment file freshness identity.
///
/// Uses configured library identity, attachment key, filename, optional Zotero
/// `md5`, optional `mtime`, and byte length when metadata exposes it, encoding
/// absence explicitly and deterministically. Any change to a present component
/// invalidates extraction reuse. Local/Web source kind and server observations
/// are deliberately excluded (they belong to `ZoteroObservationIdentity`).
///
/// `Deserialize` is deliberately absent: the validating constructor `new`
/// enforces canonical forms, and raw field decoding would bypass them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AttachmentFreshnessIdentity {
    library: LibraryIdentity,
    attachment_key: String,
    filename: String,
    /// Canonical lowercase hex digest (`md5_hex`), absent when Zotero metadata
    /// carries a null/empty value.
    md5_hex: Option<String>,
    mtime_ms: Option<u64>,
    byte_length: Option<u64>,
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
        let md5_hex = match md5 {
            None | Some("") => None,
            Some(value) => Some(parse_md5_hex(value)?),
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
            md5_hex,
            mtime_ms,
            byte_length,
        })
    }

    pub(crate) const fn library(&self) -> &LibraryIdentity {
        &self.library
    }

    pub(crate) fn attachment_key(&self) -> &str {
        &self.attachment_key
    }

    pub(crate) fn filename(&self) -> &str {
        &self.filename
    }

    /// The canonical lowercase hex form of a present Zotero metadata digest.
    pub(crate) fn md5_hex(&self) -> Option<&str> {
        self.md5_hex.as_deref()
    }

    pub(crate) const fn mtime_ms(&self) -> Option<u64> {
        self.mtime_ms
    }

    pub(crate) const fn byte_length(&self) -> Option<u64> {
        self.byte_length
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
        encode_length_prefixed_ascii(&mut out, "library type", self.library.library_type().as_str())?;
        out.extend_from_slice(&self.library.library_id().to_be_bytes());
        encode_length_prefixed_ascii(&mut out, "attachment key", &self.attachment_key)?;
        encode_length_prefixed_ascii(&mut out, "filename", &self.filename)?;
        match &self.md5_hex {
            None => out.push(0u8),
            Some(hex) => {
                out.push(1u8);
                out.extend_from_slice(&decode_md5_hex(hex)?);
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
    declared: Option<String>,
    typed: Option<mime::Mime>,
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

    /// The decoded typed media type, when the declaration parses.
    pub(crate) fn typed(&self) -> Option<&mime::Mime> {
        self.typed.as_ref()
    }

    /// The declared content type as Zotero exposed it (presentation only).
    pub(crate) fn declared(&self) -> Option<&str> {
        self.declared.as_deref()
    }

    /// `application/pdf` metadata marks the attachment eligible as an
    /// MinerU extraction target.
    pub(crate) fn is_pdf_extraction_target(&self) -> bool {
        self.typed.as_ref().map(is_pdf_extraction_target).unwrap_or(false)
    }
}

/// Validates a Zotero `md5` metadata string and returns its canonical
/// lowercase hex form. Null/empty input is normalized to absent by the caller;
/// a present value must be exactly 32 ASCII hexadecimal digits.
fn parse_md5_hex(value: &str) -> Result<String, FreshnessContractError> {
    let normalized = value.to_ascii_lowercase();
    let bytes = normalized.as_bytes();
    if bytes.len() != 32 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(FreshnessContractError::InvalidMd5 {
            value: value.to_owned(),
        });
    }
    Ok(normalized)
}

/// The stored canonical metadata digest is lowercase hex; decoding failure on
/// a validated value is unreachable, but stays modeled as a contract error.
fn decode_md5_hex(canonical: &str) -> Result<[u8; 16], FreshnessContractError> {
    let mut bytes = [0u8; 16];
    hex::decode_to_slice(canonical, &mut bytes).map_err(|_| FreshnessContractError::InvalidMd5 {
        value: canonical.to_owned(),
    })?;
    Ok(bytes)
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
        assert_eq!(pdf.declared(), Some("application/pdf"));
        assert_eq!(pdf.typed(), Some(&mime::APPLICATION_PDF));
        assert!(pdf.is_pdf_extraction_target());

        let unknown = AttachmentMediaType::from_declared(Some("x-not-a-mime"));
        assert_eq!(unknown.declared(), Some("x-not-a-mime"));
        assert_eq!(unknown.typed(), None);
        assert!(!unknown.is_pdf_extraction_target());

        let html = AttachmentMediaType::from_declared(Some("text/html"));
        assert!(html.typed().is_some());
        assert!(!html.is_pdf_extraction_target());

        assert!(!AttachmentMediaType::from_declared(None).is_pdf_extraction_target());
        assert_eq!(AttachmentMediaType::from_declared(None).declared(), None);
    }

    #[test]
    fn parses_canonical_library_types_only() {
        assert_eq!(LibraryType::parse_canonical("users"), Some(LibraryType::Users));
        assert_eq!(LibraryType::parse_canonical("groups"), Some(LibraryType::Groups));
        assert_eq!(LibraryType::parse_canonical("user"), None);
        assert_eq!(LibraryType::parse_canonical("USERS"), None);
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
        assert_eq!(with_md5.md5_hex(), Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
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
