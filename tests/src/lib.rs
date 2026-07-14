//! Test support library for ZoteroMCP integration tests.
//!
//! This crate is a workspace member dedicated to verification. It holds:
//! - Integration test harness code ([`harness`])
//! - The read-fixture helper binary (`zotero-mcp-test-helper`, fleshed out in task 4.4)
//! - The write-test guard ([`write_guard`], added in task 4.6)
//! - Shared test support code ([`support`])
//! - Integration test suites (read tests in 4.5, write tests in 4.7)
//!
//! The production application stays in the main `zotero-mcp` crate; this member
//! holds test-only binaries, harness code, and integration suites so that
//! test-only concerns do not blur the production CLI surface.

/// Integration test harness code.
///
/// Holds fixture lifecycle management, test-environment helpers, and shared
/// orchestration used by both read and write integration test suites.
pub mod harness;

/// Write-fixture guard for isolated write integration tests.
///
/// Provides a guard that creates isolated test collections and items at
/// runtime through the web API, with explicit async cleanup and best-effort
/// RAII cleanup on drop.
pub mod write_guard;

/// Shared test support utilities.
///
/// Holds common test helpers, assertion utilities, and shared fixtures used
/// across integration test suites.
pub mod support;
