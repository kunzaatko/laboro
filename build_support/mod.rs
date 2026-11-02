// Build-support modules for the root `build.rs`.
//
// The root build script only resolves the manifest/output directories and calls
// [`coordinator::run`]. Everything else lives here:
//
// | Module | Responsibility | Outputs |
// |---|---|---|
// | `output` | validate/format generated syntax, write OUT_DIR files | shared writer |
// | `zotero` | read the OpenAPI schema, fresh Progenitor instances for SDK/mocks | `codegen.rs`, `httpmock.rs` |
// | `mineru` | schema composition and Typify generation | `content_list_v2.rs` |

use std::path::PathBuf;

pub(crate) mod coordinator;
pub(crate) mod mineru;
pub(crate) mod mineru_access;
pub(crate) mod output;
pub(crate) mod zotero;
pub(crate) mod zotero_schema;

/// Shared error type for every build-support generator.
///
/// The build script boundary converts this into `Box<dyn Error>`; keeping the
/// alias shared avoids repeating the same long type in every signature.
pub(crate) type BuildResult<T> = Result<T, Box<dyn std::error::Error>>;

/// Directories resolved once by the root build script.
pub(crate) struct BuildContext {
    /// Repository root (`CARGO_MANIFEST_DIR`).
    pub(crate) manifest_dir: PathBuf,
    /// Cargo-provided output directory (`OUT_DIR`).
    pub(crate) out_dir: PathBuf,
}

impl BuildContext {
    /// Resolve the build context from the Cargo environment.
    pub(crate) fn from_env() -> BuildResult<Self> {
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR not set: {e}"))?;
        let out_dir = std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR not set: {e}"))?;
        Ok(Self {
            manifest_dir: PathBuf::from(manifest_dir),
            out_dir: PathBuf::from(out_dir),
        })
    }
}
