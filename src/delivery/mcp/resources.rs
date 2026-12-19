//! MCP resources and server instructions.
//!
//! Documentation resources are generated from code constants ([`crate::semantic::docs`]) or the
//! Zotero schema ([`ItemTypeCatalog`], fetched once per process). Content resources (abstract,
//! document, pages, images) are served **only** from the MinerU result cache and never trigger
//! extraction: attachment key, then Zotero `md5`, then the cache key derived with the configured
//! MinerU options (the same derivation as extraction), then a ZIP member.

use std::path::Path;

use base64::Engine as _;
use rmcp::ErrorData as McpError;
use rmcp::model::{
    Implementation, ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource, ResourceContents,
    ResourceTemplate, ServerCapabilities, ServerConfig,
};

use crate::semantic::cache::{CacheError, CacheKey, MineruCache};
use crate::semantic::docs;
use crate::semantic::mineru::chunker::{self, ChunkingConfig};
use crate::semantic::mineru::{MineruConfig, document};
use crate::semantic::profiles::Profiles;
use crate::semantic::resource_uri::{self, ContentUri};
use crate::zotero::item_schema::ItemTypeCatalog;

use super::tools::ZoteroLibraryTools;

const POINT_SCHEMA_URI: &str = "laboro://docs/semantic/point-schema";
const FILTERING_URI: &str = "laboro://docs/semantic/filtering";
const RETRIEVAL_PROFILES_URI: &str = "laboro://docs/semantic/retrieval-profiles";
const ITEM_TYPES_URI: &str = "laboro://docs/zotero/item-types";
const FIELDS_PREFIX: &str = "laboro://docs/zotero/item-types/";
const FIELDS_SUFFIX: &str = "/fields";
const MARKDOWN: &str = "text/markdown";

const INSTRUCTIONS_HEAD: &str = "\
Zotero research assistant over one Zotero library.

- Native Zotero tools (`zotero_search_items`, `zotero_get_items`, `zotero_list_collections`, \
`zotero_list_tags`, `zotero_get_attachment_content`) search and read library metadata by keyword, key, \
collection or tag.
- `zotero_semantic_search` finds passages of indexed PDFs (or papers) by meaning or keywords. Prefer it for \
conceptual questions; prefer the native search for titles, authors and exact fields. It needs `laboro index \
sync` to have run.";

const INSTRUCTIONS_TAIL: &str = "\
- Cite a hit by its `item_key` and `pages`. Fetch the full record (title, creators, DOI, ...) with \
`zotero_get_items` using that key.
- Each hit carries `links`: `zotero://` links that open Zotero desktop on the user's machine (`item` selects \
the item, `pdf` opens the PDF, `pages` opens each page of the passage). Give the user the page link when \
you cite a passage, as a Markdown link. They are not MCP resources: you cannot read them.
- Each hit lists `resources`: `laboro://` URIs of its pages (Markdown text) and images. Read them with \
resources/read. \
Other content resources: `laboro://items/{item_key}/abstract` and \
`laboro://attachments/{attachment_key}/document`. They only read the extraction cache; a miss tells you \
to run `laboro index sync --item <key>`.
- Documentation resources: `laboro://docs/semantic/retrieval-profiles` (what each profile searches and \
returns), `laboro://docs/semantic/point-schema` (payload fields and which are indexed), \
`laboro://docs/semantic/filtering` (how each search filter maps to the payload, and pitfalls), \
`laboro://docs/zotero/item-types` and `laboro://docs/zotero/item-types/{item_type}/fields` (item types, \
their fields and creator types).
- Collection filters take collection keys, not names: find them with `zotero_list_collections`.
- The write tools (`zotero_write_*`) change the library; use them only when asked.";

/// Where and how the MinerU result cache is read (see [`crate::semantic::cache::CacheKey`]).
#[derive(Clone)]
pub(crate) struct DocumentStore {
    cache: MineruCache,
    tier: &'static str,
    ocr_mode: &'static str,
    chunking: ChunkingConfig,
}

impl DocumentStore {
    pub(crate) fn new(cache_dir: &Path, mineru: &MineruConfig, chunking: ChunkingConfig) -> Self {
        Self {
            cache: MineruCache::new(cache_dir),
            tier: mineru.tier.as_str(),
            ocr_mode: mineru.ocr_mode.as_str(),
            chunking,
        }
    }
}

impl DocumentStore {
    /// Whether the attachment has a cached extraction (`Some`) and its page count. Blocking: it
    /// reads the cached `structured_content.json`.
    pub(crate) fn cached_pages(&self, attachment_key: &str, md5: Option<&str>) -> Option<Option<u32>> {
        let key = CacheKey::derive(attachment_key, md5, Some(self.tier), self.ocr_mode);
        let structured = self.cache.read_structured_content(&key).ok()?;
        Some(crate::semantic::pages::result_pages(&structured))
    }
}

/// The server instructions: the fixed guidance with one line per configured retrieval profile.
pub(super) fn instructions(profiles: Option<&Profiles>) -> String {
    let mut out = format!("{INSTRUCTIONS_HEAD}\n");
    match profiles.and_then(|profiles| profiles.retrieval.as_ref()) {
        Some(retrieval) => {
            out.push_str("- Its `profile` input picks a retrieval profile:\n");
            for profile in retrieval.profiles.values() {
                let default = if profile.name == retrieval.default {
                    " (default)"
                } else {
                    ""
                };
                let description = profile.description.split_whitespace().collect::<Vec<_>>().join(" ");
                out.push_str(&format!("  - `{}`{default}: {description}\n", profile.name));
            }
        }
        None => out.push_str("- Semantic search is not configured on this server.\n"),
    }
    out.push_str(INSTRUCTIONS_TAIL);
    out
}

/// The initialize result: server info, instructions and the tools and resources capabilities.
pub(super) fn server_info(profiles: Option<&Profiles>) -> ServerConfig {
    ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_resources().build())
        .with_server_info(Implementation::from_build_env())
        .with_instructions(instructions(profiles))
}

pub(super) fn list() -> ListResourcesResult {
    let doc = |uri: &str, name: &str, description: &str| -> Resource {
        Resource::new(uri, name).with_description(description).with_mime_type(MARKDOWN)
    };
    ListResourcesResult::with_all_items(vec![
        doc(
            RETRIEVAL_PROFILES_URI,
            "semantic-retrieval-profiles",
            "The configured retrieval profiles of zotero_semantic_search: what each searches, returns and costs",
        ),
        doc(POINT_SCHEMA_URI, "semantic-point-schema", "Qdrant payload fields of the semantic index"),
        doc(FILTERING_URI, "semantic-filtering", "How zotero_semantic_search filters map to the payload"),
        doc(ITEM_TYPES_URI, "zotero-item-types", "Zotero item types with labels"),
    ])
}

pub(super) fn templates() -> ListResourceTemplatesResult {
    let template = |uri: &str, name: &str, description: &str, mime: Option<&str>| {
        let template = ResourceTemplate::new(uri, name).with_description(description);
        match mime {
            Some(mime) => template.with_mime_type(mime),
            None => template,
        }
    };
    ListResourceTemplatesResult::with_all_items(vec![
        template(
            "laboro://docs/zotero/item-types/{item_type}/fields",
            "zotero-item-type-fields",
            "Fields (with base fields) and creator types of one Zotero item type",
            Some(MARKDOWN),
        ),
        template(
            "laboro://items/{item_key}/abstract",
            "item-abstract",
            "The abstract (abstractNote) of a Zotero item",
            Some("text/plain"),
        ),
        template(
            "laboro://attachments/{attachment_key}/document",
            "attachment-document",
            "Full extracted Markdown of a PDF attachment (from the extraction cache)",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/pages/{page}",
            "attachment-page",
            "Markdown text of one page (1-based) of an extracted PDF attachment",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/images/{image_name}",
            "attachment-image",
            "An image extracted from a PDF attachment (png, jpg, gif or webp)",
            None,
        ),
    ])
}

fn markdown(uri: &str, text: String) -> ResourceContents {
    ResourceContents::text(text, uri).with_mime_type(MARKDOWN)
}

/// The mime type of an extracted image by extension; `None` when unsupported.
fn image_mime(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// An image name must be one safe path segment.
fn valid_image_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && !name.contains("..")
}

fn blocking_error(error: tokio::task::JoinError) -> McpError {
    McpError::internal_error(format!("cache read failed: {error}"), None)
}

impl ZoteroLibraryTools {
    /// `resources/read`.
    pub(super) async fn read_resource_uri(&self, uri: &str) -> Result<ReadResourceResult, McpError> {
        let contents = match uri {
            RETRIEVAL_PROFILES_URI => markdown(uri, docs::retrieval_profiles_markdown(&self.profiles())),
            POINT_SCHEMA_URI => markdown(uri, docs::point_schema_markdown()),
            FILTERING_URI => markdown(uri, docs::filtering_markdown()),
            ITEM_TYPES_URI => markdown(uri, self.item_types().await?.list_markdown()),
            _ => {
                if let Some(item_type) =
                    uri.strip_prefix(FIELDS_PREFIX).and_then(|rest| rest.strip_suffix(FIELDS_SUFFIX))
                {
                    let catalog = self.item_types().await?;
                    let text = catalog.fields_markdown(item_type).ok_or_else(|| {
                        McpError::resource_not_found(
                            format!("unknown item type {item_type:?}; read {ITEM_TYPES_URI} for the valid names"),
                            None,
                        )
                    })?;
                    markdown(uri, text)
                } else if let Some(content) = resource_uri::parse(uri) {
                    self.read_content(uri, content).await?
                } else {
                    return Err(McpError::resource_not_found(format!("unknown resource {uri}"), None));
                }
            }
        };
        Ok(ReadResourceResult::new(vec![contents]))
    }

    /// The Zotero item-type catalog, fetched on first use and cached for the process.
    pub(super) async fn item_types(&self) -> Result<&ItemTypeCatalog, McpError> {
        self.schema
            .get_or_try_init(|| async {
                let bytes = self.driver.fetch_schema().await.map_err(|error| {
                    McpError::internal_error(format!("could not load the Zotero schema: {error}"), None)
                })?;
                ItemTypeCatalog::parse(&bytes).map_err(|error| {
                    McpError::internal_error(format!("the Zotero schema is not valid JSON: {error}"), None)
                })
            })
            .await
    }

    async fn read_content(&self, uri: &str, content: ContentUri) -> Result<ResourceContents, McpError> {
        match content {
            ContentUri::Abstract(item_key) => {
                let item = self.item_json(&item_key).await?;
                let text = item.pointer("/data/abstractNote").and_then(|value| value.as_str()).unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(McpError::resource_not_found(format!("item {item_key} has no abstract"), None));
                }
                Ok(ResourceContents::text(text, uri))
            }
            ContentUri::Document(attachment) => {
                let bytes = self.cached_member(&attachment, "markdown.md".to_owned()).await?;
                let text = String::from_utf8(bytes)
                    .map_err(|_| McpError::internal_error("markdown.md in the cached result is not UTF-8", None))?;
                Ok(markdown(uri, text))
            }
            ContentUri::Page(attachment, page) => {
                let number: usize = page.parse().ok().filter(|number| *number >= 1).ok_or_else(|| {
                    McpError::invalid_params(format!("page must be a positive integer, got {page:?}"), None)
                })?;
                let key = self.cache_key(&attachment).await?;
                let cache = self.documents()?.cache.clone();
                let bytes = tokio::task::spawn_blocking(move || cache.read_structured_content(&key))
                    .await
                    .map_err(blocking_error)?
                    .map_err(|error| cache_error(&attachment, error))?;
                let parsed = document::parse(&bytes).map_err(|error| {
                    McpError::internal_error(format!("cached result of {attachment} is unusable: {error}"), None)
                })?;
                let wanted = number - 1;
                let found = parsed.pages.iter().find(|page| usize::try_from(page.page_idx) == Ok(wanted));
                let page = found.ok_or_else(|| {
                    let last = parsed.pages.last().map_or(0, |page| page.page_idx + 1);
                    McpError::resource_not_found(
                        format!("page {number} not found; {attachment} has pages 1 to {last}"),
                        None,
                    )
                })?;
                Ok(markdown(uri, chunker::page_markdown(page, &self.documents()?.chunking)))
            }
            ContentUri::Fulltext(_) | ContentUri::Outline(_) | ContentUri::Section(..) => {
                Err(McpError::resource_not_found(format!("unknown resource {uri}"), None))
            }
            ContentUri::Image(attachment, name) => {
                if !valid_image_name(&name) {
                    return Err(McpError::invalid_params(
                        "image name must not be empty or contain `/`, `\\` or `..`",
                        None,
                    ));
                }
                let mime = image_mime(&name).ok_or_else(|| {
                    McpError::invalid_params("image name must end in .png, .jpg, .jpeg, .gif or .webp", None)
                })?;
                let bytes = self.cached_member(&attachment, format!("images/{name}")).await?;
                let blob = base64::engine::general_purpose::STANDARD.encode(bytes);
                Ok(ResourceContents::blob(blob, uri).with_mime_type(mime))
            }
        }
    }

    fn documents(&self) -> Result<&DocumentStore, McpError> {
        self.documents.as_ref().ok_or_else(|| {
            McpError::internal_error("document resources are not configured (no MinerU cache for this server)", None)
        })
    }

    async fn item_json(&self, key: &str) -> Result<serde_json::Value, McpError> {
        let item = self.read_service()?.get_item(key).await.map_err(super::tools::map_read_error)?;
        serde_json::to_value(&item.data)
            .map_err(|error| McpError::internal_error(format!("item {key} is not serializable: {error}"), None))
    }

    /// Cache key of an attachment's extraction: Zotero `md5` plus the configured MinerU options.
    async fn cache_key(&self, attachment_key: &str) -> Result<CacheKey, McpError> {
        let store = self.documents()?;
        let item = self.item_json(attachment_key).await?;
        if item.pointer("/data/itemType").and_then(|value| value.as_str()) != Some("attachment") {
            return Err(McpError::invalid_params(format!("{attachment_key} is not an attachment"), None));
        }
        let md5 = item
            .pointer("/data/md5")
            .and_then(|value| value.as_str())
            .filter(|md5| !md5.is_empty())
            .map(str::to_ascii_lowercase);
        Ok(CacheKey::derive(attachment_key, md5.as_deref(), Some(store.tier), store.ocr_mode))
    }

    /// Reads one ZIP member of the attachment's cached extraction; never extracts.
    async fn cached_member(&self, attachment: &str, member: String) -> Result<Vec<u8>, McpError> {
        let key = self.cache_key(attachment).await?;
        let cache = self.documents()?.cache.clone();
        tokio::task::spawn_blocking(move || cache.read_member(&key, &member))
            .await
            .map_err(blocking_error)?
            .map_err(|error| cache_error(attachment, error))
    }
}

/// Maps a cache failure; a missing entry suggests running the index.
fn cache_error(attachment: &str, error: CacheError) -> McpError {
    match error {
        CacheError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => McpError::resource_not_found(
            format!(
                "attachment {attachment} has no cached extraction; run `laboro index sync --item {attachment}` \
                 (resources never trigger extraction)"
            ),
            None,
        ),
        CacheError::MissingMember(name) => {
            McpError::resource_not_found(format!("the extraction of {attachment} has no {name}"), None)
        }
        other => McpError::internal_error(format!("cached extraction of {attachment} is unusable: {other}"), None),
    }
}
