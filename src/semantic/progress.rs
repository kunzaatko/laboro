//! Display-only progress reporting for the index commands.
//!
//! `status`, `extract`, `sync` and `eval` report what they are doing through a [`Progress`] trait
//! object. The hook only observes: nothing it does feeds back into the run, so [`NoProgress`] is a
//! complete implementation and the domain stays testable without a terminal. The CLI renders the
//! events as a spinner and progress bars on terminals and as plain lines otherwise.
//!
//! Targets run concurrently, so every target event carries the target's [`TargetId`]. Work is
//! weighted: [`Progress::planned`] announces each target's pages, and each [`Lane`] counts its
//! own units (pages, enrichment requests, chunks) through [`Progress::queued`] and
//! [`Progress::advance`]. A display times the work from [`Progress::working`], sent when a
//! request gets its slot of the service's limit, so that waiting in a queue is not counted as
//! work; units answered from a cache arrive through [`Progress::reused`].

use std::fmt;
use std::time::Duration;

use crate::semantic::usage::{Key, Tally};

/// A target's position in the run's plan; tells concurrent targets apart.
pub(crate) type TargetId = usize;

/// A stage of the pipeline with its own progress bar and unit of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Lane {
    /// MinerU extraction; counts PDF pages.
    Extract,
    /// Enrichment; counts the chunk targets to annotate (requests or cache hits).
    Enrich,
    /// Embedding; counts chunks.
    Embed,
}

impl Lane {
    pub(crate) const ALL: [Self; 3] = [Self::Extract, Self::Enrich, Self::Embed];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Extract => "extract",
            Self::Enrich => "enrich",
            Self::Embed => "embed",
        }
    }

    /// The unit the lane counts.
    pub(crate) const fn unit(self) -> &'static str {
        match self {
            Self::Extract => "pages",
            Self::Enrich => "requests",
            Self::Embed => "chunks",
        }
    }
}

/// The work one target stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TargetWeight {
    pub(crate) id: TargetId,
    /// PDF pages: the unit of the overall bar (`eval` uses one per query).
    pub(crate) pages: u32,
    /// The page count is a size-based estimate until [`Progress::pages`] corrects it.
    pub(crate) estimated: bool,
    /// The PDF's size, when known: what an extraction uploads.
    pub(crate) bytes: Option<u64>,
    /// The target goes through the extraction lane.
    pub(crate) extract: bool,
    /// The target's chunks are enriched.
    pub(crate) enrich: bool,
    /// The target's chunks are embedded.
    pub(crate) embed: bool,
}

impl TargetWeight {
    /// A target without pages or stages: an `eval` query, an identifier to look up.
    pub(crate) const fn plain(id: TargetId) -> Self {
        Self {
            id,
            pages: 1,
            estimated: false,
            bytes: None,
            extract: false,
            enrich: false,
            embed: false,
        }
    }
}

/// The stage of one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Reading the MinerU result from the cache.
    Read,
    /// Extracting the PDF through MinerU.
    Extract,
    Chunk,
    Enrich,
    Embed,
    /// Writing to (or deleting from) Qdrant.
    Write,
}

impl Stage {
    /// The lane whose units this stage works on.
    pub(crate) const fn lane(self) -> Option<Lane> {
        match self {
            Self::Extract => Some(Lane::Extract),
            Self::Enrich => Some(Lane::Enrich),
            Self::Embed => Some(Lane::Embed),
            Self::Read | Self::Chunk | Self::Write => None,
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Read => "read",
            Self::Extract => "extract",
            Self::Chunk => "chunk",
            Self::Enrich => "enrich",
            Self::Embed => "embed",
            Self::Write => "write",
        })
    }
}

/// What happens to one PDF at the MinerU server, in order, as its client sees it. Status events
/// ([`MineruEvent::Queued`], [`MineruEvent::Parsing`]) are sent when the status changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum MineruEvent {
    /// The PDF's `bytes` are being sent; not sent when the server already holds the file.
    Uploading {
        bytes: u64,
    },
    Uploaded,
    /// The server holds the file in its queue.
    Queued,
    /// The server is parsing the file.
    Parsing,
    /// The server finished parsing it. `took` is the server's own parse time, `span` its start and
    /// end in seconds since the Unix epoch on the server's clock, when the server reported them.
    Parsed {
        took: Option<Duration>,
        span: Option<(f64, f64)>,
    },
    /// The result ZIP is arriving; `bytes` is its size when the server announced it.
    Downloading {
        bytes: Option<u64>,
    },
    Downloaded {
        bytes: u64,
    },
}

/// A planning step, shown before any target starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    ConnectingQdrant,
    ConnectingZotero,
    ListingLibrary,
    /// Reading the attachment lists of `done` of `total` parent items.
    ListingAttachments {
        done: usize,
        total: usize,
    },
    /// Inspecting `done` of `total` attachments (cache status, file location).
    InspectingAttachments {
        done: usize,
        total: usize,
    },
    ReadingCollection,
    CheckingMineru,
    /// Reading the page counts of `done` of `total` targets.
    CountingPages {
        done: usize,
        total: usize,
    },
    ScanningCaches,
    /// Checking the cached answers and vectors of `done` of `total` PDFs to re-index.
    CheckingCachedWork {
        done: usize,
        total: usize,
    },
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConnectingQdrant => f.write_str("connecting to Qdrant"),
            Self::ConnectingZotero => f.write_str("connecting to Zotero"),
            Self::ListingLibrary => f.write_str("listing the Zotero library"),
            Self::ListingAttachments {
                done,
                total,
            } => write!(f, "listing attachments of items {done}/{total}"),
            Self::InspectingAttachments {
                done,
                total,
            } => write!(f, "inspecting attachments {done}/{total}"),
            Self::ReadingCollection => f.write_str("reading the collection state"),
            Self::CheckingMineru => f.write_str("checking the MinerU server"),
            Self::CountingPages {
                done,
                total,
            } => write!(f, "counting pages {done}/{total}"),
            Self::ScanningCaches => f.write_str("scanning the caches"),
            Self::CheckingCachedWork {
                done,
                total,
            } => write!(f, "checking cached answers {done}/{total}"),
        }
    }
}

/// What a planned or performed action does, as a diff marks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// Something new: an attachment to index, an item to add, a field to fill.
    Add,
    /// Something existing changes: a re-index, a metadata update, a kept conflict.
    Modify,
    /// Something is removed.
    Delete,
    /// Nothing changes: unchanged, cached or skipped.
    Same,
    /// The action failed or cannot be taken.
    Fail,
}

impl Change {
    pub(crate) const fn symbol(self) -> char {
        match self {
            Self::Add => '+',
            Self::Modify => '~',
            Self::Delete => '-',
            Self::Same => '=',
            Self::Fail => '!',
        }
    }
}

/// One row of a plan or a result: its change, fixed columns (`head`), a title (or another long
/// value) a terminal may shorten and the rest (`tail`). Displayed whole: `+ index main Title [KEY]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) change: Change,
    pub(crate) head: String,
    pub(crate) title: Option<String>,
    pub(crate) tail: String,
}

impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts = [self.head.as_str(), self.title.as_deref().unwrap_or_default(), self.tail.as_str()];
        write!(f, "{}", self.change.symbol())?;
        for part in parts.into_iter().filter(|part| !part.is_empty()) {
            write!(f, " {part}")?;
        }
        Ok(())
    }
}

/// How much a log line matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    Error,
    Warning,
    Note,
}

/// Receives progress events. Every method defaults to doing nothing.
///
/// Object-safe on purpose: runs take a `&dyn Progress`, so the CLI renderer and [`NoProgress`]
/// share one code path without making the domain generic over it.
pub(crate) trait Progress: Sync {
    /// The planning step the command is on.
    fn step(&self, _step: Step) {}
    /// The targets the run will report through [`Progress::finished`], with their weights.
    fn planned(&self, _targets: &[TargetWeight]) {}
    /// A target starts; `label` names it (title and key) without local paths.
    fn started(&self, _id: TargetId, _label: &str) {}
    /// The target entered `stage`.
    fn stage(&self, _id: TargetId, _stage: Stage) {}
    /// The target's PDF moved on at the MinerU server (uploaded, queued, parsed, downloaded).
    fn mineru(&self, _id: TargetId, _event: MineruEvent) {}
    /// The target's real page count, replacing an estimate.
    fn pages(&self, _id: TargetId, _pages: u32) {}
    /// The target adds `units` of work to `lane` (known once it is chunked).
    fn queued(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// The target's next embedding work goes to the endpoint `[embeddings.NAME]`.
    fn embedding(&self, _id: TargetId, _name: &str) {}
    /// A request for `units` of the target's work in `lane` got its slot of the service's limit
    /// and was sent; its [`Progress::advance`] follows when it is answered.
    fn working(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// The target completed `units` of work in `lane`.
    fn advance(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// `units` of the target's work in `lane` were answered from a cache, without a request.
    fn reused(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// Model requests spent `tally` under `key` (enrichment, embedding, rerank).
    fn spent(&self, _key: &Key, _tally: &Tally) {}
    /// The target is done, `ok` unless it failed; `row` is its result row, when it has one.
    fn finished(&self, _id: TargetId, _ok: bool, _row: Option<&Row>) {}
    /// A row that is no target result: a plan row, a skipped attachment.
    fn row(&self, _row: &Row) {}
    /// A warning, error or note: refused deletions, failed lookups, document point results.
    fn log(&self, _level: Level, _message: &str) {}
}

/// Ignores every event: runs need no display to be correct.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NoProgress;

impl Progress for NoProgress {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_name_what_is_collected() {
        assert_eq!(
            Step::InspectingAttachments {
                done: 3,
                total: 40
            }
            .to_string(),
            "inspecting attachments 3/40"
        );
    }
}
