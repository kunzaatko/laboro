//! Reading extracted documents: the parts `zotero_read_document` and the attachment resources
//! share.
//!
//! An attachment's extraction is read **only** from the MinerU result cache (attachment key, then
//! Zotero `md5`, then the cache key derived with the configured MinerU options) and never
//! triggers one. Its Markdown is MinerU's `markdown.md` with image links rewritten to resource URIs;
//! the outline, sections and pages are slices of it ([`outline`]). The tool and the resources
//! produce the same full text of a part and cut it with [`excerpt`]; they differ only in how
//! the continuation is named.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use rmcp::ErrorData as McpError;

use crate::semantic::cache::{CacheError, CacheKey, MineruCache};
use crate::semantic::mineru::outline::{self, Counts, Outline, Section};
use crate::semantic::mineru::{MineruConfig, document};
use crate::semantic::profiles::Level;
use crate::semantic::resource_uri;
use crate::semantic::search::{HitAttachment, SearchHit};
use crate::zotero::Item;

use super::tools::ZoteroLibraryTools;

/// Extractions kept in memory, most recently loaded last.
const RECENT_EXTRACTIONS: usize = 4;

/// Characters a response keeps free for the continuation notices.
const NOTICE_RESERVE: usize = 300;

/// Where a section's own text ends and the summaries of its subsections start.
pub(crate) const SUBSECTIONS_MARK: &str = "\n\n---\n\n**Subsections**";

/// One cached extraction, ready to be read.
#[derive(Debug)]
pub(crate) struct Extraction {
    /// MinerU's Markdown with image links rewritten to resource URIs.
    pub(crate) markdown: String,
    pub(crate) outline: Outline,
}

/// Why a cached extraction could not be read.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadError {
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error("its structured_content.json is unusable: {0}")]
    Structured(String),
    #[error("its markdown.md is not UTF-8")]
    NotUtf8,
}

/// Recently read extractions by cache key, oldest first.
type Recent = VecDeque<(String, Arc<Extraction>)>;

/// Where and how the MinerU result cache is read (see [`crate::semantic::cache::CacheKey`]), with
/// the last few extractions read.
#[derive(Clone)]
pub(crate) struct DocumentStore {
    cache: MineruCache,
    tier: &'static str,
    ocr_mode: &'static str,
    recent: Arc<Mutex<Recent>>,
}

impl DocumentStore {
    pub(crate) fn new(cache_dir: &Path, mineru: &MineruConfig) -> Self {
        Self {
            cache: MineruCache::new(cache_dir),
            tier: mineru.tier.as_str(),
            ocr_mode: mineru.ocr_mode.as_str(),
            recent: Arc::default(),
        }
    }

    /// The cache key of an attachment's extraction with the configured MinerU options.
    pub(crate) fn key(&self, attachment_key: &str, md5: Option<&str>) -> CacheKey {
        CacheKey::derive(attachment_key, md5, Some(self.tier), self.ocr_mode)
    }

    /// Reads one ZIP member of a cached extraction. Blocking.
    pub(crate) fn member(&self, key: &CacheKey, name: &str) -> Result<Vec<u8>, CacheError> {
        self.cache.read_member(key, name)
    }

    /// Whether the attachment has a valid cached extraction. Blocking.
    pub(crate) fn is_cached(&self, attachment_key: &str, md5: Option<&str>) -> bool {
        self.cache.contains(&self.key(attachment_key, md5)).unwrap_or(false)
    }

    /// Whether the attachment has a cached extraction (`Some`) and its page count. Blocking: it
    /// reads the cached `structured_content.json`.
    pub(crate) fn cached_pages(&self, attachment_key: &str, md5: Option<&str>) -> Option<Option<u32>> {
        let structured = self.cache.read_structured_content(&self.key(attachment_key, md5)).ok()?;
        Some(crate::semantic::pages::result_pages(&structured))
    }

    /// The attachment's extraction from the cache, parsed once and kept for the next reads.
    /// Blocking.
    pub(crate) fn load(&self, attachment_key: &str, md5: Option<&str>) -> Result<Arc<Extraction>, LoadError> {
        let key = self.key(attachment_key, md5);
        let id = key.hex().to_owned();
        if let Some(found) = self.recent.lock().ok().and_then(|recent| {
            recent.iter().find(|(cached, _)| *cached == id).map(|(_, extraction)| Arc::clone(extraction))
        }) {
            return Ok(found);
        }
        let structured = self.cache.read_structured_content(&key)?;
        let parsed = document::parse(&structured).map_err(|error| LoadError::Structured(error.to_string()))?;
        let markdown =
            String::from_utf8(self.cache.read_member(&key, "markdown.md")?).map_err(|_| LoadError::NotUtf8)?;
        let markdown = resource_uri::link_images(&markdown, attachment_key);
        let extraction = Arc::new(Extraction {
            outline: outline::build(&parsed, &markdown),
            markdown,
        });
        if let Ok(mut recent) = self.recent.lock() {
            if recent.len() >= RECENT_EXTRACTIONS {
                recent.pop_front();
            }
            recent.push_back((id, Arc::clone(&extraction)));
        }
        Ok(extraction)
    }
}

/// What one read returns of an attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    /// The heading tree with sizes, no body text.
    Outline,
    /// One section's own text and its subsections' summaries.
    Section(String),
    /// Pages `start..=end`, 1-based.
    Pages(u32, u32),
    /// The figures and tables with their captions and images.
    Figures,
    /// The whole extracted Markdown.
    Document,
    /// Zotero's full text.
    Fulltext,
}

/// The attachment a key reads.
pub(crate) struct Resolved {
    pub(crate) key: String,
    pub(crate) md5: Option<String>,
}

/// The full text of a part, or why there is none (a normal state, such as no PDF or no Zotero full
/// text).
pub(crate) enum PartText {
    Text(String),
    Missing(String),
}

/// A window of a part's text: `offset..end` of `total` characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Excerpt<'a> {
    pub(crate) text: &'a str,
    pub(crate) offset: usize,
    pub(crate) end: usize,
    pub(crate) total: usize,
}

impl Excerpt<'_> {
    /// Where the next read starts; `None` at the end.
    pub(crate) fn next_offset(&self) -> Option<usize> {
        (self.end < self.total).then_some(self.end)
    }

    /// The excerpt with its notices: where it continues from and, when cut, how to read on
    /// (`continue_with` names the continuation of an offset).
    pub(crate) fn render(&self, limit: usize, continue_with: impl Fn(usize) -> String) -> String {
        let mut out = String::with_capacity(self.text.len() + NOTICE_RESERVE);
        if self.offset > 0 {
            out.push_str(&format!("[Continued at character {} of {}.]\n\n", self.offset, self.total));
        }
        match self.next_offset() {
            // The blank lines before a cut are the notice's separator.
            Some(_) => out.push_str(self.text.trim_end()),
            None => out.push_str(self.text),
        }
        if let Some(next) = self.next_offset() {
            out.push_str(&format!(
                "\n\n[Cut at character {next} of {}: one response holds at most {limit} characters. Continue with \
                 {}.]",
                self.total,
                continue_with(next)
            ));
        }
        out
    }
}

/// The offset lies past the end of the text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("offset {offset} is past the end ({total} characters)")]
pub(crate) struct PastTheEnd {
    pub(crate) offset: usize,
    pub(crate) total: usize,
}

/// The window of `text` from character `offset` that fits a response of `limit` characters with its
/// notices. A cut ends at the last blank line (a block boundary) in the second half of the window,
/// else the last line break there, else the last whitespace, else at the window's end.
pub(crate) fn excerpt(text: &str, offset: usize, limit: usize) -> Result<Excerpt<'_>, PastTheEnd> {
    let total = text.chars().count();
    if offset > total {
        return Err(PastTheEnd {
            offset,
            total,
        });
    }
    let byte_at = |text: &str, chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(index, _)| index);
    let rest = text.get(byte_at(text, offset)..).unwrap_or_default();
    let budget = limit.saturating_sub(NOTICE_RESERVE).max(1);
    if total - offset <= budget {
        return Ok(Excerpt {
            text: rest,
            offset,
            end: total,
            total,
        });
    }
    let window = rest.get(..byte_at(rest, budget)).unwrap_or(rest);
    let half = window.len() / 2;
    let after = |found: Option<(usize, &str)>| found.map(|(index, cut)| index + cut.len()).filter(|cut| *cut > half);
    let cut = after(window.rmatch_indices("\n\n").next())
        .or_else(|| after(window.rmatch_indices('\n').next()))
        .or_else(|| after(window.rmatch_indices(char::is_whitespace).next()))
        .unwrap_or(window.len());
    let shown = window.get(..cut).unwrap_or(window);
    Ok(Excerpt {
        text: shown,
        offset,
        end: offset + shown.chars().count(),
        total,
    })
}

/// `≈N tokens` for `chars` characters (a token is about four characters).
fn size(chars: usize) -> String {
    format!("≈{} tokens", chars.div_ceil(4))
}

/// `2 images, 1 table, 3 equations`; `None` when there are none.
fn counted(counts: Counts) -> Option<String> {
    let parts: Vec<String> = [(counts.images, "image"), (counts.tables, "table"), (counts.equations, "equation")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| {
            format!(
                "{count} {noun}{}",
                if count == 1 {
                    ""
                } else {
                    "s"
                }
            )
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn page_span(pages: Option<(u32, u32)>) -> Option<String> {
    pages.map(|(from, to)| {
        if from == to {
            format!("p. {from}")
        } else {
            format!("pp. {from}–{to}")
        }
    })
}

/// Characters of `range` in `markdown`.
fn chars_of(markdown: &str, range: std::ops::Range<usize>) -> usize {
    markdown.get(range).map_or(0, |text| text.chars().count())
}

/// The summary line of a section in the outline and in its parent's subsection list.
fn summary_line(extraction: &Extraction, section: &Section) -> String {
    let heading = section.heading.as_deref().unwrap_or("(before the first heading)");
    let mut facts: Vec<String> = page_span(section.pages).into_iter().collect();
    let whole = size(chars_of(&extraction.markdown, section.whole()));
    facts.push(if section.children.is_empty() {
        whole
    } else {
        format!("{whole} (own text {})", size(chars_of(&extraction.markdown, section.own.clone())))
    });
    facts.extend(counted(section.counts));
    format!("`{}` {heading} — {}", section.position, facts.join(" · "))
}

/// The outline: sizes of the document and of Zotero's full text, then the heading tree.
pub(crate) fn outline_markdown(
    attachment_key: &str,
    extraction: &Extraction,
    fulltext_chars: Option<usize>,
    limit: usize,
) -> String {
    let outline = &extraction.outline;
    let mut document = vec![size(extraction.markdown.chars().count()), format!("{} pages", outline.pages.len())];
    document.extend(counted(outline.counts));
    let fulltext = fulltext_chars.map_or_else(|| "none in Zotero".to_owned(), size);
    let mut out = format!(
        "# Outline of attachment {attachment_key}\n\n\
         - Document (MinerU Markdown, `{document_uri}`): {document}\n\
         - Zotero full text (`{fulltext_uri}`): {fulltext}\n\
         - Figures and tables with captions and images: `{figures_uri}`\n\
         - A section (`{sections}/{{position}}`) returns its own text and the summaries of its subsections; \
         read deeper sections explicitly. Pages: `{pages}/{{page}}`. Sizes count a section with its \
         subsections; one response holds at most ≈{tokens} tokens, longer reads end with a continuation.\n\n\
         ## Sections\n",
        document_uri = resource_uri::document_uri(attachment_key),
        document = document.join(" · "),
        fulltext_uri = resource_uri::fulltext_uri(attachment_key),
        figures_uri = resource_uri::figures_uri(attachment_key),
        tokens = limit.div_ceil(4),
        sections = resource_uri::outline_uri(attachment_key),
        pages = format_args!("laboro://attachments/{attachment_key}/pages"),
    );
    for section in &outline.sections {
        out.push('\n');
        out.push_str(&"  ".repeat(section.level));
        out.push_str("- ");
        out.push_str(&summary_line(extraction, section));
    }
    if outline.sections.is_empty() {
        out.push_str("\nThe extraction has no text.");
    }
    out
}

/// A section's own text, then its subsections' summaries; `None` for an unknown position.
pub(crate) fn section_markdown(attachment_key: &str, extraction: &Extraction, position: &str) -> Option<String> {
    let section = extraction.outline.section(position)?;
    let mut out = extraction.markdown.get(section.own.clone()).unwrap_or_default().to_owned();
    if !section.children.is_empty() {
        out.push_str(&format!(
            "{SUBSECTIONS_MARK} of `{position}` (read each with `{}`):\n",
            resource_uri::section_uri(attachment_key, "{position}")
        ));
        for child in section.children.iter().filter_map(|child| extraction.outline.sections.get(*child)) {
            out.push_str("\n- ");
            out.push_str(&summary_line(extraction, child));
        }
    }
    Some(out)
}

/// The figures, charts and tables of the extraction: kind, page, caption and image link.
pub(crate) fn figures_markdown(attachment_key: &str, extraction: &Extraction) -> String {
    let figures = &extraction.outline.figures;
    let mut out = format!("# Figures and tables of attachment {attachment_key}\n");
    for figure in figures {
        let caption = if figure.caption.is_empty() {
            "(no caption)"
        } else {
            figure.caption.as_str()
        };
        out.push_str(&format!("\n- {} · p. {} · {caption}", figure.kind, figure.page));
        if let Some(uri) = figure.image.as_deref().and_then(|image| resource_uri::image_uri(attachment_key, image)) {
            out.push_str(&format!(" · `{uri}`"));
        }
    }
    if figures.is_empty() {
        out.push_str("\nThe extraction has no figures or tables.");
    }
    out
}

/// What a `pages` read returned: the text, the pages it holds and where to read on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PagesRead {
    pub(crate) text: String,
    /// First and last page the text holds (the last possibly in part).
    pub(crate) pages: (u32, u32),
    /// Characters of the text without its notices.
    pub(crate) total_chars: usize,
    /// A cut page: the character the text starts at, and where it continues.
    pub(crate) offset: usize,
    pub(crate) next_offset: Option<usize>,
    /// The next page to read, when the range goes on.
    pub(crate) next_page: Option<u32>,
}

/// Reads pages `start..=end` whole while they fit a response of `limit` characters. A first page
/// longer than that, or a read with `offset` (its continuation), returns that page alone, cut by
/// characters from `offset`. A page's text is never split otherwise, so a continuation cannot skip
/// any of it.
pub(crate) fn read_pages(
    extraction: &Extraction,
    (start, end): (u32, u32),
    offset: usize,
    limit: usize,
) -> Result<PagesRead, String> {
    pages_markdown(extraction, start, end)?;
    let page = |number: u32| pages_markdown(extraction, number, number);
    let budget = limit.saturating_sub(NOTICE_RESERVE).max(1);
    let mut text = String::new();
    let mut last = None;
    if offset == 0 {
        for number in start..=end {
            let next = page(number)?;
            if text.chars().count() + next.chars().count() > budget {
                break;
            }
            text.push_str(&next);
            last = Some(number);
        }
    }
    let after = |last: u32| (last < end).then_some(last + 1);
    let Some(last) = last else {
        // The first page alone is too long, or this continues it.
        let whole = page(start)?;
        let window = excerpt(&whole, offset, limit).map_err(|error| error.to_string())?;
        let next_page = window.next_offset().is_none().then(|| after(start)).flatten();
        let mut text = window.render(limit, |next| format!("`pages.start` = {start} and `offset` = {next}"));
        if let Some(next) = next_page {
            text.push_str(&format!("\n\n[Page {start} ends here; continue with `pages.start` = {next}.]"));
        }
        return Ok(PagesRead {
            text,
            pages: (start, start),
            total_chars: window.total,
            offset: window.offset,
            next_offset: window.next_offset(),
            next_page,
        });
    };
    let total_chars = text.chars().count();
    let next_page = after(last);
    if let Some(next) = next_page {
        text = format!(
            "{}\n\n[Pages {start} to {last} of {start} to {end}: one response holds at most {limit} characters. \
             Continue with `pages.start` = {next}.]",
            text.trim_end()
        );
    }
    Ok(PagesRead {
        text,
        pages: (start, last),
        total_chars,
        offset: 0,
        next_offset: None,
        next_page,
    })
}

/// Pages `start..=end` (1-based) of the extraction's Markdown.
pub(crate) fn pages_markdown(extraction: &Extraction, start: u32, end: u32) -> Result<String, String> {
    let text = extraction.outline.pages_text(&extraction.markdown, start, end).ok_or_else(|| {
        let count = extraction.outline.pages.len();
        format!("pages {start} to {end} are not in the document, which has pages 1 to {count}")
    })?;
    Ok(if text.trim().is_empty() {
        format!("*The extraction has no text on {}.*", page_span(Some((start, end))).unwrap_or_default())
    } else {
        text
    })
}

fn blocking_error(error: tokio::task::JoinError) -> McpError {
    McpError::internal_error(format!("cache read failed: {error}"), None)
}

/// Maps a cache failure; a missing entry suggests running the index.
pub(super) fn cache_error(attachment: &str, error: CacheError) -> McpError {
    match error {
        CacheError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => McpError::invalid_params(
            format!(
                "attachment {attachment} has no cached extraction; run `laboro index sync --item {attachment}` \
                 (reads never trigger extraction)"
            ),
            None,
        ),
        CacheError::MissingMember(name) => {
            McpError::invalid_params(format!("the extraction of {attachment} has no {name}"), None)
        }
        other => McpError::internal_error(format!("cached extraction of {attachment} is unusable: {other}"), None),
    }
}

fn load_error(attachment: &str, error: LoadError) -> McpError {
    match error {
        LoadError::Cache(error) => cache_error(attachment, error),
        other => McpError::internal_error(format!("cached extraction of {attachment} is unusable: {other}"), None),
    }
}

impl ZoteroLibraryTools {
    pub(super) fn documents(&self) -> Result<&DocumentStore, McpError> {
        self.documents.as_ref().ok_or_else(|| {
            McpError::internal_error("document reading is not configured (no MinerU cache for this server)", None)
        })
    }

    /// The attachment `key` reads: the attachment itself, or the first PDF attachment of a regular
    /// item. `Err(reason)` inside `Ok` when a regular item has no PDF.
    pub(super) async fn resolve_attachment(&self, key: &str) -> Result<Result<Resolved, String>, McpError> {
        let svc = self.read_service()?;
        let item = self.scoped_item(&svc, key).await?.data;
        if item.data.item_type == "attachment" {
            let md5 = serde_json::to_value(&item.data)
                .ok()
                .and_then(|data| data.get("md5").and_then(|md5| md5.as_str()).map(str::to_ascii_lowercase))
                .filter(|md5| !md5.is_empty());
            return Ok(Ok(Resolved {
                key: key.to_owned(),
                md5,
            }));
        }
        let children = svc.attachment_children(key).await.map_err(super::tools::map_read_error)?.data;
        let children: Vec<Item> = children.into_iter().map(Item::from).collect();
        let Some(pdf) = super::summary::pdf_attachments(&children).into_iter().next() else {
            return Ok(Err(format!("item {key} ({}) has no PDF attachment", item.data.item_type)));
        };
        Ok(Ok(Resolved {
            key: pdf.key,
            md5: pdf.md5,
        }))
    }

    /// The cached extraction of a resolved attachment.
    pub(super) async fn extraction(&self, attachment: &Resolved) -> Result<Arc<Extraction>, McpError> {
        let store = self.documents()?.clone();
        let (key, md5) = (attachment.key.clone(), attachment.md5.clone());
        tokio::task::spawn_blocking(move || store.load(&key, md5.as_deref()))
            .await
            .map_err(blocking_error)?
            .map_err(|error| load_error(&attachment.key, error))
    }

    /// Reads one ZIP member of the attachment's cached extraction; never extracts.
    pub(super) async fn cached_member(&self, attachment: &Resolved, member: String) -> Result<Vec<u8>, McpError> {
        let store = self.documents()?.clone();
        let key = store.key(&attachment.key, attachment.md5.as_deref());
        tokio::task::spawn_blocking(move || store.member(&key, &member))
            .await
            .map_err(blocking_error)?
            .map_err(|error| cache_error(&attachment.key, error))
    }

    /// Zotero's full text of an attachment; `None` when Zotero has none.
    async fn zotero_fulltext(&self, attachment_key: &str) -> Result<Option<String>, McpError> {
        match self.read_service()?.get_item_fulltext(attachment_key).await {
            Ok(response) => Ok(Some(response.data.content.clone())),
            Err(error) if super::tools::is_no_fulltext(&error) => Ok(None),
            Err(error) => Err(super::tools::map_read_error(error)),
        }
    }

    /// Links search hits to what can be read next: a chunk hit to the section that holds it (from
    /// its attachment's cached extraction), a document hit to its PDF attachments and their
    /// outlines. Hits whose extraction is not cached stay unlinked; an attachment listing that
    /// fails becomes a warning.
    pub(super) async fn link_hits(&self, hits: &mut [SearchHit], warnings: &mut Vec<String>) {
        use futures::StreamExt as _;
        let Some(store) = self.documents.clone() else {
            return;
        };
        let wanted: HashSet<(String, Option<String>)> = hits
            .iter()
            .filter_map(|hit| hit.attachment_key.clone().map(|key| (key, hit.attachment_md5.clone())))
            .collect();
        let loader = store.clone();
        let loaded: HashMap<String, Arc<Extraction>> = tokio::task::spawn_blocking(move || {
            wanted
                .into_iter()
                .filter_map(|(key, md5)| loader.load(&key, md5.as_deref()).ok().map(|extraction| (key, extraction)))
                .collect()
        })
        .await
        .unwrap_or_default();
        for hit in hits.iter_mut() {
            let Some(key) = hit.attachment_key.as_deref() else {
                continue;
            };
            let first_page = hit.pages.first().and_then(|page| u32::try_from(*page).ok());
            hit.section = loaded
                .get(key)
                .and_then(|extraction| extraction.outline.section_of(&hit.heading_path, first_page))
                .map(|section| resource_uri::section_uri(key, &section.position));
        }
        let Ok(svc) = self.read_service() else {
            return;
        };
        let parents: Vec<String> =
            hits.iter().filter(|hit| hit.level == Level::Document).map(|hit| hit.item_key.clone()).collect();
        let listed: Vec<(String, Result<Vec<Item>, String>)> = futures::stream::iter(parents)
            .map(|parent| async {
                let children = svc.attachment_children(&parent).await;
                let children = children
                    .map(|children| children.data.into_iter().map(Item::from).collect())
                    .map_err(|error| error.to_string());
                (parent, children)
            })
            .buffered(super::tools::CHILDREN_IN_FLIGHT)
            .collect()
            .await;
        let mut pdfs: HashMap<String, Vec<(String, Option<String>)>> = HashMap::new();
        for (parent, children) in listed {
            match children {
                Ok(children) => {
                    let found = super::summary::pdf_attachments(&children).into_iter().map(|pdf| (pdf.key, pdf.md5));
                    pdfs.insert(parent, found.collect());
                }
                Err(error) => warnings.push(format!("could not list the attachments of {parent}: {error}")),
            }
        }
        let cached: HashSet<String> = {
            let wanted: Vec<(String, Option<String>)> = pdfs.values().flatten().cloned().collect();
            tokio::task::spawn_blocking(move || {
                wanted
                    .into_iter()
                    .filter(|(key, md5)| store.is_cached(key, md5.as_deref()))
                    .map(|(key, _)| key)
                    .collect()
            })
            .await
            .unwrap_or_default()
        };
        for hit in hits.iter_mut().filter(|hit| hit.level == Level::Document) {
            hit.attachments = pdfs
                .get(&hit.item_key)
                .into_iter()
                .flatten()
                .map(|(key, _)| HitAttachment {
                    key: key.clone(),
                    outline: cached.contains(key).then(|| resource_uri::outline_uri(key)),
                })
                .collect();
        }
    }

    /// The full text of one part of a resolved attachment, before any cut.
    pub(super) async fn part_text(&self, attachment: &Resolved, part: &Part) -> Result<PartText, McpError> {
        let key = attachment.key.as_str();
        let text = match part {
            Part::Fulltext => match self.zotero_fulltext(key).await? {
                Some(text) => text,
                None => {
                    return Ok(PartText::Missing(format!(
                        "Zotero has no full text of attachment {key} (it may not be indexed by Zotero yet); read \
                         its extraction with part `outline` or `document`"
                    )));
                }
            },
            Part::Outline => {
                let extraction = self.extraction(attachment).await?;
                // The full text's size is a disclosure; failing to read it does not fail the outline.
                let fulltext = self.zotero_fulltext(key).await.ok().flatten().map(|text| text.chars().count());
                outline_markdown(key, &extraction, fulltext, self.max_response_chars)
            }
            Part::Section(position) => {
                let extraction = self.extraction(attachment).await?;
                section_markdown(key, &extraction, position).ok_or_else(|| {
                    McpError::invalid_params(
                        format!(
                            "attachment {key} has no section {position:?}; read the outline ({}) for the positions",
                            resource_uri::outline_uri(key)
                        ),
                        None,
                    )
                })?
            }
            Part::Pages(start, end) => {
                let extraction = self.extraction(attachment).await?;
                pages_markdown(&extraction, *start, *end)
                    .map_err(|message| McpError::invalid_params(format!("{key}: {message}"), None))?
            }
            Part::Figures => figures_markdown(key, &*self.extraction(attachment).await?),
            Part::Document => self.extraction(attachment).await?.markdown.clone(),
        };
        Ok(PartText::Text(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standard-tier fixture of [`outline`], with image links rewritten for attachment `ATT1`.
    const STRUCTURED: &[u8] = include_bytes!("../../semantic/mineru/fixtures/standard_structured_content.json");
    const MINERU_MARKDOWN: &str = include_str!("../../semantic/mineru/fixtures/standard_markdown.md");

    fn extraction() -> Extraction {
        let parsed = document::parse(STRUCTURED).expect("fixture parses");
        let markdown = resource_uri::link_images(MINERU_MARKDOWN, "ATT1");
        Extraction {
            outline: outline::build(&parsed, &markdown),
            markdown,
        }
    }

    /// Undoes what the server changes in MinerU's Markdown: the image links.
    fn unlinked(text: &str) -> String {
        text.replace("laboro://attachments/ATT1/images/", "images/")
    }

    #[test]
    fn returned_markdown_is_minerus_markdown() {
        let extraction = extraction();
        assert!(extraction.markdown.contains("](laboro://attachments/ATT1/images/"));
        assert_eq!(unlinked(&extraction.markdown), MINERU_MARKDOWN, "the document");
        // A section without its added subsection summaries is MinerU's span from its heading to the
        // next heading, and the sections in outline order are the document.
        let mut sections = String::new();
        for section in &extraction.outline.sections {
            let text = section_markdown("ATT1", &extraction, &section.position).expect("a known position");
            let own = text.split(SUBSECTIONS_MARK).next().unwrap_or_default();
            assert_eq!(text.contains(SUBSECTIONS_MARK), !section.children.is_empty(), "{}", section.position);
            sections.push_str(&unlinked(own));
        }
        assert_eq!(sections, MINERU_MARKDOWN, "the sections");
        let page_count = extraction.outline.pages.len() as u32;
        let pages: String =
            (1..=page_count).map(|page| pages_markdown(&extraction, page, page).expect("a page")).collect();
        assert_eq!(unlinked(&pages), MINERU_MARKDOWN, "the pages");
        assert_eq!(pages_markdown(&extraction, 1, page_count).map(|text| unlinked(&text)), Ok(MINERU_MARKDOWN.into()));
    }

    #[test]
    fn outline_and_sections_disclose_sizes_without_body_text() {
        let extraction = extraction();
        let outline = outline_markdown("ATT1", &extraction, Some(4000), 20_000);
        let document_chars = extraction.markdown.chars().count();
        assert!(outline.contains(&format!("≈{} tokens", document_chars.div_ceil(4))));
        assert!(outline.contains("text (`laboro://attachments/ATT1/fulltext`): ≈1000 tokens"), "the full text's size");
        let theory = extraction.outline.section("4").expect("section 4");
        assert!(outline.contains(&format!("\n- {}", summary_line(&extraction, theory))));
        assert!(outline.contains("\n  - `6.1` 4.1 Estimation of experimental phase shift — "));
        let body =
            extraction.markdown.get(theory.own.clone()).and_then(|text| text.lines().nth(2)).expect("a paragraph");
        assert!(!outline.contains(body), "no body text in the outline");
        let parent = section_markdown("ATT1", &extraction, "6").expect("section 6");
        let subsection = extraction.outline.section("6.1").expect("6.1");
        assert!(parent.ends_with(&format!("\n- {}", summary_line(&extraction, subsection))));
        let child_text = extraction.markdown.get(subsection.own.clone()).expect("6.1 text");
        assert!(!parent.contains(child_text.trim()), "a parent does not inline its subsections");
        assert_eq!(section_markdown("ATT1", &extraction, "9.9"), None);
        assert!(pages_markdown(&extraction, 0, 1).is_err());
        assert!(pages_markdown(&extraction, 3, 2).is_err());
        assert!(pages_markdown(&extraction, 1, 8).is_err());
    }

    #[test]
    fn page_reads_return_whole_pages_and_continue_without_losing_text() {
        let extraction = extraction();
        let count = extraction.outline.pages.len() as u32;
        let page = |number| pages_markdown(&extraction, number, number).expect("page");
        let sizes: Vec<usize> = (1..=count).map(|number| page(number).chars().count()).collect();
        // A limit that holds the first two pages but not the third.
        let limit = sizes[0] + sizes[1] + NOTICE_RESERVE + sizes[2] / 2;
        let read = read_pages(&extraction, (1, count), 0, limit).expect("read");
        assert_eq!((read.pages, read.next_page, read.next_offset), ((1, 2), Some(3), None));
        assert!(read.text.starts_with(&format!("{}{}", page(1), page(2)).trim_end().to_owned()));
        // Reading on from the next page leaves no text out.
        let mut seen = String::new();
        let (mut start, mut offset) = (1, 0);
        loop {
            let read = read_pages(&extraction, (start, count), offset, limit).expect("read");
            if read.next_offset.is_some() || offset > 0 {
                let whole = page(start);
                let window = excerpt(&whole, offset, limit).expect("window");
                seen.push_str(window.text);
            } else {
                (read.pages.0..=read.pages.1).for_each(|number| seen.push_str(&page(number)));
            }
            match (read.next_offset, read.next_page) {
                (Some(next), _) => offset = next,
                (None, Some(next)) => (start, offset) = (next, 0),
                (None, None) => break,
            }
        }
        let all: String = (1..=count).map(page).collect();
        assert_eq!(seen, all);
        // A page longer than the limit is cut by characters and says where it continues.
        let small = read_pages(&extraction, (1, 1), 0, NOTICE_RESERVE + 100).expect("read");
        assert_eq!(small.pages, (1, 1));
        assert!(small.next_offset.is_some());
        assert!(read_pages(&extraction, (1, count + 1), 0, limit).is_err());
    }

    #[test]
    fn figures_list_captions_pages_and_images_without_body_text() {
        let extraction = extraction();
        let figures = figures_markdown("ATT1", &extraction);
        let listed = figures.lines().filter(|line| line.starts_with("- ")).count();
        assert_eq!(listed, extraction.outline.figures.len());
        assert!(listed > 0, "the fixture has figures");
        let first = extraction.outline.figures.first().expect("a figure");
        assert!(figures.contains(&format!("- {} · p. {} · ", first.kind, first.page)));
        assert!(figures.contains("`laboro://attachments/ATT1/images/"));
    }

    #[test]
    fn excerpts_cut_at_block_boundaries_and_continue_where_they_stopped() {
        let paragraph = "word ".repeat(59) + "end.";
        let text = vec![paragraph.as_str(); 20].join("\n\n");
        let total = text.chars().count();
        let limit = 1000;
        let mut offset = 0;
        let mut joined = String::new();
        let mut reads = 0;
        loop {
            let excerpt = excerpt(&text, offset, limit).expect("in range");
            let rendered = excerpt.render(limit, |next| format!("offset {next}"));
            assert!(rendered.chars().count() <= limit, "{} characters", rendered.chars().count());
            joined.push_str(excerpt.text);
            reads += 1;
            match excerpt.next_offset() {
                Some(next) => {
                    assert!(excerpt.text.ends_with("end.\n\n"), "cut after a block: {:?}", &excerpt.text[..20]);
                    assert!(rendered.ends_with(&format!("Continue with offset {next}.]")));
                    offset = next;
                }
                None => break,
            }
        }
        assert_eq!(joined, text);
        assert!(reads > 1 && reads < 20, "{reads} reads");
        // No blank line: a line break, then whitespace, then a hard cut; multibyte text cuts on chars.
        let words = "ä".repeat(600) + " " + &"ö".repeat(600);
        let cut = excerpt(&words, 0, limit).expect("in range");
        assert_eq!(cut.end, 601, "after the whitespace");
        let solid = "ü".repeat(3000);
        let hard = excerpt(&solid, 100, limit).expect("in range");
        assert_eq!((hard.offset, hard.end, hard.total), (100, 100 + limit - NOTICE_RESERVE, 3000));
        assert!(hard.render(limit, |_| String::new()).starts_with("[Continued at character 100 of 3000.]"));
        assert_eq!(excerpt(&solid, 3000, limit).map(|excerpt| excerpt.text), Ok(""));
        assert_eq!(
            excerpt(&solid, 3001, limit),
            Err(PastTheEnd {
                offset: 3001,
                total: 3000
            })
        );
        assert!(total > 0);
    }
}
