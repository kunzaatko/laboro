// Ordered build orchestration and Cargo rerun inputs.
//
// The root `build.rs` resolves the [`BuildContext`] and calls [`run`]; this
// module decides which generators run, in which order, and which inputs make
// Cargo rerun the build script.

use crate::build_support::BuildContext;
use crate::build_support::BuildResult;
use crate::build_support::{mineru, zotero};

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
    for path in ["build.rs", "build_support", zotero::ZOTERO_WEB_API_SCHEMA_FILE, mineru::MINERU_API_SCHEMA_FILE] {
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
    let spec = zotero::load_spec(&spec_path)?;
    zotero::generate_client(&spec, &ctx.out_dir.join("codegen.rs"))?;
    zotero::generate_httpmock(&spec, &ctx.out_dir.join("httpmock.rs"))?;
    mineru::generate_client(&ctx.manifest_dir.join(mineru::MINERU_API_SCHEMA_FILE), &ctx.out_dir.join("mineru.rs"))?;

    Ok(())
}
