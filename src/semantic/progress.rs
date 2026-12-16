//! Display-only progress reporting for the index commands.
//!
//! `extract`, `sync` and `eval` report what they are doing through a [`Progress`] trait object.
//! The hook only observes: nothing it does feeds back into the run, so `NoProgress` is a
//! complete implementation and the domain stays testable without a terminal. The CLI renders the
//! events as a progress bar on terminals and as plain lines otherwise.

use std::fmt;

/// The stage of the current target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Reading the MinerU result from the cache, or extracting the PDF through MinerU.
    Extract,
    Chunk,
    /// Enriching chunk `done + 1` of `total` chunks that a target applies to.
    Enrich {
        done: usize,
        total: usize,
    },
    Embed,
    /// Writing to (or deleting from) Qdrant.
    Write,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Extract => f.write_str("extract"),
            Self::Chunk => f.write_str("chunk"),
            Self::Enrich {
                done,
                total,
            } => write!(f, "enrich {done}/{total}"),
            Self::Embed => f.write_str("embed"),
            Self::Write => f.write_str("write"),
        }
    }
}

/// Receives progress events. Every method defaults to doing nothing.
///
/// Object-safe on purpose: runs take a `&dyn Progress`, so the CLI renderer and `NoProgress`
/// share one code path without making the domain generic over it.
pub(crate) trait Progress: Sync {
    /// The number of targets the run will report through [`Progress::finished`].
    fn planned(&self, _total: usize) {}
    /// A target starts; `label` names it (title and key) without local paths.
    fn started(&self, _label: &str) {}
    /// The current target entered `stage`.
    fn stage(&self, _stage: Stage) {}
    /// The current target is done; `line` is its result line, when it has one.
    fn finished(&self, _line: Option<&str>) {}
    /// A line that is not a target result: skips, failed lookups, deletion notices, plan rows.
    fn note(&self, _line: &str) {}
}

/// Ignores every event: runs need no display to be correct.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NoProgress;

#[cfg(test)]
impl Progress for NoProgress {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_render_as_the_documented_labels() {
        let labels: Vec<String> = [
            Stage::Extract,
            Stage::Chunk,
            Stage::Enrich {
                done: 2,
                total: 9,
            },
            Stage::Embed,
            Stage::Write,
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        assert_eq!(labels, ["extract", "chunk", "enrich 2/9", "embed", "write"]);
    }
}
