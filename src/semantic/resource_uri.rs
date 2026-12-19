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
    /// `laboro://attachments/{attachment_key}/pages/{page}`; the page is the raw segment.
    Page(String, String),
    /// `laboro://attachments/{attachment_key}/images/{image_name}`; the name is unvalidated.
    Image(String, String),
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
