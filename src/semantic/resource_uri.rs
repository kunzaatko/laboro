//! `laboro://` URIs of the document-content MCP resources: builders (used by search hits)
//! and the parser (used by `resources/read`). Pure string logic. The scheme differs from
//! `zotero://`, which opens Zotero desktop and is not readable through MCP.

const ITEMS: &str = "laboro://items/";
const ATTACHMENTS: &str = "laboro://attachments/";

/// A parsed document-content resource URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ContentUri {
    /// `laboro://items/{item_key}/abstract`
    Abstract(String),
    /// `laboro://attachments/{attachment_key}/document`
    Document(String),
    /// `laboro://attachments/{attachment_key}/fulltext`: Zotero's full text.
    Fulltext(String),
    /// `laboro://attachments/{attachment_key}/sections`: the outline.
    Outline(String),
    /// `laboro://attachments/{attachment_key}/figures`: the figures and tables.
    Figures(String),
    /// `laboro://attachments/{attachment_key}/sections/{section}`; the position is unvalidated.
    Section(String, String),
    /// `laboro://attachments/{attachment_key}/pages/{page}`; the page is the raw segment.
    Page(String, String),
    /// `laboro://attachments/{attachment_key}/images/{image_name}`; the name is unvalidated.
    Image(String, String),
}

/// URI of an attachment's list of figures and tables.
pub(crate) fn figures_uri(attachment_key: &str) -> String {
    format!("{ATTACHMENTS}{attachment_key}/figures")
}

/// URI of an attachment's extracted Markdown document.
pub(crate) fn document_uri(attachment_key: &str) -> String {
    format!("{ATTACHMENTS}{attachment_key}/document")
}

/// URI of an attachment's Zotero full text.
pub(crate) fn fulltext_uri(attachment_key: &str) -> String {
    format!("{ATTACHMENTS}{attachment_key}/fulltext")
}

/// URI of one section of an attachment's extracted document, by its position (`2.3`).
pub(crate) fn section_uri(attachment_key: &str, position: &str) -> String {
    format!("{ATTACHMENTS}{attachment_key}/sections/{position}")
}

/// `uri` continued at character `offset`.
pub(crate) fn with_offset(uri: &str, offset: usize) -> String {
    format!("{uri}?offset={offset}")
}

/// Rewrites MinerU's relative image links (`](images/x.jpg)`, `src="images/x.jpg"`) in Markdown to
/// the attachment's image resource URIs.
pub(crate) fn link_images(markdown: &str, attachment_key: &str) -> String {
    let images = format!("{ATTACHMENTS}{attachment_key}/images/");
    markdown.replace("](images/", &format!("]({images}")).replace("src=\"images/", &format!("src=\"{images}"))
}

/// URI of an attachment's outline: its sections with their sizes.
pub(crate) fn outline_uri(attachment_key: &str) -> String {
    format!("{ATTACHMENTS}{attachment_key}/sections")
}

/// URI of one page of an attachment's extracted document (1-based).
pub(crate) fn page_uri(attachment_key: &str, page: u64) -> String {
    format!("{ATTACHMENTS}{attachment_key}/pages/{page}")
}

/// URI of one extracted image; `entry` is the ZIP path such as `images/a.png`.
/// `None` when the entry is not directly below `images/`.
pub(crate) fn image_uri(attachment_key: &str, entry: &str) -> Option<String> {
    let name = entry.strip_prefix("images/").filter(|name| !name.is_empty())?;
    Some(format!("{ATTACHMENTS}{attachment_key}/images/{name}"))
}

/// Parses a content URI with its optional `?offset=N` continuation; `None` when `uri` is not one of
/// the content resources or carries another query.
pub(crate) fn parse_with_offset(uri: &str) -> Option<(ContentUri, usize)> {
    match uri.split_once('?') {
        None => parse(uri).map(|content| (content, 0)),
        Some((base, query)) => {
            let offset = query.strip_prefix("offset=")?.parse().ok()?;
            parse(base).map(|content| (content, offset))
        }
    }
}

/// Parses a content URI; `None` when `uri` is not one of the content resources.
pub(crate) fn parse(uri: &str) -> Option<ContentUri> {
    let key = |rest: &str| (!rest.is_empty() && !rest.contains('/')).then(|| rest.to_owned());
    if let Some(rest) = uri.strip_prefix(ITEMS) {
        return key(rest.strip_suffix("/abstract")?).map(ContentUri::Abstract);
    }
    let rest = uri.strip_prefix(ATTACHMENTS)?;
    let (attachment, tail) = rest.split_once('/')?;
    let attachment = key(attachment)?;
    match tail.split_once('/') {
        None if tail == "document" => Some(ContentUri::Document(attachment)),
        None if tail == "fulltext" => Some(ContentUri::Fulltext(attachment)),
        None if tail == "sections" => Some(ContentUri::Outline(attachment)),
        None if tail == "figures" => Some(ContentUri::Figures(attachment)),
        Some(("sections", section)) if !section.is_empty() => Some(ContentUri::Section(attachment, section.to_owned())),
        Some(("pages", page)) if !page.is_empty() => Some(ContentUri::Page(attachment, page.to_owned())),
        Some(("images", name)) if !name.is_empty() => Some(ContentUri::Image(attachment, name.to_owned())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_and_parser_round_trip() {
        assert_eq!(parse(&page_uri("ATT1", 3)), Some(ContentUri::Page("ATT1".into(), "3".into())));
        let image = image_uri("ATT1", "images/a.png").expect("image uri");
        assert_eq!(parse(&image), Some(ContentUri::Image("ATT1".into(), "a.png".into())));
        assert_eq!(image_uri("ATT1", "other/a.png"), None);
        assert_eq!(image_uri("ATT1", "images/"), None);
    }

    #[test]
    fn reading_uris_round_trip_with_their_continuation() {
        assert_eq!(parse(&outline_uri("A1")), Some(ContentUri::Outline("A1".into())));
        assert_eq!(parse(&section_uri("A1", "2.3")), Some(ContentUri::Section("A1".into(), "2.3".into())));
        assert_eq!(parse(&fulltext_uri("A1")), Some(ContentUri::Fulltext("A1".into())));
        assert_eq!(parse(&figures_uri("A1")), Some(ContentUri::Figures("A1".into())));
        let continued = with_offset(&document_uri("A1"), 19_850);
        assert_eq!(parse_with_offset(&continued), Some((ContentUri::Document("A1".into()), 19_850)));
        assert_eq!(parse_with_offset(&page_uri("A1", 2)), Some((ContentUri::Page("A1".into(), "2".into()), 0)));
        for other in ["laboro://attachments/A1/document?page=2", "laboro://attachments/A1/document?offset=x"] {
            assert_eq!(parse_with_offset(other), None, "{other}");
        }
    }

    #[test]
    fn image_links_point_at_the_image_resources() {
        let markdown = "![](images/a.jpg)\n\ntext images/b.jpg\n\n<img src=\"images/c.png\">";
        assert_eq!(
            link_images(markdown, "A1"),
            "![](laboro://attachments/A1/images/a.jpg)\n\ntext images/b.jpg\n\n\
             <img src=\"laboro://attachments/A1/images/c.png\">"
        );
    }

    #[test]
    fn parser_recognises_every_content_uri_and_nothing_else() {
        assert_eq!(parse("laboro://items/K1/abstract"), Some(ContentUri::Abstract("K1".into())));
        assert_eq!(parse("laboro://attachments/A1/document"), Some(ContentUri::Document("A1".into())));
        for other in [
            "laboro://items//abstract",
            "laboro://items/K1/other",
            "laboro://items/K1/x/abstract",
            "laboro://attachments/A1",
            "laboro://attachments/A1/pages/",
            "laboro://attachments/A1/document/x",
            "laboro://docs/semantic/point-schema",
            "zotero://items/K1/abstract",
            "zotero://attachments/A1/document",
            "https://example.org",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }
}
