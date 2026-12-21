//! Pipeline snapshots: how real papers are chunked, enriched and embedded, for human review.
//!
//! The papers are standard-tier MinerU 4.4.6 results of
//!
//! - Aydın et al., "An LED-Based structured illumination microscope using a digital micromirror
//!   device and GPU accelerated image reconstruction", PLOS ONE 17(9): e0273990 (2022), CC BY 4.0
//!   (snapshots in `snapshots/pipeline/`);
//! - Shiba, Aoki and Gallego, "A Fast Geometric Regularizer to Mitigate Event Collapse in the
//!   Contrast Maximization Framework", arXiv:2212.07350v1 (2022), doi:10.48550/arXiv.2212.07350,
//!   published in Advanced Intelligent Systems (2023), doi:10.1002/aisy.202200251, CC BY 4.0, for
//!   its tables (snapshots in `snapshots/pipeline/event_collapse/`).
//!
//! Each runs through sync's own code ([`super::sync::compose_points`]) with `sample.toml` plus
//! every enrichment target and element vector, against a stub server: enrichment outputs are
//! `[stub ...]` markers naming their chunk or element, and images are placeholders. The snapshots:
//!
//! 1. `chunks`: every chunk with its pages, headings, block types, elements and text;
//! 2. `elements`: every equation run, figure and table;
//! 3. `enrich-*`: per target, the system prompt and every request's user message;
//! 4. `embed-*`: per vector, the exact input of every point;
//! 5. `payloads`: one chunk, element and document point as indexed.
//!
//! Review changes with `just snapshots` (`cargo insta test --review`).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use httpmock::prelude::*;
use httpmock::{HttpMockRequest, HttpMockResponse};
use serde_json::{Value, json};

use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::embedding_cache::EmbeddingCache;
use crate::semantic::enrich::{Enricher, Target};
use crate::semantic::mineru::chunker::{Chunk, Element, UNIT_SEPARATOR, chunk_document};
use crate::semantic::mineru::document;
use crate::semantic::mineru::references::RefKind;
use crate::semantic::profiles::{IndexConfig, VectorConfig, VectorKind};
use crate::semantic::qdrant::{Point, VectorValue};
use crate::semantic::sync::{Settings, compose_points};

const STRUCTURED: &[u8] = include_bytes!("mineru/fixtures/standard_structured_content_full.json");
const EVENT_COLLAPSE: &[u8] = include_bytes!("mineru/fixtures/event_collapse_structured_content.json");

/// A fixture paper: its MinerU result, its hand-written Zotero items and where its snapshots go.
struct Paper {
    structured: &'static [u8],
    parent: fn() -> Value,
    attachment: fn() -> Value,
    snapshots: &'static str,
    /// The kind of element whose points `payloads` shows.
    payloads: RefKind,
}

/// Every enrichment target, element vectors of each kind and a figure image vector, on top of
/// `sample.toml`, in one extra index.
const EXTRA_TOML: &str = r#"
[embeddings.images]
model = "image-embedding"
dimensions = 8
image = true

[vectors.equations]
type = "dense"
level = "equation"
embedding = "qwen3"
context = ["headings", "preceding"]

[vectors.equation_keywords]
type = "bm25"
level = "equation"
parts = ["content"]

[vectors.figures]
type = "dense"
level = "figure"
embedding = "qwen3"
context = ["title", "headings"]

[vectors.tables]
type = "dense"
level = "table"
embedding = "qwen3"
context = ["title", "headings"]

[vectors.figure_images]
type = "image"
level = "figure"
embedding = "images"

[indexes.everything]
collection = "laboro_everything"
vectors = ["body", "keywords", "paper", "equations", "equation_keywords", "figures", "tables", "figure_images"]

[models.local]
model = "gemma4:e2b"

[models.vision]
model = "vision-model"
vision = true

[enrichment.context]
model = "local"

[enrichment.equations]
model = "local"

[enrichment.figures]
model = "vision"

[enrichment.tables]
model = "local"
"#;

/// The paper's Zotero item data, written by hand.
fn parent() -> Value {
    let author = |first: &str, last: &str| json!({"creatorType": "author", "firstName": first, "lastName": last});
    json!({
        "key": "SIMLED22",
        "version": 1,
        "itemType": "journalArticle",
        "title": "An LED-Based structured illumination microscope using a digital micromirror device and GPU \
                  accelerated image reconstruction",
        "creators": [
            author("Musa", "Aydın"),
            author("Yiğit", "Uysallı"),
            author("Ekin", "Özgönül"),
            author("Berna", "Morova"),
            author("Fatmanur", "Tiryaki"),
            author("Elif Nur", "Firat-Karalar"),
            author("Buket", "Doğan"),
            author("Alper", "Kiraz"),
        ],
        "abstractNote": "When combined with computational approaches, fluorescence imaging becomes one of the most \
            powerful tools in biomedical research. It is possible to achieve resolution figures beyond the diffraction \
            limit, and improve the performance and flexibility of high-resolution imaging systems with techniques such \
            as structured illumination microscopy (SIM) reconstruction. In this study, the hardware and software \
            implementation of an LED-based superresolution imaging system using SIM employing GPU accelerated parallel \
            image reconstruction is presented. The sample is illuminated with two-dimensional sinusoidal patterns with \
            various orientations and lateral phase shifts generated using a digital micromirror device (DMD). SIM \
            reconstruction is carried out in frequency space using parallel CUDA kernel functions. Furthermore, a \
            general purpose toolbox for the parallel image reconstruction algorithm and an infrastructure that allows \
            all users to perform parallel operations on images without developing any CUDA kernel code is presented. \
            The developed image reconstruction algorithm was run separately on a CPU and a GPU. Two different SIM \
            reconstruction algorithms have been developed for the CPU as mono-thread CPU algorithm and multi-thread \
            OpenMP CPU algorithm. SIM reconstruction of 1024 × 1024 px images was achieved in 1.49 s using GPU \
            computation, indicating an enhancement by ∼28 and ∼20 in computation time when compared with mono-thread \
            CPU computation and multi-thread OpenMP CPU computation, respectively.",
        "publicationTitle": "PLOS ONE",
        "volume": "17",
        "issue": "9",
        "pages": "e0273990",
        "date": "2022-09-09",
        "DOI": "10.1371/journal.pone.0273990",
        "rights": "CC BY 4.0",
        "tags": [{"tag": "structured illumination microscopy"}, {"tag": "GPU computing"}],
    })
}

fn attachment() -> Value {
    json!({
        "key": "SIMPDF22",
        "version": 1,
        "itemType": "attachment",
        "parentItem": "SIMLED22",
        "title": "Full Text PDF",
        "filename": "journal.pone.0273990.pdf",
        "contentType": "application/pdf",
    })
}

fn event_collapse_parent() -> Value {
    let author = |first: &str, last: &str| json!({"creatorType": "author", "firstName": first, "lastName": last});
    json!({
        "key": "EVCOLL22",
        "version": 1,
        "itemType": "preprint",
        "title": "A Fast Geometric Regularizer to Mitigate Event Collapse in the Contrast Maximization Framework",
        "creators": [author("Shintaro", "Shiba"), author("Yoshimitsu", "Aoki"), author("Guillermo", "Gallego")],
        "abstractNote": "Event cameras are emerging vision sensors and their advantages are suitable for various \
            applications such as autonomous robots. Contrast maximization (CMax), which provides state-of-the-art \
            accuracy on motion estimation using events, may suffer from an overfitting problem called event collapse. \
            Prior works are computationally expensive or cannot alleviate the overfitting, which undermines the \
            benefits of the CMax framework. We propose a novel, computationally efficient regularizer based on \
            geometric principles to mitigate event collapse. The experiments show that the proposed regularizer \
            achieves state-of-the-art accuracy results, while its reduced computational complexity makes it two to \
            four times faster than previous approaches. To the best of our knowledge, our regularizer is the only \
            effective solution for event collapse without trading off runtime. We hope our work opens the door for \
            future applications that unlocks the advantages of event cameras.",
        "repository": "arXiv",
        "archiveID": "arXiv:2212.07350",
        "date": "2022-12-14",
        "DOI": "10.48550/arXiv.2212.07350",
        "rights": "CC BY 4.0",
        "tags": [{"tag": "event cameras"}, {"tag": "contrast maximization"}],
    })
}

fn event_collapse_attachment() -> Value {
    json!({
        "key": "EVCPDF22",
        "version": 1,
        "itemType": "attachment",
        "parentItem": "EVCOLL22",
        "title": "Preprint PDF",
        "filename": "2212.07350v1.pdf",
        "contentType": "application/pdf",
    })
}

/// What a chat request is about: a chunk's context note, or an element's description.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Subject {
    /// A context region, by the first chunk holding its opening paragraph.
    Region(usize),
    /// The chunk holding it and its ordinal.
    Element(usize, usize),
}

/// The subject of a chat request's user message, recognised by the passage or element it quotes.
fn subject(user: &str, chunks: &[Chunk]) -> Option<Subject> {
    let mut elements = chunks.iter().flat_map(|chunk| chunk.elements.iter());
    let element = elements.find(|element| {
        user.contains(&format!("Element: {}\n", element.heading()))
            && user.contains(&format!("\n{}\n</", element.content))
    });
    if let Some(element) = element {
        return Some(Subject::Element(element.chunk_ordinal, element.ordinal));
    }
    let passage = user.split("<passage>\n").nth(1)?.split("\n</passage>").next()?;
    let opening: String = passage.split(UNIT_SEPARATOR).next()?.chars().take(80).collect();
    chunks.iter().find(|chunk| chunk.text.contains(&opening)).map(|chunk| Subject::Region(chunk.ordinal))
}

/// The element with `ordinal`.
fn element(chunks: &[Chunk], ordinal: usize) -> &Element {
    chunks.iter().flat_map(|chunk| chunk.elements.iter()).find(|element| element.ordinal == ordinal).expect("element")
}

/// The stub output for a subject, naming it.
fn stub(subject: Subject, chunks: &[Chunk]) -> String {
    match subject {
        Subject::Region(ordinal) => format!("[stub context note for the region at chunk {ordinal}]"),
        Subject::Element(_, ordinal) => {
            format!("[stub description of {} (element {ordinal})]", element(chunks, ordinal).heading())
        }
    }
}

fn user_text(body: &Value) -> String {
    let content = &body["messages"][1]["content"];
    match content.as_str() {
        Some(text) => text.to_owned(),
        None => content[0]["text"].as_str().unwrap_or_default().to_owned(),
    }
}

/// Answers chat requests with stub outputs and records every request body.
fn chat_responder(
    chunks: Arc<Vec<Chunk>>,
    seen: Arc<Mutex<Vec<Value>>>,
) -> impl Fn(&HttpMockRequest) -> HttpMockResponse + Send + Sync + 'static {
    move |request| {
        let body: Value = serde_json::from_slice(request.body_ref()).unwrap_or_default();
        let Some(subject) = subject(&user_text(&body), &chunks) else {
            return HttpMockResponse::builder().status(400).body("unrecognised prompt").build();
        };
        seen.lock().expect("lock").push(body);
        let reply = json!({"choices": [{"message": {"role": "assistant", "content": stub(subject, &chunks)}}]});
        HttpMockResponse::builder().status(200).body(reply.to_string()).build()
    }
}

/// Answers embedding requests and records every input: the value of input `n` is `[n, 0, ...]`,
/// so each point's dense vectors name the input they were made from.
fn embedding_responder(
    seen: Arc<Mutex<Vec<Value>>>,
) -> impl Fn(&HttpMockRequest) -> HttpMockResponse + Send + Sync + 'static {
    move |request| {
        let body: Value = serde_json::from_slice(request.body_ref()).unwrap_or_default();
        let width = body["dimensions"].as_u64().unwrap_or(1) as usize;
        let mut seen = seen.lock().expect("lock");
        let data: Vec<Value> = body["input"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, input)| {
                let mut embedding = vec![0.0_f32; width];
                embedding[0] = seen.len() as f32;
                seen.push(input.clone());
                json!({"index": index, "embedding": embedding})
            })
            .collect();
        HttpMockResponse::builder().status(200).body(json!({"data": data}).to_string()).build()
    }
}

/// Renders image data URLs as `<image NAME>`.
struct Images {
    bytes: BTreeMap<String, Vec<u8>>,
    names: BTreeMap<String, String>,
}

impl Images {
    /// Placeholder bytes for every image the chunks name.
    fn of(chunks: &[Chunk]) -> Self {
        let names = chunks.iter().flat_map(|chunk| {
            chunk.images.iter().chain(chunk.elements.iter().filter_map(|element| element.image.as_ref()))
        });
        let bytes: BTreeMap<String, Vec<u8>> =
            names.map(|name| (name.clone(), format!("placeholder {name}").into_bytes())).collect();
        let names = bytes
            .iter()
            .filter_map(|(name, bytes)| Some((crate::semantic::cache::image_data_url(name, bytes)?, name.clone())))
            .collect();
        Self {
            bytes,
            names,
        }
    }

    fn render(&self, url: &str) -> String {
        match self.names.get(url) {
            Some(name) => format!("<image {name}>"),
            None if url.starts_with("data:") => "<image not in the result>".to_owned(),
            None => url.to_owned(),
        }
    }
}

fn header(out: &mut String, title: &str) {
    let _ = writeln!(out, "\n=== {title} ===");
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_owned()
    } else {
        items.join(", ")
    }
}

fn render_chunks(chunks: &[Chunk], index: &IndexConfig) -> String {
    let config = &index.chunking;
    let mut out = format!(
        "{} chunks; target {} / max {} / min {} chars; bibliography {:?}; dropped: {}\n",
        chunks.len(),
        config.target_chars,
        config.max_chars,
        config.min_chars,
        config.bibliography,
        config.drop.join(", "),
    );
    for chunk in chunks {
        let pages: Vec<String> = chunk.pages.iter().map(u32::to_string).collect();
        header(
            &mut out,
            &format!("chunk {} · pages {} · {} chars", chunk.ordinal, list(&pages), chunk.text.chars().count()),
        );
        let _ = writeln!(out, "headings: {}", chunk.heading_path.join(" > "));
        let _ = writeln!(out, "blocks: {}", list(&chunk.block_types));
        if chunk.bibliography {
            let _ = writeln!(out, "bibliography: yes");
        }
        if chunk.front_matter {
            let _ = writeln!(out, "front matter: yes");
        }
        let elements: Vec<String> = chunk
            .elements
            .iter()
            .map(|element| format!("{} (element {})", element.heading(), element.ordinal))
            .collect();
        let _ = writeln!(out, "elements: {}", list(&elements));
        for reference in &chunk.references {
            let _ = writeln!(out, "reference: {}", reference.line());
        }
        let _ = writeln!(out, "---\n{}", chunk.text);
    }
    out
}

fn render_elements(chunks: &[Chunk]) -> String {
    let elements: Vec<&Element> = chunks.iter().flat_map(|chunk| chunk.elements.iter()).collect();
    let mut out = format!("{} elements\n", elements.len());
    for element in elements {
        header(
            &mut out,
            &format!(
                "element {} · {} · chunk {} · page {}",
                element.ordinal,
                element.heading(),
                element.chunk_ordinal,
                element.page
            ),
        );
        let chunk = &chunks[element.chunk_ordinal];
        let _ = writeln!(out, "headings: {}", chunk.heading_path.join(" > "));
        if let Some(image) = &element.image {
            let _ = writeln!(out, "image: {image}");
        }
        let _ = writeln!(out, "preceding: {}", element.preceding);
        for mention in &element.mentions {
            let _ = writeln!(out, "mention: {mention}");
        }
        let _ = writeln!(out, "---\n{}", element.content);
    }
    out
}

/// One snapshot per target: the request settings and system prompt once, then every request.
fn render_requests(bodies: &[Value], chunks: &[Chunk], images: &Images) -> BTreeMap<&'static str, String> {
    let mut by_target: BTreeMap<&'static str, Vec<(Subject, &Value)>> = BTreeMap::new();
    for body in bodies {
        let subject = subject(&user_text(body), chunks).expect("recorded requests are recognised");
        let target = match subject {
            Subject::Region(_) => Target::Context,
            Subject::Element(_, ordinal) => Target::of(element(chunks, ordinal).kind),
        };
        by_target.entry(target.as_str()).or_default().push((subject, body));
    }
    by_target
        .into_iter()
        .map(|(target, mut requests)| {
            requests.sort_by_key(|(subject, _)| *subject);
            let first = requests[0].1;
            let mut settings = first.clone();
            if let Some(object) = settings.as_object_mut() {
                object.remove("messages");
                object.remove("model");
            }
            let system = first["messages"][0]["content"].as_str().unwrap_or_default();
            let mut out = format!("{} requests; body besides model and messages: {settings}\n", requests.len());
            let _ = writeln!(out, "\nsystem prompt:\n{system}");
            for (subject, body) in requests {
                assert_eq!(body["messages"][0]["content"].as_str(), Some(system), "one system prompt per target");
                let title = match subject {
                    Subject::Region(ordinal) => format!("region at chunk {ordinal}"),
                    Subject::Element(chunk, ordinal) => {
                        format!("{} (element {ordinal}) · chunk {chunk}", element(chunks, ordinal).heading())
                    }
                };
                header(&mut out, &format!("{title} · model {}", body["model"].as_str().unwrap_or_default()));
                let content = &body["messages"][1]["content"];
                match content.as_array() {
                    None => out.push_str(content.as_str().unwrap_or_default()),
                    Some(parts) => {
                        for part in parts {
                            match part["type"].as_str() {
                                Some("text") => out.push_str(part["text"].as_str().unwrap_or_default()),
                                _ => {
                                    let url = part["image_url"]["url"].as_str().unwrap_or_default();
                                    let _ = write!(
                                        out,
                                        "\n[{}] {}",
                                        part["type"].as_str().unwrap_or_default(),
                                        images.render(url)
                                    );
                                }
                            }
                        }
                    }
                }
                out.push('\n');
            }
            (target, out)
        })
        .collect()
}

/// The label of a point: its chunk, element or item.
fn label(point: &Point, chunks: &[Chunk]) -> String {
    let payload = &point.payload;
    let ordinal = |pointer: &str| payload.pointer(pointer).and_then(Value::as_u64).unwrap_or_default() as usize;
    match payload["index"]["level"].as_str() {
        Some("chunk") => format!("chunk {}", ordinal("/chunk/ordinal")),
        Some("document") => {
            format!("document {}", payload["zotero"]["parent_item"]["key"].as_str().unwrap_or_default())
        }
        _ => {
            let element = element(chunks, ordinal("/element/ordinal"));
            format!("{} (element {}) · chunk {}", element.heading(), element.ordinal, element.chunk_ordinal)
        }
    }
}

/// One snapshot per vector: how it is computed, then every point's input.
fn render_inputs(
    points: &[Point],
    vectors: &[&VectorConfig],
    settings: &Settings<'_>,
    inputs: &[Value],
    chunks: &[Chunk],
    images: &Images,
) -> Vec<(String, String)> {
    vectors
        .iter()
        .map(|vector| {
            let how = match &vector.kind {
                VectorKind::Dense {
                    embedding,
                } => {
                    let endpoint = &settings.profiles.embeddings[embedding];
                    let what = if vector.is_image() {
                        "image"
                    } else {
                        "dense"
                    };
                    format!(
                        "{what}, embedded by [embeddings.{embedding}] (model {}, document prefix {:?})",
                        endpoint.model, endpoint.document_prefix
                    )
                }
                VectorKind::Bm25(config) => {
                    format!("BM25, computed by Qdrant from the text (language {})", config.language)
                }
            };
            let embedded: Vec<&Point> =
                points.iter().filter(|point| point.vectors.contains_key(&vector.name)).collect();
            let mut out = format!("{} level, {how}; {} points\n", vector.level().as_str(), embedded.len());
            for point in embedded {
                header(&mut out, &label(point, chunks));
                let input = match &point.vectors[&vector.name] {
                    VectorValue::Bm25 {
                        text,
                        ..
                    } => text.clone(),
                    VectorValue::Dense(values) => match &inputs[values[0] as usize] {
                        Value::String(text) => text.clone(),
                        image => images.render(image["content"][0]["image_url"]["url"].as_str().unwrap_or_default()),
                    },
                };
                let _ = writeln!(out, "{input}");
            }
            (vector.name.clone(), out)
        })
        .collect()
}

/// A chunk point holding the first element of `kind`, that element's point and the document point,
/// with `index.indexed_at` masked.
fn render_payloads(points: &[Point], chunks: &[Chunk], kind: RefKind) -> String {
    let shown = chunks.iter().flat_map(|chunk| chunk.elements.iter()).find(|element| element.kind == kind);
    let shown = shown.expect("the paper has such an element");
    let level = |point: &&Point| point.payload["index"]["level"].as_str().unwrap_or_default().to_owned();
    let picked = points.iter().filter(|point| match level(point).as_str() {
        "chunk" => point.payload["chunk"]["ordinal"] == json!(shown.chunk_ordinal),
        "document" => true,
        _ => point.payload["element"]["ordinal"] == json!(shown.ordinal),
    });
    let mut out = String::new();
    for point in picked {
        let mut payload = point.payload.clone();
        payload["index"]["indexed_at"] = json!("<indexed_at>");
        header(&mut out, &format!("{} · point {}", label(point, chunks), point.id));
        let _ = writeln!(out, "vectors: {}", point.vectors.keys().cloned().collect::<Vec<_>>().join(", "));
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&payload).expect("serializes"));
    }
    out
}

#[tokio::test]
async fn pipeline_snapshots() {
    snapshot_pipeline(Paper {
        structured: STRUCTURED,
        parent,
        attachment,
        snapshots: "snapshots/pipeline",
        payloads: RefKind::Figure,
    })
    .await;
}

#[tokio::test]
async fn pipeline_snapshots_with_tables() {
    snapshot_pipeline(Paper {
        structured: EVENT_COLLAPSE,
        parent: event_collapse_parent,
        attachment: event_collapse_attachment,
        snapshots: "snapshots/pipeline/event_collapse",
        payloads: RefKind::Table,
    })
    .await;
}

async fn snapshot_pipeline(paper: Paper) {
    let server = MockServer::start_async().await;
    let config = crate::config::load_text(&format!("{}\n{EXTRA_TOML}", crate::config::SAMPLE_TOML)).expect("resolves");
    let mut profiles = config.profiles().clone();
    for (name, endpoint) in &mut profiles.embeddings {
        endpoint.base_url = server.url(format!("/{name}/v1")).parse().expect("url");
    }
    let mut enrichment = config.enrichment().expect("every target is enabled");
    for target in enrichment.targets.values_mut() {
        target.model.base_url = server.url(format!("/{}/v1", target.model.name)).parse().expect("url");
    }
    let indexes = config.indexes(&["everything".to_owned()]).expect("index");
    let mineru = config.mineru();
    let settings = Settings {
        library: config.library_identity(),
        mineru: &mineru,
        enrichment: Some(&enrichment),
        profiles: &profiles,
        indexes: &indexes,
        tags: &Default::default(),
    };

    let chunks = chunk_document(&document::parse(paper.structured).expect("parses"), &indexes[0].chunking);
    let images = Images::of(&chunks);
    let chunks = Arc::new(chunks);
    let (requests, inputs) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    server.mock(|when, then| {
        when.method(POST).path_suffix("/chat/completions");
        then.respond_with(chat_responder(chunks.clone(), requests.clone()));
    });
    server.mock(|when, then| {
        when.method(POST).path_suffix("/embeddings");
        then.respond_with(embedding_responder(inputs.clone()));
    });

    let dir = tempfile::tempdir().expect("tempdir");
    let enricher = Enricher::new(&enrichment, &BTreeMap::new(), dir.path()).expect("enricher");
    let embedders: BTreeMap<String, EmbeddingClient> = profiles
        .embeddings
        .iter()
        .map(|(name, endpoint)| (name.clone(), EmbeddingClient::new(endpoint, None).expect("client")))
        .collect();
    let cache = EmbeddingCache::new(dir.path());
    let points = compose_points(
        &settings,
        &embedders,
        &cache,
        Some(&enricher),
        paper.structured,
        &images.bytes,
        &(paper.parent)(),
        &(paper.attachment)(),
        "<fingerprint>",
    )
    .await
    .expect("the pipeline runs");

    let requests = requests.lock().expect("lock").clone();
    let inputs = inputs.lock().expect("lock").clone();
    let vectors: Vec<&VectorConfig> = profiles.vectors_of(&indexes[0]).collect();
    insta::with_settings!({snapshot_path => paper.snapshots, prepend_module_to_snapshot => false}, {
        insta::assert_snapshot!("1-chunks", render_chunks(&chunks, &indexes[0]));
        insta::assert_snapshot!("2-elements", render_elements(&chunks));
        for (target, text) in render_requests(&requests, &chunks, &images) {
            insta::assert_snapshot!(format!("3-enrich-{target}"), text);
        }
        for (vector, text) in render_inputs(&points, &vectors, &settings, &inputs, &chunks, &images) {
            insta::assert_snapshot!(format!("4-embed-{vector}"), text);
        }
        insta::assert_snapshot!("5-payloads", render_payloads(&points, &chunks, paper.payloads));
    });
}
