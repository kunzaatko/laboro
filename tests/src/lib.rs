//! Test support library for ZoteroMCP integration tests.
//!
//! This crate is a workspace member dedicated to verification. It holds:
//! - Integration test harness code ([`harness`])
//! - The read-fixture helper binary (`zotero-mcp-test-helper`, fleshed out in task 4.4)
//! - The write-test guard (added in task 4.6)
//! - Shared test support code ([`support`])
//! - Integration test suites (read tests in 4.5, write tests in 4.7)
//!
//! The production application stays in the main `zotero-mcp` crate; this member
//! holds test-only binaries, harness code, and integration suites so that
//! test-only concerns do not blur the production CLI surface.

/// Integration test harness code.
///
/// This module will hold fixture lifecycle management, test-environment
/// helpers, and shared orchestration used by both read and write integration
/// test suites. Task 4.4 will add read-fixture bootstrap/cleanup logic here.
pub mod harness;

/// Shared test support utilities.
///
/// This module will hold common test helpers, assertion utilities, and shared
/// fixtures used across integration test suites. Tasks 4.5–4.7 will add the
/// actual test support code here.
pub mod support;
