// Build script: generates the Zotero web API client from the OpenAPI schema,
// its `httpmock` helpers, and the MinerU API client from
// `openapi/mineru-api.json`.
//
// This entry point only resolves the manifest/output directories and delegates
// to the `build_support` tree:
//
// - `build_support/coordinator.rs` — ordered orchestration and rerun inputs
// - `build_support/zotero.rs` — Progenitor client (`codegen.rs`) and `httpmock.rs`
// - `build_support/mineru.rs` — Progenitor MinerU client (`mineru.rs`)
// - `build_support/output.rs` — shared format/write helper
//
// The generated client is written to `OUT_DIR/codegen.rs` and included via
// `include!(concat!(env!("OUT_DIR"), "/codegen.rs"))` in
// `src/integrations/zotero_web.rs`.
//
// NOTE on informational messages: Cargo does not support a `cargo::info`
// directive for build scripts. See https://github.com/rust-lang/cargo/issues/7037.
// Until that feature lands, `cargo::warning` is the only built-in channel whose
// output is visible during normal builds. The messages below are therefore
// prefixed with `[INFO]` so it is obvious they are not real warnings.

#[path = "build_support/mod.rs"]
mod build_support;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = build_support::BuildContext::from_env()?;
    build_support::coordinator::run(&ctx)
}
