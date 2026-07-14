//! Test support library for ZoteroMCP integration tests.
//!
//! This crate is a workspace member dedicated to verification. It holds:
//! - Integration test harness code
//! - The read-fixture helper binary (added in task 4.4)
//! - The write-test guard (added in task 4.6)
//! - Shared test support code
//! - Integration test suites (read tests in 4.5, write tests in 4.7)
//!
//! The production application stays in the main `zotero-mcp` crate; this member
//! holds test-only binaries, harness code, and integration suites so that
//! test-only concerns do not blur the production CLI surface.
