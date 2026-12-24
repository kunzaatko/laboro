//! Embedding and retrieval profiles: the resolved `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`,
//! `[rerankers.*]` and `[retrieval.*]` settings, and what each vector embeds.
//!
//! A vector is a composition: chunk-level vectors embed context lines and the chunk parts of
//! selected MinerU block types; element-level vectors (`equation`, `figure`, `table`) embed context
//! lines and an element's content and description; document-level vectors embed labelled Zotero
//! fields. Everything here is pure; sync and search do the I/O.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::semantic::embedding::EmbeddingConfig;
use crate::semantic::mineru::chunker::{Chunk, ChunkingConfig, Element};
use crate::semantic::mineru::references::RefKind;
use crate::semantic::payload::PARENT_FIELDS;
use crate::semantic::qdrant::Fusion;
use crate::semantic::rerank::RerankerConfig;

/// The point level a vector describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    /// One point per chunk of an attachment.
    Chunk,
    /// One point per Zotero item, built from its metadata.
    Document,
    /// One point per display equation of an attachment.
    Equation,
    /// One point per figure (MinerU `image` and `chart` blocks) of an attachment.
    Figure,
    /// One point per table of an attachment.
    Table,
}

impl Level {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Document => "document",
            Self::Equation => "equation",
            Self::Figure => "figure",
            Self::Table => "table",
        }
    }

    /// The level of an element's points.
    pub(crate) const fn of_element(kind: RefKind) -> Self {
        match kind {
            RefKind::Equation => Self::Equation,
            RefKind::Figure => Self::Figure,
            RefKind::Table => Self::Table,
        }
    }

    /// Whether the level's points belong to an attachment (all but `document`).
    pub(crate) const fn is_attachment(self) -> bool {
        !matches!(self, Self::Document)
    }

    /// Whether the level is one of the element levels.
    pub(crate) const fn is_element(self) -> bool {
        matches!(self, Self::Equation | Self::Figure | Self::Table)
    }
}

/// A context line of a chunk vector. Variants are in the fixed order lines are composed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ContextPart {
    /// The Zotero item title.
    Title,
    /// The item's abstract (`abstractNote`).
    Abstract,
    /// The heading path joined by ` > `.
    Headings,
    /// LLM-written situating text.
    Enrichment,
    /// The LLM-written descriptions of the chunk's equations, figures and tables, one line each.
    #[serde(rename = "element_descriptions")]
    ElementDescriptions,
    /// Resolved cross-references, one line each.
    References,
    /// Element vectors: the text just before the element in its chunk, from the last sentence
    /// boundary, at most 300 characters.
    Preceding,
}

impl ContextPart {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Abstract => "abstract",
            Self::Headings => "headings",
            Self::Enrichment => "enrichment",
            Self::ElementDescriptions => "element_descriptions",
            Self::References => "references",
            Self::Preceding => "preceding",
        }
    }
}

/// What an element vector embeds of the element, after its context lines in the configured order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ElementPart {
    /// The LaTeX, the captions or the table.
    Content,
    /// The LLM-written description (enrichment targets `equations`, `figures`, `tables`).
    Description,
}

impl ElementPart {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Description => "description",
        }
    }
}

/// The `language` value that turns stemming and language stopwords off.
pub(crate) const NO_LANGUAGE: &str = "none";

/// Snowball stemmer languages Qdrant's BM25 accepts (lowercase; an unknown name silently means no
/// stemming, so the configuration rejects it).
pub(crate) const SNOWBALL_LANGUAGES: &[&str] = &[
    "arabic",
    "danish",
    "dutch",
    "english",
    "finnish",
    "french",
    "german",
    "greek",
    "hungarian",
    "italian",
    "norwegian",
    "portuguese",
    "romanian",
    "russian",
    "spanish",
    "swedish",
    "tamil",
    "turkish",
];

/// Default BM25 stopwords besides the language's: LaTeX commands that format but name nothing.
/// Math operators such as `frac`, `sum`, `partial` and `sqrt` are kept.
pub(crate) const DEFAULT_KEYWORD_STOPWORDS: &[&str] = &[
    "mathbf",
    "mathrm",
    "mathit",
    "mathcal",
    "mathbb",
    "mathsf",
    "mathtt",
    "mathfrak",
    "boldsymbol",
    "bm",
    "operatorname",
    "text",
    "textrm",
    "textbf",
    "textit",
    "left",
    "right",
    "big",
    "bigl",
    "bigr",
    "bigg",
    "biggl",
    "biggr",
    "begin",
    "end",
    "array",
    "aligned",
    "cases",
    "matrix",
    "pmatrix",
    "bmatrix",
    "quad",
    "qquad",
    "displaystyle",
    "tag",
    "nonumber",
    "label",
    "hspace",
    "vspace",
    "limits",
];

/// Derived `zotero.parent_item` members a document vector may embed besides [`PARENT_FIELDS`].
pub(crate) const DERIVED_DOCUMENT_FIELDS: &[&str] = &["year", "creators", "tags"];

/// The settings of a `bm25` vector: Qdrant computes its sparse vector from the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Bm25Config {
    /// A Snowball language for stemming and stopwords, or [`NO_LANGUAGE`].
    pub(crate) language: String,
    /// Extra stopwords besides the language's; sorted and distinct.
    pub(crate) stopwords: Vec<String>,
}

impl Default for Bm25Config {
    fn default() -> Self {
        let mut stopwords: Vec<String> = DEFAULT_KEYWORD_STOPWORDS.iter().map(|word| (*word).to_owned()).collect();
        stopwords.sort();
        Self {
            language: "english".to_owned(),
            stopwords,
        }
    }
}

/// How a vector's values are computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VectorKind {
    /// An embedding endpoint (`[embeddings.NAME]`) embeds the composed text.
    Dense {
        embedding: String,
    },
    /// Qdrant's server-side BM25 turns the composed text into a sparse vector.
    Bm25(Bm25Config),
}

/// What a vector's text is composed of, by level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Composition {
    Chunk {
        /// MinerU block types whose content is embedded (sorted); `None` means every kept type.
        blocks: Option<Vec<String>>,
        /// Context lines, sorted in composition order and distinct.
        context: Vec<ContextPart>,
    },
    Document {
        /// Zotero fields, one labelled line each, in the configured order.
        fields: Vec<String>,
    },
    Element {
        /// `equation`, `figure` or `table`.
        level: Level,
        /// Distinct, in the configured order.
        parts: Vec<ElementPart>,
        /// Context lines (title, abstract, headings, preceding), sorted and distinct.
        context: Vec<ContextPart>,
    },
    /// An element's image, embedded by an endpoint that takes images (`type = "image"`).
    Image {
        /// `figure`.
        level: Level,
    },
}

/// One `[vectors.NAME]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VectorConfig {
    pub(crate) name: String,
    pub(crate) kind: VectorKind,
    pub(crate) composition: Composition,
}

impl VectorConfig {
    pub(crate) const fn level(&self) -> Level {
        match self.composition {
            Composition::Chunk {
                ..
            } => Level::Chunk,
            Composition::Document {
                ..
            } => Level::Document,
            Composition::Element {
                level,
                ..
            }
            | Composition::Image {
                level,
            } => level,
        }
    }

    /// Whether the vector embeds images rather than text.
    pub(crate) const fn is_image(&self) -> bool {
        matches!(self.composition, Composition::Image { .. })
    }

    /// The input of an image vector for `element`: its image from the result ZIP's `images` as a
    /// data URL. `None` when the vector is not an image vector of the element's level or the
    /// element has no readable image.
    pub(crate) fn image_input(&self, element: &Element, images: &BTreeMap<String, Vec<u8>>) -> Option<String> {
        let Composition::Image {
            level,
        } = &self.composition
        else {
            return None;
        };
        if *level != Level::of_element(element.kind) {
            return None;
        }
        let name = element.image.as_deref()?;
        crate::semantic::cache::image_data_url(name, images.get(name)?)
    }

    /// The text of a chunk vector for `chunk`: its context lines in fixed order (title, abstract,
    /// headings, enrichment, references), each on its own line when non-empty, then a blank line
    /// and the selected content. `None` when the vector is not a chunk vector or selects nothing.
    pub(crate) fn chunk_text(&self, title: &str, abstract_note: &str, chunk: &Chunk) -> Option<String> {
        let Composition::Chunk {
            blocks,
            context,
        } = &self.composition
        else {
            return None;
        };
        let content = chunk.selected_text(blocks.as_deref())?;
        Some(with_context(context_lines(context, title, abstract_note, chunk, None), content))
    }

    /// [`Self::chunk_text`] within `max_tokens`, estimated at [`CHARS_PER_TOKEN`]: over it, the
    /// element descriptions leave from the last, then the context note, until it fits. Also how many
    /// lines left.
    pub(crate) fn chunk_text_within(
        &self,
        title: &str,
        abstract_note: &str,
        chunk: &Chunk,
        max_tokens: Option<u64>,
    ) -> (Option<String>, usize) {
        let text = self.chunk_text(title, abstract_note, chunk);
        let Some(max_chars) = max_tokens.map(|tokens| tokens.saturating_mul(CHARS_PER_TOKEN)) else {
            return (text, 0);
        };
        let fits = |text: &Option<String>| text.as_ref().is_none_or(|text| text.chars().count() as u64 <= max_chars);
        if fits(&text) {
            return (text, 0);
        }
        let mut trimmed = chunk.clone();
        let mut left = 0;
        loop {
            let described = trimmed.elements.iter_mut().rev().find(|element| element.description.is_some());
            match described {
                Some(element) => element.description = None,
                None if trimmed.enrichment.is_some() => trimmed.enrichment = None,
                None => return (self.chunk_text(title, abstract_note, &trimmed), left),
            }
            left += 1;
            let text = self.chunk_text(title, abstract_note, &trimmed);
            if fits(&text) {
                return (text, left);
            }
        }
    }

    /// The text of an element vector for `element` of `chunk` (the chunk holding it): its context
    /// lines (title, abstract, headings, preceding), then a blank line and the selected parts in the
    /// configured order, separated by blank lines. `None` when the vector is not of the element's level
    /// or selects nothing.
    pub(crate) fn element_text(
        &self,
        title: &str,
        abstract_note: &str,
        chunk: &Chunk,
        element: &Element,
    ) -> Option<String> {
        let Composition::Element {
            level,
            parts,
            context,
        } = &self.composition
        else {
            return None;
        };
        if *level != Level::of_element(element.kind) {
            return None;
        }
        let selected: Vec<String> = parts
            .iter()
            .filter_map(|part| match part {
                ElementPart::Content => non_empty(&element.content),
                ElementPart::Description => element.description.as_deref().and_then(non_empty),
            })
            .collect();
        (!selected.is_empty()).then(|| {
            with_context(context_lines(context, title, abstract_note, chunk, Some(element)), selected.join("\n\n"))
        })
    }

    /// The text of a document vector for an item's `zotero.parent_item` payload: one line per
    /// configured field that has a value, `field: value` (lists joined by `, `, creators by `; `).
    /// `None` when the vector is not a document vector or no field has a value.
    pub(crate) fn document_text(&self, parent_item: &Value) -> Option<String> {
        let Composition::Document {
            fields,
        } = &self.composition
        else {
            return None;
        };
        let lines: Vec<String> = fields
            .iter()
            .filter_map(|field| {
                let value = match parent_item.get(field)? {
                    Value::String(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
                    Value::Number(number) => number.to_string(),
                    Value::Array(items) => {
                        let separator = if field == "creators" {
                            "; "
                        } else {
                            ", "
                        };
                        items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(separator)
                    }
                    _ => return None,
                };
                (!value.is_empty()).then(|| format!("{field}: {value}"))
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// Characters per token when estimating a text's tokens: low, so the estimate errs high (math and
/// LaTeX take fewer characters per token than prose).
const CHARS_PER_TOKEN: u64 = 2;

/// The context lines of `chunk` (or of `element`, which it holds), in fixed order, each when
/// non-empty.
fn context_lines(
    context: &[ContextPart],
    title: &str,
    abstract_note: &str,
    chunk: &Chunk,
    element: Option<&Element>,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in context {
        match part {
            ContextPart::Title => lines.extend(non_empty(title)),
            ContextPart::Abstract => lines.extend(non_empty(abstract_note)),
            ContextPart::Headings if !chunk.heading_path.is_empty() => {
                lines.push(chunk.heading_path.join(" > "));
            }
            ContextPart::Headings => {}
            ContextPart::Enrichment => lines.extend(chunk.enrichment.as_deref().and_then(non_empty)),
            ContextPart::ElementDescriptions => lines.extend(element_descriptions(chunk)),
            ContextPart::References => lines.extend(chunk.references.iter().map(|reference| reference.line())),
            ContextPart::Preceding => lines.extend(element.and_then(|element| non_empty(&element.preceding))),
        }
    }
    lines
}

/// One line per described element of `chunk`: `Equation (3): description`.
pub(crate) fn element_descriptions(chunk: &Chunk) -> Vec<String> {
    chunk
        .elements
        .iter()
        .filter_map(|element| {
            let description = element.description.as_deref().and_then(non_empty)?;
            Some(format!("{}: {description}", element.heading()))
        })
        .collect()
}

/// `lines`, a blank line and `content`; `content` alone without lines.
fn with_context(lines: Vec<String>, content: String) -> String {
    if lines.is_empty() {
        content
    } else {
        format!("{}\n\n{content}", lines.join("\n"))
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Whether `field` may be embedded by a document vector.
pub(crate) fn is_document_field(field: &str) -> bool {
    PARENT_FIELDS.contains(&field) || DERIVED_DOCUMENT_FIELDS.contains(&field)
}

/// One `[indexes.NAME]`: a Qdrant collection with fixed named vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexConfig {
    pub(crate) name: String,
    pub(crate) collection: String,
    /// Vector names, in configuration order.
    pub(crate) vectors: Vec<String>,
    /// `[chunking]` with the index's overrides.
    pub(crate) chunking: ChunkingConfig,
}

/// What a reranker sees of each candidate, joined by blank lines in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RerankText {
    Title,
    Abstract,
    Headings,
    /// The descriptions of the chunk's equations, figures and tables, one line each.
    #[serde(rename = "element_descriptions")]
    ElementDescriptions,
    Text,
}

impl RerankText {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Abstract => "abstract",
            Self::Headings => "headings",
            Self::ElementDescriptions => "element_descriptions",
            Self::Text => "text",
        }
    }
}

/// One prefetch branch of a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prefetch {
    pub(crate) vector: String,
    pub(crate) candidates: u64,
    /// The points the branch searches: the vector's level unless configured.
    pub(crate) level: Level,
}

/// A profile's rerank stage.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RerankStage {
    pub(crate) reranker: String,
    pub(crate) candidates: u64,
    /// Sorted and distinct.
    pub(crate) text: Vec<RerankText>,
    /// Hits the reranker scores below this are dropped: the profile's `min_relevance`, else the
    /// reranker's. Finite; not range-checked, since some rerankers return logits.
    pub(crate) min_relevance: Option<f32>,
}

/// A profile's "papers first" stage: the best items by a document vector restrict the search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DocumentsStage {
    pub(crate) vector: String,
    pub(crate) candidates: u64,
}

/// One `[retrieval.NAME]`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RetrievalProfile {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) index: String,
    pub(crate) prefetch: Vec<Prefetch>,
    /// Present exactly when there are several prefetches.
    pub(crate) fusion: Option<Fusion>,
    pub(crate) rerank: Option<RerankStage>,
    pub(crate) documents: Option<DocumentsStage>,
}

/// `[retrieval]`: the profiles and the default one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RetrievalConfig {
    pub(crate) default: String,
    pub(crate) profiles: BTreeMap<String, RetrievalProfile>,
}

/// Every resolved profile setting; validated so that every name refers to a defined entry.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Profiles {
    pub(crate) embeddings: BTreeMap<String, EmbeddingConfig>,
    pub(crate) vectors: BTreeMap<String, VectorConfig>,
    pub(crate) indexes: BTreeMap<String, IndexConfig>,
    pub(crate) rerankers: BTreeMap<String, RerankerConfig>,
    /// Absent while no profile is configured.
    pub(crate) retrieval: Option<RetrievalConfig>,
}

impl Profiles {
    /// The vectors of `index`, in configuration order.
    pub(crate) fn vectors_of<'a>(&'a self, index: &'a IndexConfig) -> impl Iterator<Item = &'a VectorConfig> + 'a {
        index.vectors.iter().filter_map(|name| self.vectors.get(name))
    }

    /// The embedding endpoint of a dense vector.
    pub(crate) fn endpoint(&self, vector: &VectorConfig) -> Option<&EmbeddingConfig> {
        match &vector.kind {
            VectorKind::Dense {
                embedding,
            } => self.embeddings.get(embedding),
            VectorKind::Bm25(_) => None,
        }
    }

    /// The canonical definition of a vector with its endpoint's identity (adapter, base URL, model,
    /// configured dimensions and document prefix), without scheduling-only keys. Fingerprints and
    /// the embedding cache hash it.
    pub(crate) fn definition(&self, vector: &VectorConfig) -> Value {
        let mut definition = match &vector.composition {
            Composition::Chunk {
                blocks,
                context,
            } => json!({
                "name": vector.name,
                "level": "chunk",
                "blocks": blocks,
                "context": context.iter().map(|part| part.as_str()).collect::<Vec<_>>(),
            }),
            Composition::Document {
                fields,
            } => json!({"name": vector.name, "level": "document", "fields": fields}),
            Composition::Element {
                level,
                parts,
                context,
            } => json!({
                "name": vector.name,
                "level": level.as_str(),
                "parts": parts.iter().map(|part| part.as_str()).collect::<Vec<_>>(),
                "context": context.iter().map(|part| part.as_str()).collect::<Vec<_>>(),
            }),
            Composition::Image {
                level,
            } => json!({"name": vector.name, "level": level.as_str(), "input": "image"}),
        };
        let kind = match &vector.kind {
            VectorKind::Dense {
                ..
            } => json!({
                "type": "dense",
                "embedding": self.endpoint(vector).map(|endpoint| {
                    let mut identity = endpoint.identity();
                    if let Some(object) = identity.as_object_mut() {
                        object.insert("document_prefix".into(), json!(endpoint.document_prefix));
                    }
                    identity
                }),
            }),
            VectorKind::Bm25(bm25) => json!({"type": "bm25", "language": bm25.language, "stopwords": bm25.stopwords}),
        };
        if let (Some(definition), Value::Object(kind)) = (definition.as_object_mut(), kind) {
            definition.extend(kind);
        }
        // Which images get a vector; outside `embedding`, so the embedding space stays the same.
        if let (true, Some(endpoint), Some(definition)) =
            (vector.is_image(), self.endpoint(vector), definition.as_object_mut())
        {
            for (key, limit) in
                [("max_image_pixels", endpoint.max_image_pixels), ("max_image_bytes", endpoint.max_image_bytes)]
            {
                if let Some(limit) = limit {
                    definition.insert(key.into(), json!(limit));
                }
            }
        }
        definition
    }

    /// The default retrieval profile, when profiles are configured.
    pub(crate) fn default_profile(&self) -> Option<&RetrievalProfile> {
        let retrieval = self.retrieval.as_ref()?;
        retrieval.profiles.get(&retrieval.default)
    }

    /// A profile by name.
    pub(crate) fn profile(&self, name: &str) -> Option<&RetrievalProfile> {
        self.retrieval.as_ref()?.profiles.get(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::references::{RefKind, Reference};

    fn chunk_vector(blocks: Option<&[&str]>, context: &[ContextPart]) -> VectorConfig {
        VectorConfig {
            name: "body".into(),
            kind: VectorKind::Bm25(Bm25Config::default()),
            composition: Composition::Chunk {
                blocks: blocks.map(|blocks| blocks.iter().map(|block| (*block).to_owned()).collect()),
                context: context.to_vec(),
            },
        }
    }

    fn chunk() -> Chunk {
        use crate::semantic::mineru::chunker::{ChunkPart, ChunkUnit};
        let part = |block_type: &str, text: &str| ChunkPart {
            block_type: block_type.into(),
            text: text.into(),
        };
        Chunk {
            text: "Body text.\n\n$$x = y$$".into(),
            heading_path: vec!["2 Methods".into(), "2.1 Data".into()],
            pages: vec![3],
            block_types: vec!["text".into(), "equation".into()],
            boxes: Vec::new(),
            images: Vec::new(),
            ordinal: 1,
            section: 0,
            bibliography: false,
            front_matter: false,
            references: Vec::new(),
            enrichment: None,
            units: vec![ChunkUnit {
                sep: "\n\n",
                parts: vec![part("text", "Body text."), part("equation", "$$x = y$$")],
                origin: 0,
            }],
            elements: Vec::new(),
        }
    }

    #[test]
    fn chunk_text_composes_context_lines_in_fixed_order() {
        use ContextPart::*;
        let rich = Chunk {
            references: vec![Reference {
                kind: RefKind::Equation,
                label: "3".into(),
                page: 2,
                text: "a = b".into(),
            }],
            enrichment: Some("Defines the mean.".into()),
            ..chunk()
        };
        let all = chunk_vector(None, &[Title, Abstract, Headings, Enrichment, References]);
        assert_eq!(
            all.chunk_text("A Paper", "We study means.", &rich).as_deref(),
            Some(
                "A Paper\nWe study means.\n2 Methods > 2.1 Data\nDefines the mean.\nEquation (3): a = b\n\n\
                 Body text.\n\n$$x = y$$"
            )
        );
        let defaults = chunk_vector(None, &[Title, Headings, Enrichment]);
        assert_eq!(
            defaults.chunk_text("A Paper", "", &chunk()).as_deref(),
            Some("A Paper\n2 Methods > 2.1 Data\n\nBody text.\n\n$$x = y$$"),
            "no enrichment: no line"
        );
        let body = chunk_vector(None, &[]);
        assert_eq!(body.chunk_text("A Paper", "", &chunk()).as_deref(), Some(chunk().text.as_str()), "body only");
        let bare = Chunk {
            heading_path: Vec::new(),
            ..chunk()
        };
        assert_eq!(
            chunk_vector(None, &[Title, Headings]).chunk_text("A Paper", "", &bare).as_deref(),
            Some("A Paper\n\nBody text.\n\n$$x = y$$")
        );
        assert_eq!(
            chunk_vector(None, &[Title]).chunk_text(" ", "", &bare).as_deref(),
            Some(bare.text.as_str()),
            "a blank title adds no line"
        );
    }

    #[test]
    fn chunk_text_selects_block_types_and_is_absent_without_content() {
        let equations = chunk_vector(Some(&["equation"]), &[ContextPart::Headings]);
        assert_eq!(equations.chunk_text("T", "", &chunk()).as_deref(), Some("2 Methods > 2.1 Data\n\n$$x = y$$"));
        let tables = chunk_vector(Some(&["table"]), &[ContextPart::Title]);
        assert_eq!(tables.chunk_text("T", "", &chunk()), None, "an empty selection has no value");
    }

    fn element(kind: RefKind, content: &str, description: Option<&str>) -> Element {
        Element {
            kind,
            labels: vec!["3".into()],
            content: content.into(),
            anchor: String::new(),
            preceding: "We minimise the squared error".into(),
            image: None,
            page: 3,
            bbox: None,
            ordinal: 0,
            block: 0,
            chunk_ordinal: 1,
            mentions: Vec::new(),
            description: description.map(str::to_owned),
        }
    }

    fn element_vector(level: Level, parts: &[ElementPart], context: &[ContextPart]) -> VectorConfig {
        VectorConfig {
            name: "elements".into(),
            kind: VectorKind::Bm25(Bm25Config::default()),
            composition: Composition::Element {
                level,
                parts: parts.to_vec(),
                context: context.to_vec(),
            },
        }
    }

    #[test]
    fn element_text_composes_context_then_content_and_description_of_its_level() {
        use ElementPart::*;
        let described = element(RefKind::Equation, "x = y", Some("Sets x to y."));
        let both =
            element_vector(Level::Equation, &[Content, Description], &[ContextPart::Title, ContextPart::Headings]);
        assert_eq!(
            both.element_text("A Paper", "", &chunk(), &described).as_deref(),
            Some("A Paper\n2 Methods > 2.1 Data\n\nx = y\n\nSets x to y.")
        );
        let plain = element(RefKind::Equation, "x = y", None);
        assert_eq!(
            both.element_text("A Paper", "", &chunk(), &plain).as_deref(),
            Some("A Paper\n2 Methods > 2.1 Data\n\nx = y")
        );
        let descriptions = element_vector(Level::Equation, &[Description], &[]);
        assert_eq!(descriptions.element_text("T", "", &chunk(), &plain), None, "nothing selected, no value");
        let described_first =
            element_vector(Level::Equation, &[Description, Content], &[ContextPart::Headings, ContextPart::Preceding]);
        assert_eq!(
            described_first.element_text("A Paper", "", &chunk(), &described).as_deref(),
            Some("2 Methods > 2.1 Data\nWe minimise the squared error\n\nSets x to y.\n\nx = y"),
            "parts in the configured order, after the preceding text"
        );
        let figures = element_vector(Level::Figure, &[Content], &[]);
        assert_eq!(figures.element_text("T", "", &chunk(), &described), None, "levels do not mix");
        assert_eq!(both.chunk_text("T", "", &chunk()), None);
    }

    #[test]
    fn element_descriptions_fold_into_chunk_vectors() {
        let chunk = Chunk {
            elements: vec![
                element(RefKind::Equation, "x = y", Some("Sets x to y.")),
                element(RefKind::Figure, "Figure 3. A plot.", None),
            ],
            ..chunk()
        };
        let folded = chunk_vector(None, &[ContextPart::Title, ContextPart::ElementDescriptions]);
        assert_eq!(
            folded.chunk_text("A Paper", "", &chunk).as_deref(),
            Some("A Paper\nEquation (3): Sets x to y.\n\nBody text.\n\n$$x = y$$"),
            "one line per described element"
        );
    }

    #[test]
    fn a_chunk_over_max_input_tokens_leaves_out_descriptions_then_its_note() {
        let long = "word ".repeat(40);
        let chunk = Chunk {
            enrichment: Some(long.clone()),
            elements: vec![
                element(RefKind::Equation, "x = y", Some(&long)),
                Element {
                    labels: vec!["4".into()],
                    ..element(RefKind::Equation, "a = b", Some(&long))
                },
            ],
            ..chunk()
        };
        let vector = chunk_vector(None, &[ContextPart::Enrichment, ContextPart::ElementDescriptions]);
        let text = |limit| vector.chunk_text_within("", "", &chunk, limit);
        let full = vector.chunk_text("", "", &chunk);
        assert_eq!(text(None), (full.clone(), 0));
        let tokens = |text: &Option<String>| (text.as_ref().expect("text").chars().count() as u64).div_ceil(2);
        let full_tokens = tokens(&full);
        assert_eq!(text(Some(full_tokens)), (full, 0), "fits exactly");
        let (one_out, left) = text(Some(full_tokens - 1));
        assert_eq!(left, 1);
        let one_out = one_out.expect("text");
        assert!(one_out.contains("Equation (3):") && !one_out.contains("Equation (4):"), "{one_out}");
        let (bare, left) = text(Some(1));
        assert_eq!(bare.as_deref(), Some("Body text.\n\n$$x = y$$"), "the chunk's own text stays");
        assert_eq!(left, 3);
    }

    #[test]
    fn image_vectors_take_the_figure_image_as_a_data_url() {
        let pictures = VectorConfig {
            name: "pictures".into(),
            kind: VectorKind::Dense {
                embedding: "e".into(),
            },
            composition: Composition::Image {
                level: Level::Figure,
            },
        };
        let images = BTreeMap::from([("images/a.png".to_owned(), vec![1, 2, 3])]);
        let figure = |image: &str| Element {
            image: Some(image.into()),
            ..element(RefKind::Figure, "Figure 3. A plot.", Some("A plot."))
        };
        assert_eq!(
            pictures.image_input(&figure("images/a.png"), &images).as_deref(),
            Some("data:image/png;base64,AQID")
        );
        assert_eq!(pictures.image_input(&figure("images/b.png"), &images), None, "not in the result");
        let table = Element {
            image: Some("images/a.png".into()),
            ..element(RefKind::Table, "Table 1.", None)
        };
        assert_eq!(pictures.image_input(&table, &images), None, "figures only");
        assert_eq!(pictures.element_text("T", "", &chunk(), &figure("images/a.png")), None, "no text");
    }

    fn document_vector(fields: &[&str]) -> VectorConfig {
        VectorConfig {
            name: "paper".into(),
            kind: VectorKind::Dense {
                embedding: "e".into(),
            },
            composition: Composition::Document {
                fields: fields.iter().map(|field| (*field).to_owned()).collect(),
            },
        }
    }

    #[test]
    fn document_text_labels_each_field_with_a_value() {
        let parent = json!({
            "title": "A  Paper", "abstractNote": "We study\nmeans.", "tags": ["ml", "stats"],
            "creators": ["Lovelace, Ada", "Turing"], "year": 2019
        });
        let vector = document_vector(&["title", "tags", "creators", "year", "abstractNote", "DOI"]);
        assert_eq!(
            vector.document_text(&parent).as_deref(),
            Some(
                "title: A Paper\ntags: ml, stats\ncreators: Lovelace, Ada; Turing\nyear: 2019\nabstractNote: We study \
                 means."
            )
        );
        assert_eq!(document_vector(&["DOI"]).document_text(&parent), None, "no value, no point vector");
        assert_eq!(document_vector(&["title"]).chunk_text("t", "", &chunk()), None, "levels do not mix");
        assert_eq!(chunk_vector(None, &[]).document_text(&parent), None);
    }

    #[test]
    fn definitions_cover_the_endpoint_identity_but_not_scheduling() {
        let endpoint = EmbeddingConfig::for_test("http://localhost:11434/v1", "m");
        let mut profiles = Profiles {
            embeddings: BTreeMap::from([("e".to_owned(), endpoint.clone())]),
            ..Profiles::default()
        };
        let vector = document_vector(&["title"]);
        let base = profiles.definition(&vector);
        assert_eq!(base["embedding"]["model"], "m");
        // The provider is no input: the same ID elsewhere, or another ID cached as `m`, is the same model.
        let moved = EmbeddingConfig::for_test("https://provider.example/v1", "m");
        let mut elsewhere = profiles.clone();
        elsewhere.embeddings.insert("e".to_owned(), moved);
        assert_eq!(elsewhere.definition(&vector), base);
        let aliased = |base_url: &str, model: &str| {
            let mut aliased = profiles.clone();
            let endpoint = EmbeddingConfig {
                cache_as: Some("m".into()),
                ..EmbeddingConfig::for_test(base_url, model)
            };
            aliased.embeddings.insert("e".to_owned(), endpoint);
            aliased.definition(&vector)
        };
        let hosted = aliased("https://provider.example/v1", "m:flex");
        assert_eq!(hosted, aliased("http://localhost:11434/v1", "m-q4"));
        assert_eq!(hosted, base);
        assert_eq!(base["type"], "dense");
        assert_eq!(base["level"], "document");
        let scheduling = EmbeddingConfig {
            concurrency: 16,
            batch_size: 7,
            query_prefix: "q: ".into(),
            prices: crate::semantic::usage::Prices {
                per_million_input_tokens: Some(0.02),
                ..Default::default()
            },
            ..endpoint.clone()
        };
        profiles.embeddings.insert("e".into(), scheduling);
        assert_eq!(profiles.definition(&vector), base, "scheduling, query keys and prices are not definition inputs");
        let prefixed = EmbeddingConfig {
            document_prefix: "passage: ".into(),
            ..endpoint
        };
        profiles.embeddings.insert("e".into(), prefixed);
        assert_ne!(profiles.definition(&vector), base);
        let bm25 = profiles.definition(&chunk_vector(Some(&["text"]), &[ContextPart::Headings]));
        assert_eq!(bm25["type"], "bm25");
        assert_eq!(bm25["language"], "english");
        assert_eq!(bm25["blocks"], json!(["text"]));
        assert_eq!(bm25["context"], json!(["headings"]));
    }

    #[test]
    fn default_stopwords_are_lowercase_single_tokens() {
        for word in DEFAULT_KEYWORD_STOPWORDS {
            assert!(!word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase()), "{word}");
        }
        assert!(SNOWBALL_LANGUAGES.contains(&Bm25Config::default().language.as_str()));
    }
}
