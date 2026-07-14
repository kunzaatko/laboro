#![allow(dead_code)]

//! External service clients and transport adapters.
//!
//! Owns Zotero, Qdrant, and MinerU HTTP clients, normalizing transport concerns
//! to domain outputs. Must not contain domain logic or depend on MCP handlers.

/// Placeholder marker for the Zotero local API client.
#[derive(Debug)]
pub(crate) struct ZoteroLocalClient;
