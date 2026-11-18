// Ordered build orchestration and Cargo rerun inputs.
//
// The root `build.rs` resolves the [`BuildContext`] and calls [`run`]; this
// module decides which generators run, in which order, and which inputs make
// Cargo rerun the build script.

use crate::build_support::BuildContext;
use crate::build_support::BuildResult;
use crate::build_support::mineru;
use crate::build_support::zotero;
use crate::build_support::zotero_schema;

/// Explicit directories plus their sorted contents ensure Cargo observes both
/// file changes and additions/removals. Shared with generator input tests.
pub(crate) fn input_paths(root: &std::path::Path) -> BuildResult<Vec<std::path::PathBuf>> {
    fn collect(path: std::path::PathBuf, paths: &mut Vec<std::path::PathBuf>) -> BuildResult<()> {
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("generation input {}: {error}", path.display()))?;
        if metadata.is_dir() {
            let mut entries = std::fs::read_dir(&path)
                .map_err(|error| format!("enumerating generation input {}: {error}", path.display()))?
                .map(|entry| entry.map_err(|error| format!("enumerating entry under {}: {error}", path.display())))
                .collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                collect(entry.path(), paths)?;
            }
        }
        paths.push(path);
        Ok(())
    }
    let mut paths = Vec::new();
    for path in [
        "build.rs",
        "build_support",
        "openapi/zotero-web-api.json",
        "schemas/mineru",
        "schemas/zotero",
        "migrations",
        ".sqlx",
    ] {
        collect(root.join(path), &mut paths)?;
    }
    paths.sort();
    Ok(paths)
}

/// Run every build-support generator into `ctx.out_dir`.
pub(crate) fn run(ctx: &BuildContext) -> BuildResult<()> {
    for path in input_paths(&ctx.manifest_dir)? {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let spec_path = ctx.manifest_dir.join(zotero::ZOTERO_WEB_API_SCHEMA_FILE);
    let schema_dir = ctx.manifest_dir.join("schemas/zotero");
    let registry = zotero_schema::load(&schema_dir)?;
    let mut document = zotero::load_document(&spec_path)?;
    zotero_schema::augment_openapi(&mut document, &registry)?;
    let spec = serde_json::from_value(document)?;
    zotero::generate_client(&spec, &ctx.out_dir.join("codegen.rs"))?;
    zotero::generate_httpmock(&spec, &ctx.out_dir.join("httpmock.rs"))?;
    registry.write_records(&ctx.out_dir.join("zotero_payload_fields.rs"))?;
    registry.write_adapters(&ctx.out_dir.join("codegen.rs"), &ctx.out_dir.join("zotero_source_projection.rs"))?;

    mineru::generate_types(&ctx.manifest_dir.join(mineru::MINERU_SCHEMA_DIR), &ctx.out_dir.join("content_list_v2.rs"))?;

    Ok(())
}
