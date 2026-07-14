// Build script: generates the Zotero web API client from the OpenAPI schema.
//
// Replaces the inline `progenitor::generate_api!` macro with a build-time
// codegen step. The generated client is written to `OUT_DIR/codegen.rs` and
// included via `include!(concat!(env!("OUT_DIR"), "/codegen.rs"))` in
// `src/integrations/zotero_web.rs`.
//
// Reruns only when the OpenAPI schema changes (cargo:rerun-if-changed).

use openapiv3::OpenAPI;
use progenitor::Generator;

fn main() {
    println!("cargo:rerun-if-changed=openapi/zotero-web-api.json");

    let spec_path = "openapi/zotero-web-api.json";
    let file = std::fs::File::open(spec_path).expect("failed to open OpenAPI schema");
    let spec: OpenAPI = serde_json::from_reader(file).expect("failed to parse OpenAPI schema");

    let mut generator = Generator::default();
    let tokens = generator.generate_tokens(&spec).expect("failed to generate progenitor client tokens");

    // Parse the token stream into a syn file for pretty-printing.
    let syntax = syn::parse2(tokens).expect("failed to parse generated tokens");
    let output = prettyplease::unparse(&syntax);

    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    let dest = std::path::Path::new(&out_dir).join("codegen.rs");
    std::fs::write(&dest, output).expect("failed to write generated client code");
}
