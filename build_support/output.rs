// Shared output writer for the build script.
//
// Every generated file goes through [`write_generated_file`] so that
// formatting, writing and the informational log line stay identical across the
// Progenitor client, the httpmock helpers and the Typify MinerU types.

use std::fs;
use std::path::Path;

use crate::build_support::BuildResult;

/// Pretty-print an already-parsed generated file, write it to `dest`, and log
/// the result.
///
/// `label` describes the artifact in the informational message (for example
/// `"generated client code"` or `"httpmock helpers"`).
pub(crate) fn write_generated_file(syntax: syn::File, dest: &Path, label: &str) -> BuildResult<()> {
    let formatted_code = prettyplease::unparse(&syntax);
    write_formatted_code(&formatted_code, dest, label)
}

/// Write already-formatted generated Rust source to `dest`, logging its size.
pub(crate) fn write_formatted_code(code: &str, dest: &Path, label: &str) -> BuildResult<()> {
    fs::write(dest, code).map_err(|e| format!("failed to write {label}: {e}"))?;
    eprintln!("[INFO] Wrote {} ({} chars)", dest.display(), code.len());
    Ok(())
}
