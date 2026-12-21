//! MCP resources and server instructions.
//!
//! Documentation resources are generated from code constants ([`crate::semantic::docs`]) or the
//! Zotero schema ([`ItemTypeCatalog`], fetched once per process). Attachment resources (outline,
//! sections, pages, document, images) read the MinerU result cache through [`super::reading`], which
//! `zotero_read_document` shares, and never trigger extraction; `fulltext` is Zotero's.

use base64::Engine as _;
use rmcp::ErrorData as McpError;
use rmcp::model::{
    Implementation, ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource, ResourceContents,
    ResourceTemplate, ServerCapabilities, ServerConfig,
};

use crate::semantic::docs;
use crate::semantic::resource_uri::{self, ContentUri};
use crate::semantic::search::SearchError;
use crate::semantic::search::Searcher;
use crate::zotero::item_schema::ItemTypeCatalog;

use super::reading::{self, Part, PartText, Resolved};
use super::tools::ZoteroLibraryTools;

const POINT_SCHEMA_URI: &str = "laboro://docs/semantic/point-schema";
const FILTERING_URI: &str = "laboro://docs/semantic/filtering";
const RETRIEVAL_PROFILES_URI: &str = "laboro://docs/semantic/retrieval-profiles";
const ITEM_TYPES_URI: &str = "laboro://docs/zotero/item-types";
const FIELDS_PREFIX: &str = "laboro://docs/zotero/item-types/";
const FIELDS_SUFFIX: &str = "/fields";
const FACETS_PREFIX: &str = "laboro://search/facets/";
const MARKDOWN: &str = "text/markdown";

const INSTRUCTIONS_TITLE: &str = "Zotero research assistant over one Zotero library.";

pub(super) const INSTRUCTIONS_SCOPE: &str = "\
The library is limited to a set of collections for this session: items and collections outside it do not \
exist here. Use the tools as usual.";

const INSTRUCTIONS_HEAD: &str = "\
- Native Zotero tools (`zotero_search_items`, `zotero_get_items`, `zotero_list_collections`, \
`zotero_list_tags`) search and read library metadata by keyword, key, collection or tag. Items come as \
summaries with their PDF attachments; `zotero_get_items` takes many keys in one call.
- `zotero_semantic_search` finds passages of indexed PDFs (or papers) by meaning or keywords. Prefer it for \
conceptual questions; prefer the native search for titles, authors and exact fields. It needs `laboro index \
sync` to have run.";

const INSTRUCTIONS_TAIL: &str = "\
- Cite a hit by its `item_key` and `pages`. Fetch the full record (title, creators, DOI, ...) with \
`zotero_get_items` using that key.
- Each hit carries `links`: `zotero://` links that open Zotero desktop on the user's machine (`item` selects \
the item, `pdf` opens the PDF, `pages` opens each page of the passage). Give the user the page link when \
you cite a passage, as a Markdown link. They are not MCP resources: you cannot read them.
- Read documents in layers, cheapest first, with `zotero_read_document` or resources/read on the same \
`laboro://` URIs: a chunk hit's `section` (the section holding the passage) and `resources` (its pages and \
images); a document hit's `attachments[].outline`. The outline (`laboro://attachments/{key}/sections`) lists \
every section by position (`2.3`) with pages, size in tokens and characters and its images, tables and \
equations, and gives the size of the whole `document` and of Zotero's `fulltext`. A section returns its own \
text and its subsections' summaries; descend explicitly. Read the whole document only when you need it. \
Images in returned Markdown are `laboro://.../images/...` links you can read.
- One read returns at most a fixed number of characters; a longer one is cut at a paragraph and ends with \
how to continue (`offset` for the tool, a `?offset=N` URI for resources). Reads use the extraction cache \
only; a miss tells you to run `laboro index sync --item <key>`. `laboro://items/{item_key}/abstract` reads an \
abstract.
- Documentation resources: `laboro://docs/semantic/retrieval-profiles` (what each profile searches and \
returns), `laboro://docs/semantic/point-schema` (payload fields and which are indexed), \
`laboro://docs/semantic/filtering` (the `filter` fields, conditions, examples and caveats), \
`laboro://search/facets/{field}` (the values of a filter field in the index, with counts), \
`laboro://docs/zotero/item-types` and `laboro://docs/zotero/item-types/{item_type}/fields` (item types, \
their fields and creator types).
- Collection filters take collection keys, not names: `zotero_list_collections` returns the whole tree.
- The write tools (`zotero_write_*`) change the library; use them only when asked.";

/// The server instructions: the fixed guidance with one line per configured retrieval profile,
/// or why semantic search cannot run, and whether the library is limited to collections.
pub(super) fn instructions(semantic: Result<&Searcher, &str>, scoped: bool) -> String {
    let mut out = format!("{INSTRUCTIONS_TITLE}\n\n");
    if scoped {
        out.push_str(&format!("{INSTRUCTIONS_SCOPE}\n\n"));
    }
    out.push_str(&format!("{INSTRUCTIONS_HEAD}\n"));
    match semantic.map(|searcher| (searcher.profiles().retrieval.as_ref(), searcher.unavailable())) {
        Ok((Some(retrieval), unavailable)) => {
            out.push_str("- Its `profile` input picks a retrieval profile:\n");
            for profile in retrieval.profiles.values() {
                let default = if profile.name == retrieval.default {
                    " (default)"
                } else {
                    ""
                };
                let description = profile.description.split_whitespace().collect::<Vec<_>>().join(" ");
                let blocked = unavailable
                    .get(&profile.name)
                    .map(|reason| format!(" Unavailable until the user fixes it: {reason}."))
                    .unwrap_or_default();
                out.push_str(&format!("  - `{}`{default}: {description}{blocked}\n", profile.name));
            }
        }
        Ok((None, _)) => out.push_str("- Semantic search is not configured on this server.\n"),
        Err(reason) => out.push_str(&format!("- Semantic search cannot run: {reason}.\n")),
    }
    out.push_str(INSTRUCTIONS_TAIL);
    out
}

/// The initialize result: server info, instructions and the tools and resources capabilities.
pub(super) fn server_info(semantic: Result<&Searcher, &str>, scoped: bool) -> ServerConfig {
    ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_resources().build())
        .with_server_info(Implementation::from_build_env())
        .with_instructions(instructions(semantic, scoped))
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
        doc(
            FILTERING_URI,
            "semantic-filtering",
            "The filter of zotero_semantic_search: structure, fields, conditions, examples and caveats",
        ),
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
            "laboro://search/facets/{field}{?profile}",
            "search-facets",
            "The values of a keyword or integer filter field (such as tags, collections, item_type or year) in the \
             index of a retrieval profile (default: the default profile), with their counts: papers when the index \
             holds document points, else passages",
            Some("application/json"),
        ),
        template(
            "laboro://items/{item_key}/abstract",
            "item-abstract",
            "The abstract (abstractNote) of a Zotero item",
            Some("text/plain"),
        ),
        template(
            "laboro://attachments/{attachment_key}/sections{?offset}",
            "attachment-outline",
            "Outline of an extracted PDF attachment: every section's position, heading, pages, size (tokens and \
             characters) and its images, tables and equations, with the sizes of the document and of Zotero's full \
             text; no body text. Read it before reading more",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/sections/{section}{?offset}",
            "attachment-section",
            "One section by its outline position (`2.3`; `0` is the text before the first heading): its own Markdown, \
             then the summaries of its subsections",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/pages/{page}{?offset}",
            "attachment-page",
            "Markdown of one page (1-based) of an extracted PDF attachment",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/document{?offset}",
            "attachment-document",
            "The whole extracted Markdown of a PDF attachment; the outline gives its size",
            Some(MARKDOWN),
        ),
        template(
            "laboro://attachments/{attachment_key}/fulltext{?offset}",
            "attachment-fulltext",
            "Zotero's own full text of an attachment (plain text); the outline gives its size",
            Some("text/plain"),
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
                } else if let Some(rest) = uri.strip_prefix(FACETS_PREFIX) {
                    self.read_facets(uri, rest).await?
                } else if let Some((content, offset)) = resource_uri::parse_with_offset(uri) {
                    self.read_content(uri, content, offset).await?
                } else {
                    return Err(McpError::resource_not_found(format!("unknown resource {uri}"), None));
                }
            }
        };
        Ok(ReadResourceResult::new(vec![contents]))
    }

    /// `laboro://search/facets/{field}{?profile}`, `rest` being what follows the prefix.
    async fn read_facets(&self, uri: &str, rest: &str) -> Result<ResourceContents, McpError> {
        let (field, query) = rest.split_once('?').map_or((rest, None), |(field, query)| (field, Some(query)));
        let profile = match query {
            None => None,
            Some(query) => Some(query.strip_prefix("profile=").filter(|name| !name.is_empty()).ok_or_else(|| {
                McpError::invalid_params(format!("unknown query {query:?}; the only parameter is profile=NAME"), None)
            })?),
        };
        let searcher = self.semantic.as_ref().map_err(|message| McpError::invalid_params(message.clone(), None))?;
        let scope = self.scope_set().await?;
        let collections: Option<Vec<String>> = scope.as_ref().map(|set| set.collections().cloned().collect());
        let mut facets =
            searcher.facets(field, profile, collections.as_deref()).await.map_err(|error| match error {
                SearchError::NotFacetable {
                    ..
                }
                | SearchError::UnknownProfile {
                    ..
                } => McpError::invalid_params(error.to_string(), None),
                SearchError::CollectionMissing {
                    ..
                } => McpError::resource_not_found(error.to_string(), None),
                _ => McpError::internal_error(error.to_string(), None),
            })?;
        // Items in scope may also be in collections outside it.
        if let Some(set) = scope.as_deref() {
            facets.values.retain(|facet| {
                facet.value.as_str().is_none_or(|key| field != "collections" || set.has_collection(key))
            });
        }
        let text = serde_json::to_string_pretty(&facets)
            .map_err(|error| McpError::internal_error(format!("could not serialize the facets: {error}"), None))?;
        Ok(ResourceContents::text(text, uri).with_mime_type("application/json"))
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

    /// A content resource; text resources are cut at the response limit and continue at `offset`.
    async fn read_content(&self, uri: &str, content: ContentUri, offset: usize) -> Result<ResourceContents, McpError> {
        let (attachment_key, part) = match content {
            ContentUri::Abstract(item_key) => {
                let item = self.scoped_item(&self.read_service()?, &item_key).await?;
                let item = serde_json::to_value(&item.data.data).unwrap_or_default();
                let text = item.get("abstractNote").and_then(|value| value.as_str()).unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(McpError::resource_not_found(format!("item {item_key} has no abstract"), None));
                }
                return Ok(ResourceContents::text(text, uri));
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
                let resolved = self.attachment(&attachment).await?;
                let bytes = self.cached_member(&resolved, format!("images/{name}")).await?;
                let blob = base64::engine::general_purpose::STANDARD.encode(bytes);
                return Ok(ResourceContents::blob(blob, uri).with_mime_type(mime));
            }
            ContentUri::Document(attachment) => (attachment, Part::Document),
            ContentUri::Fulltext(attachment) => (attachment, Part::Fulltext),
            ContentUri::Outline(attachment) => (attachment, Part::Outline),
            ContentUri::Section(attachment, section) => (attachment, Part::Section(section)),
            ContentUri::Page(attachment, page) => {
                let number: u32 = page.parse().ok().filter(|number| *number >= 1).ok_or_else(|| {
                    McpError::invalid_params(format!("page must be a positive integer, got {page:?}"), None)
                })?;
                (attachment, Part::Pages(number, number))
            }
        };
        if part != Part::Fulltext {
            self.documents()?;
        }
        let resolved = self.attachment(&attachment_key).await?;
        let text = match self.part_text(&resolved, &part).await? {
            PartText::Text(text) => text,
            PartText::Missing(reason) => return Err(McpError::resource_not_found(reason, None)),
        };
        let limit = self.max_response_chars;
        let excerpt = reading::excerpt(&text, offset, limit)
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        let base = uri.split_once('?').map_or(uri, |(base, _)| base);
        let body = excerpt.render(limit, |next| format!("`{}`", resource_uri::with_offset(base, next)));
        let mime = if part == Part::Fulltext {
            "text/plain"
        } else {
            MARKDOWN
        };
        Ok(ResourceContents::text(body, uri).with_mime_type(mime))
    }

    /// The attachment a resource names; a regular item without a PDF is not found.
    async fn attachment(&self, key: &str) -> Result<Resolved, McpError> {
        self.resolve_attachment(key).await?.map_err(|reason| McpError::resource_not_found(reason, None))
    }
}
