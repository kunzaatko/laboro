// MinerU API client generation.
//
// `openapi/mineru-api.json` is MinerU's own `/openapi.json`, converted from
// OpenAPI 3.1 to 3.0 by `build_support/mineru_openapi.py` (`just
// mineru-openapi`). Progenitor turns it into a builder-pattern client, written
// to `OUT_DIR/mineru.rs` and included in `src/semantic/mineru/client.rs`.

use std::path::Path;

use progenitor::{GenerationSettings, Generator, InterfaceStyle, TagStyle};

use crate::build_support::BuildResult;
use crate::build_support::output::write_generated_file;
use crate::build_support::zotero::load_spec;

/// Path of the converted MinerU OpenAPI document, relative to the repository root.
pub(crate) const MINERU_API_SCHEMA_FILE: &str = "openapi/mineru-api.json";

/// Generate the MinerU client from `spec_path` into `dest`.
pub(crate) fn generate_client(spec_path: &Path, dest: &Path) -> BuildResult<()> {
    let spec = load_spec(spec_path)?;
    let mut settings = GenerationSettings::default();
    settings.with_interface(InterfaceStyle::Builder).with_tag(TagStyle::Merged);
    let generator =
        Generator::build(&settings, &spec).map_err(|e| format!("failed to build the MinerU generator: {e}"))?;
    let tokens = generator.generate_sdk().into_stream();
    let syntax = syn::parse2(tokens).map_err(|e| format!("failed to parse generated MinerU tokens: {e}"))?;
    write_generated_file(syntax, dest, "generated MinerU client")
}
