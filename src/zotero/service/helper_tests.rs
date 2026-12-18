use crate::zotero::generated::zotero_web::types;
use crate::zotero::transport::ZoteroApiError;

use super::{
    build_item_type_query, build_tag_query, compute_md5_hex, extract_created_key, extract_error_version,
    map_progenitor_error, map_write_error, mime_type_from_extension,
};
use progenitor_client::Error as ProgenitorError;

#[test]
fn map_progenitor_error_config_variants() {
    // Non-HTTP progenitor errors normalize to `ZoteroApiError::Config`,
    // carrying the transport-level message through for diagnostics.
    let cases: &[fn() -> ProgenitorError<()>] = &[|| ProgenitorError::InvalidRequest("bad request".into())];
    for make in cases {
        let mapped = map_progenitor_error(make());
        match mapped {
            ZoteroApiError::Config(msg) => assert!(
                msg.contains("request") || msg.contains("error"),
                "config message should carry the transport detail: {msg}"
            ),
            other => panic!("expected Config variant, got {other:?}"),
        }
    }
}

#[test]
fn map_write_progenitor_error_config_variants() {
    let cases: &[fn() -> ProgenitorError<()>] = &[|| ProgenitorError::InvalidRequest("bad request".into())];
    for make in cases {
        let mapped = crate::zotero::contracts::WriteError::from(map_progenitor_error(make()));
        match mapped {
            crate::zotero::contracts::WriteError::Config(msg) => assert!(
                msg.contains("request") || msg.contains("error"),
                "config message should carry the transport detail: {msg}"
            ),
            other => panic!("expected WriteError::Config variant, got {other:?}"),
        }
    }
}

/// `Custom` is a local write session whose key could not be renewed after a 401: the 401 stands,
/// with the reason (a denial names the web override).
#[test]
fn a_custom_error_is_a_401_carrying_the_refusal() {
    let mapped = map_progenitor_error(ProgenitorError::Custom("write access was denied".into()));
    assert!(
        matches!(&mapped, ZoteroApiError::Api { status: 401, message } if message == "write access was denied"),
        "{mapped:?}"
    );
}

#[test]
fn build_tag_query_table() {
    fn tags(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    // (all-tags, any-tags, expected query)
    let cases: &[(&[&str], &[&str], &str)] = &[
        (&[], &[], ""),
        (&["foo", "bar"], &[], "foo & bar"),
        (&[], &["baz", "qux"], "baz || qux"),
        (&["foo"], &["bar", "baz"], "foo & bar || baz"),
    ];
    for (all, any, expected) in cases {
        assert_eq!(build_tag_query(&tags(all), &tags(any)), *expected, "all={all:?} any={any:?}");
    }
}

#[test]
fn build_item_type_query_table() {
    fn types_of(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    assert_eq!(build_item_type_query(&types_of(&[])), "");
    assert_eq!(build_item_type_query(&types_of(&["book", "journalArticle"])), "book || journalArticle");
}

#[test]
fn extract_created_key_scenarios() {
    use crate::zotero::contracts::WriteError;

    // Success at index 0 yields the item key.
    let mut success = types::MultiWriteResponse::default();
    success.success.insert("0".into(), "ABCD1234".into());
    assert_eq!(extract_created_key(&success).expect("index 0 success"), "ABCD1234");

    // A failure at index 0 surfaces as WriteError::Api with the detail message.
    let mut failed = types::MultiWriteResponse::default();
    failed.failed.insert(
        "0".into(),
        types::MultiWriteFailure {
            key: None,
            code: Some(409),
            message: Some("item already exists".into()),
        },
    );
    match extract_created_key(&failed) {
        Err(WriteError::Api {
            status,
            message,
        }) => {
            assert_eq!(status, 200);
            assert!(message.contains("item already exists"), "message: {message}");
        }
        other => panic!("expected Api for failed create, got {other:?}"),
    }

    // No index 0 at all is a missing-key error.
    let empty = types::MultiWriteResponse::default();
    match extract_created_key(&empty) {
        Err(WriteError::Api {
            message,
            ..
        }) => {
            assert!(message.contains("Missing item key"), "message: {message}");
        }
        other => panic!("expected Api for missing key, got {other:?}"),
    }

    // Only a non-zero index must not be accepted.
    let mut nonzero = types::MultiWriteResponse::default();
    nonzero.success.insert("1".into(), "WRONGKEY".into());
    assert!(matches!(extract_created_key(&nonzero), Err(WriteError::Api { .. })));

    // Failure at index 0 takes precedence over a success at index 0.
    let mut precedence = types::MultiWriteResponse::default();
    precedence.success.insert("0".into(), "ABCD1234".into());
    precedence.failed.insert(
        "0".into(),
        types::MultiWriteFailure {
            key: None,
            code: Some(500),
            message: Some("server error".into()),
        },
    );
    assert!(matches!(extract_created_key(&precedence), Err(WriteError::Api { .. })));
}

#[test]
fn map_write_error_without_status_falls_through_to_config() {
    let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("no status".into());
    let mapped = map_write_error(e, "ITEMKEY", 5);
    match mapped {
        crate::zotero::contracts::WriteError::Config(msg) => {
            assert!(msg.contains("no status"));
        }
        other => panic!("expected WriteError::Config for status-less error, got {other:?}"),
    }
}

#[test]
fn extract_error_version_for_non_response_errors_is_none() {
    let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("no headers".into());
    assert_eq!(extract_error_version(&e), None);
}

#[test]
fn compute_md5_hex_table() {
    // (input, expected lowercase 32-char hex digest)
    let cases: &[(&[u8], &str)] =
        &[(b"hello", "5d41402abc4b2a76b9719d911017c592"), (b"", "d41d8cd98f00b204e9800998ecf8427e")];
    for (input, expected) in cases {
        let digest = compute_md5_hex(input);
        assert_eq!(digest, *expected, "md5 of {input:?}");
        assert_eq!(digest.len(), 32, "md5 must be 32 chars");
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()), "md5 must be hex");
    }
}

#[test]
fn mime_type_from_extension_table() {
    // (filename, expected MIME type)
    let cases: &[(&str, &str)] = &[
        ("paper.pdf", "application/pdf"),
        ("page.html", "text/html"),
        ("page.htm", "text/html"),
        ("FILE.PDF", "application/pdf"),             // case-insensitive
        ("file.xyz", "application/octet-stream"),    // unknown -> fallback
        ("noextension", "application/octet-stream"), // no extension -> fallback
    ];
    for (filename, expected) in cases {
        assert_eq!(mime_type_from_extension(filename), *expected, "mime for {filename:?}");
    }
}
