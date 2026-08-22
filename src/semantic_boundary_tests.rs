//! Semantic module boundary tests.
//!
//! Enforce `add-rust-ocr-chunking-pipeline` task 4.1a: the semantic ingestion
//! module must NOT import MCP schemas, generated Zotero SDK types, raw clients,
//! or local/remote routing types. This is the architectural counterpart to the
//! `zotero` bounded-context rule ("indexing::ingest SHALL depend only on
//! curated read capabilities/contracts, never on generated SDK types, raw
//! clients, or local/remote client types").
//!
//! Because the `semantic` types are `pub(crate)`, the strongest executable
//! guard is a source-level scan: read every `.rs` file under `src/semantic/`
//! and assert it contains no forbidden symbol references. This catches
//! accidental leakage at the module boundary at test time.

#![cfg(test)]

use std::fs;
use std::path::PathBuf;

/// Symbols that may never appear in ANY semantic module file (MCP tool surface,
/// generated Zotero SDK types, and Zotero local/remote routing types).
const FORBIDDEN_ALL: &[(&str, &str)] = &[
    // MCP tool surface / delivery layer.
    ("delivery", "MCP tool surface (delivery)"),
    ("mcp_server", "MCP server facade"),
    // Generated Zotero SDK types.
    ("zotero_web", "generated Zotero SDK types"),
    // Local/remote routing client types.
    ("LocalClient", "local routing client type"),
    ("RemoteClient", "remote routing client type"),
    ("SelectedReadService", "selected read routing facade"),
    ("SelectedWriteService", "selected write routing facade"),
    // SDK client execution gateway internals.
    ("ClientPolicies", "client policy internals"),
];

/// Symbols forbidden in the DOMAIN-CORE semantic files (chunking/provenance and
/// the extraction contract), which must stay synchronous and transport-free.
/// The MinerU provider's integration submodules (client/supervisor/transport)
/// are the HTTP/process integration boundary and legitimately use these.
const FORBIDDEN_DOMAIN: &[(&str, &str)] =
    &[("reqwest", "raw HTTP transport in domain core"), ("tokio::process", "child-process supervision in domain core")];

/// Returns true for the MineU provider's integration-boundary files, which may
/// use HTTP/process facilities that the domain core must not.
fn is_mineru_integration(rel: &str) -> bool {
    let rel = rel.replace('\\', "/");
    rel.contains("/mineru/client.rs") || rel.contains("/mineru/supervisor.rs") || rel.contains("/mineru/transport.rs")
}

/// Locate an absolute path relative to the crate root.
fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Collect every `.rs` source file under `src/semantic/`.
fn semantic_source_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let base = crate_root().join("src/semantic");
    fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).expect("read_dir semantic") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
                out.push(path);
            }
        }
    }
    walk(&base, &mut out);
    out.sort();
    out
}

/// Assert no `semantic` source file references a symbol that couples it to the
/// MCP surface, Zotero SDK, or routing types; and that domain-core files stay
/// free of raw HTTP/process facilities (the MinerU provider integration boundary
/// may use them).
#[test]
fn semantic_module_never_imports_mcp_or_transport_symbols() {
    let files = semantic_source_files();
    assert!(!files.is_empty(), "expected source files under src/semantic/");
    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(crate_root()).expect("strip prefix").display().to_string();
        let rel = rel.replace('\\', "/");
        let src = fs::read_to_string(file).expect("read source");
        for (symbol, why) in FORBIDDEN_ALL {
            if src.contains(symbol) {
                violations.push(format!("{rel} references `{symbol}` ({why})"));
            }
        }
        if !is_mineru_integration(&rel) {
            for (symbol, why) in FORBIDDEN_DOMAIN {
                if src.contains(symbol) {
                    violations.push(format!("{rel} references `{symbol}` ({why})"));
                }
            }
        }
    }
    assert!(violations.is_empty(), "semantic module leaked forbidden symbols:\n{}", violations.join("\n"));
}

/// Assert the semantic module actually includes the expected provider + contract
/// submodules (so the scan is not vacuously passing on an empty module).
#[test]
fn semantic_module_contains_expected_contracts() {
    let paths: Vec<String> = semantic_source_files()
        .iter()
        .map(|p| p.strip_prefix(crate_root()).unwrap_or(p).display().to_string().replace('\\', "/"))
        .collect();
    assert!(paths.iter().any(|p| p.ends_with("/chunking.rs")), "expected semantic/chunking.rs");
    assert!(paths.iter().any(|p| p.ends_with("/provenance.rs")), "expected semantic/provenance.rs");
    assert!(paths.iter().any(|p| p.contains("/mineru/")), "expected semantic/extraction/mineru/ module");
    assert!(
        paths.iter().any(|p| p.ends_with("/generated.rs") && p.contains("/mineru/")),
        "expected semantic/extraction/mineru/generated.rs"
    );
}

/// Assert V1 has NO shared provider-neutral Document and NO provider/chunker
/// compatibility resolver (tasks 2.1/2.2, test 4.4). These types must be absent
/// from the semantic module source.
#[test]
fn no_shared_document_or_compatibility_resolver() {
    let forbidden: &[(&str, &str)] = &[
        // V1 forbids a shared provider-neutral Document projection.
        ("struct Document", "shared provider-neutral Document"),
        ("DocumentRenderer", "generic DocumentRenderer seam"),
        // Provider selection selects whole pipelines, not chunker combinations.
        ("ChunkerKind", "independently configured chunker kind"),
        ("ChunkerSelection", "provider/chunker compatibility matrix"),
        ("SelectionError", "incompatible provider/chunker error"),
        ("ProviderKind", "independently configured provider kind"),
    ];
    let files = semantic_source_files();
    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(crate_root()).expect("strip prefix").display().to_string();
        let src = fs::read_to_string(file).expect("read source");
        for (needle, why) in forbidden {
            if src.contains(needle) {
                violations.push(format!("{rel} still contains `{needle}` ({why})"));
            }
        }
    }
    assert!(violations.is_empty(), "V1 must not reintroduce shared projection/selection:\n{}", violations.join("\n"));
}
