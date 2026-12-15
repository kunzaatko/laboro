//! Hand-written parser for MinerU's `structured_content.json`.
//!
//! Unknown fields are ignored (the format carries no schema version). Block
//! `content` is inline Markdown and is used as-is. Every block type is kept,
//! including page furniture and unknown types: the chunking policy decides
//! what to drop and treats unknown types as text.

use serde::Deserialize;

/// A parsed document: pages in `page_idx` order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Document {
    pub(crate) producer_version: Option<String>,
    pub(crate) pages: Vec<Page>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Page {
    /// 0-based page index as reported by MinerU.
    pub(crate) page_idx: u32,
    pub(crate) blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub(crate) block_type: String,
    pub(crate) content: String,
    pub(crate) level: Option<u8>,
    /// `[x0, y0, x1, y1]` normalised to [0, 1]; absent when unavailable.
    pub(crate) bbox: Option<[f64; 4]>,
    pub(crate) image_source: Option<String>,
    /// The block continues the previous page's paragraph.
    pub(crate) continues_prev: bool,
    pub(crate) captions: Vec<Note>,
    pub(crate) footnotes: Vec<Note>,
}

/// A caption or footnote attached to a block.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Note {
    pub(crate) content: String,
    pub(crate) bbox: Option<[f64; 4]>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DocumentError {
    #[error("structured_content.json is not valid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("structured_content.json was not produced by mineru (producer: {0:?})")]
    Producer(Option<String>),
    #[error("page {page_idx}: bbox must be exactly four numbers")]
    Bbox {
        page_idx: u32,
    },
}

#[derive(Deserialize)]
struct RawDocument {
    #[serde(default)]
    pages: Vec<RawPage>,
    #[serde(default)]
    metadata: Option<RawMetadata>,
}

#[derive(Deserialize)]
struct RawMetadata {
    #[serde(default)]
    producer: Option<RawProducer>,
}

#[derive(Deserialize)]
struct RawProducer {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Deserialize)]
struct RawPage {
    page_idx: u32,
    #[serde(default)]
    blocks: Vec<RawBlock>,
}

#[derive(Deserialize)]
struct RawBlock {
    #[serde(rename = "type")]
    block_type: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    level: Option<u8>,
    #[serde(default)]
    bbox: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    image_source: Option<String>,
    #[serde(default)]
    continues_prev: bool,
    #[serde(default)]
    captions: Vec<RawNote>,
    #[serde(default)]
    footnotes: Vec<RawNote>,
}

#[derive(Deserialize)]
struct RawNote {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    bbox: Option<Vec<serde_json::Value>>,
}

fn bbox(raw: Option<Vec<serde_json::Value>>, page_idx: u32) -> Result<Option<[f64; 4]>, DocumentError> {
    let Some(values) = raw else {
        return Ok(None);
    };
    let numbers: Vec<f64> = values.iter().filter_map(serde_json::Value::as_f64).collect();
    <[f64; 4]>::try_from(numbers).map(Some).map_err(|_| DocumentError::Bbox {
        page_idx,
    })
}

fn notes(raw: Vec<RawNote>, page_idx: u32) -> Result<Vec<Note>, DocumentError> {
    raw.into_iter()
        .map(|note| {
            Ok(Note {
                content: note.content.unwrap_or_default(),
                bbox: bbox(note.bbox, page_idx)?,
            })
        })
        .collect()
}

/// Parses `structured_content.json` bytes.
pub(crate) fn parse(bytes: &[u8]) -> Result<Document, DocumentError> {
    let raw: RawDocument = serde_json::from_slice(bytes)?;
    let producer = raw.metadata.and_then(|metadata| metadata.producer);
    let name = producer.as_ref().and_then(|producer| producer.name.clone());
    if name.as_deref() != Some("mineru") {
        return Err(DocumentError::Producer(name));
    }
    let mut pages = Vec::with_capacity(raw.pages.len());
    for page in raw.pages {
        let page_idx = page.page_idx;
        let mut blocks = Vec::new();
        for block in page.blocks {
            let block_bbox = bbox(block.bbox, page_idx)?;
            let captions = notes(block.captions, page_idx)?;
            let footnotes = notes(block.footnotes, page_idx)?;
            blocks.push(Block {
                block_type: block.block_type,
                content: block.content.unwrap_or_default(),
                level: block.level,
                bbox: block_bbox,
                image_source: block.image_source,
                continues_prev: block.continues_prev,
                captions,
                footnotes,
            });
        }
        pages.push(Page {
            page_idx,
            blocks,
        });
    }
    pages.sort_by_key(|page| page.page_idx);
    Ok(Document {
        producer_version: producer.and_then(|producer| producer.version),
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const FIXTURE: &[u8] = include_bytes!("fixtures/structured_content.json");

    fn doc(body: &str) -> Vec<u8> {
        format!(r#"{{"metadata":{{"producer":{{"name":"mineru","version":"4.4.6"}}}},"pages":{body}}}"#).into_bytes()
    }

    #[test]
    fn parses_fixture_keeping_every_block_and_ignoring_unknown_fields() {
        let document = parse(FIXTURE).expect("fixture parses");
        assert_eq!(document.producer_version.as_deref(), Some("4.4.6"));
        assert_eq!(document.pages.len(), 3);
        let types: Vec<_> =
            document.pages.iter().flat_map(|page| &page.blocks).map(|b| b.block_type.as_str()).collect();
        for furniture in ["header", "footer", "page_number", "aside_text"] {
            assert!(types.contains(&furniture), "{furniture} is kept for the chunker");
        }
        assert!(types.contains(&"pull_quote"), "unknown types are kept");
        let table = document.pages.iter().flat_map(|p| &p.blocks).find(|b| b.block_type == "table").expect("table");
        assert_eq!(table.captions.len(), 1);
        assert!(table.bbox.is_some());
    }

    #[test]
    fn continues_prev_defaults_to_false() {
        let json = doc(
            r#"[{"page_idx":1,"blocks":[{"type":"text","content":"a","continues_prev":true},{"type":"text","content":"b"}]}]"#,
        );
        let blocks = &parse(&json).expect("parses").pages[0].blocks;
        assert_eq!((blocks[0].continues_prev, blocks[1].continues_prev), (true, false));
    }

    #[test]
    fn producer_must_be_mineru() {
        for metadata in [r#""metadata":{"producer":{"name":"other"}},"#, r#""metadata":{},"#, ""] {
            let json = format!(r#"{{{metadata}"pages":[]}}"#);
            assert!(matches!(parse(json.as_bytes()), Err(DocumentError::Producer(_))), "{json}");
        }
    }

    #[test]
    fn missing_bbox_is_fine_and_malformed_bbox_names_the_page() {
        let ok = parse(&doc(r#"[{"page_idx":0,"blocks":[{"type":"text","content":"a"}]}]"#)).expect("parses");
        assert_eq!(ok.pages[0].blocks[0].bbox, None);

        for bad in ["[0.1,0.2,0.3]", "[0.1,0.2,0.3,0.4,0.5]", r#"[0.1,0.2,"x",0.4]"#] {
            let json = doc(&format!(r#"[{{"page_idx":7,"blocks":[{{"type":"text","content":"a","bbox":{bad}}}]}}]"#));
            let error = parse(&json).expect_err("bad bbox");
            assert!(
                matches!(
                    error,
                    DocumentError::Bbox {
                        page_idx: 7
                    }
                ),
                "{bad}: {error}"
            );
            assert!(error.to_string().contains('7'));
        }
        let note = doc(r#"[{"page_idx":3,"blocks":[{"type":"image","captions":[{"content":"c","bbox":[1]}]}]}]"#);
        assert!(matches!(
            parse(&note),
            Err(DocumentError::Bbox {
                page_idx: 3
            })
        ));
    }

    #[test]
    fn empty_captions_and_unknown_fields_are_tolerated() {
        let json = doc(
            r#"[{"page_idx":0,"extra":1,"blocks":[{"type":"chart","future":true,"captions":[{"content":""}],"content":null}]}]"#,
        );
        let document = parse(&json).expect("parses");
        assert_eq!(document.pages[0].blocks[0].content, "");
    }
}
