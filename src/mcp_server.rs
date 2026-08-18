//! Backward-compatible MCP server module facade.
//!
//! The concrete library-tools router boundary lives in [`crate::library_tools`]
//! and owns the eight baseline Zotero MCP handlers.

#[allow(unused_imports)]
pub use crate::library_tools::ZoteroMcpServer;

#[allow(dead_code)]
#[allow(unused_imports)]
pub(crate) use crate::library_tools::serve;

#[allow(unused_imports)]
pub(crate) use crate::library_tools::{
    AttachmentOperation, AttachmentSelectionMode, CollectionOperation, FulltextMode, ItemBundle, ItemOperation,
    PartialFailure, Relation, WriteOptions,
};
