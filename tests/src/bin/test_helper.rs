//! Test-support binary for ZoteroMCP integration tests.
//!
//! This binary provides subcommands for managing integration test fixtures:
//!
//! - `read-tests-bootstrap` (task 4.4): creates or refreshes the seeded read
//!   collection and logs each action. Prints a reminder to sync Zotero before
//!   running the read integration suite.
//! - `read-tests-cleanup` (task 4.4): removes the seeded read fixtures and logs
//!   the cleanup steps performed.
//!
//! Currently a stub — the actual subcommands will be implemented in task 4.4
//! using `clap` for argument parsing.

fn main() {
    // Placeholder — task 4.4 will add clap-based subcommands for
    // `read-tests-bootstrap` and `read-tests-cleanup`.
    eprintln!("zotero-mcp-test-helper: fixture management subcommands not yet implemented (see task 4.4)");
    std::process::exit(1);
}
