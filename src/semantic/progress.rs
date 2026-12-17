//! Display-only progress reporting for the index commands.
//!
//! `status`, `extract`, `sync` and `eval` report what they are doing through a [`Progress`] trait
//! object. The hook only observes: nothing it does feeds back into the run, so [`NoProgress`] is a
//! complete implementation and the domain stays testable without a terminal. The CLI renders the
//! events as a spinner and progress bars on terminals and as plain lines otherwise.
//!
//! Targets run concurrently, so every target event carries the target's [`TargetId`]. Work is
//! weighted: [`Progress::planned`] announces each target's pages, and each [`Lane`] counts its
//! own units (pages, enrichment requests, chunks, attachments) through [`Progress::queued`] and
//! [`Progress::advance`].

use std::fmt;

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
    /// Qdrant writes; counts attachments.
    Write,
}

impl Lane {
    pub(crate) const ALL: [Self; 4] = [Self::Extract, Self::Enrich, Self::Embed, Self::Write];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Extract => "extract",
            Self::Enrich => "enrich",
            Self::Embed => "embed",
            Self::Write => "write",
        }
    }

    /// The unit the lane counts.
    pub(crate) const fn unit(self) -> &'static str {
        match self {
            Self::Extract => "pages",
            Self::Enrich => "requests",
            Self::Embed => "chunks",
            Self::Write => "attachments",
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
    /// The target goes through the extraction lane.
    pub(crate) extract: bool,
    /// The target is written to Qdrant (one unit of the write lane).
    pub(crate) write: bool,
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
    /// The lane whose bar lists targets in this stage.
    pub(crate) const fn lane(self) -> Option<Lane> {
        match self {
            Self::Extract => Some(Lane::Extract),
            Self::Enrich => Some(Lane::Enrich),
            Self::Embed => Some(Lane::Embed),
            Self::Write => Some(Lane::Write),
            Self::Read | Self::Chunk => None,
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
        }
    }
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
    /// The target's real page count, replacing an estimate.
    fn pages(&self, _id: TargetId, _pages: u32) {}
    /// The target adds `units` of work to `lane` (known once it is chunked).
    fn queued(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// The target completed `units` of work in `lane`.
    fn advance(&self, _id: TargetId, _lane: Lane, _units: u64) {}
    /// The target is done; `line` is its result line, when it has one.
    fn finished(&self, _id: TargetId, _line: Option<&str>) {}
    /// A line that is not a target result: skips, failed lookups, deletion notices, plan rows.
    fn note(&self, _line: &str) {}
}

/// Ignores every event: runs need no display to be correct.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NoProgress;

impl Progress for NoProgress {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_render_as_the_documented_labels() {
        let labels: Vec<String> =
            [Stage::Read, Stage::Extract, Stage::Chunk, Stage::Enrich, Stage::Embed, Stage::Write]
                .iter()
                .map(ToString::to_string)
                .collect();
        assert_eq!(labels, ["read", "extract", "chunk", "enrich", "embed", "write"]);
        assert_eq!(Stage::Chunk.lane(), None);
        assert_eq!(Stage::Embed.lane(), Some(Lane::Embed));
    }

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
        assert_eq!(Step::ReadingCollection.to_string(), "reading the collection state");
    }
}
