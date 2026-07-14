//! Integration test harness for ZoteroMCP.
//!
//! This module provides fixture lifecycle management, test-environment helpers,
//! and shared orchestration used by both read and write integration test suites.
//!
//! ## Planned contents
//!
//! - **Read fixture bootstrap/cleanup** (task 4.4): the `read-tests-bootstrap`
//!   and `read-tests-cleanup` subcommands will use harness functions to create,
//!   refresh, and remove the seeded read collection.
//! - **Write-test guard** (task 4.6): a guard object that creates isolated
//!   write fixtures, supports explicit async cleanup, and performs best-effort
//!   RAII cleanup on drop.
//!
//! Currently a stub — implementation arrives in tasks 4.4 and 4.6.
