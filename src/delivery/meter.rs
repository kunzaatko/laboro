//! The arithmetic behind the live bars: lane counts, each document's weighted progress through
//! the stages, the stage weights measured in the run and the time left.
//!
//! A document in flight counts its pages times its weighted completion of extraction, enrichment,
//! embedding and writing; a stage it skips (a cached extraction, no enrichment) is complete, and a
//! finished document counts its full pages. A stage's weight is its share of the time per page
//! the run has measured, with benchmark-based defaults for stages not measured yet. MinerU reports
//! no page progress, so a running extraction is estimated from its elapsed time and the measured
//! seconds per page, held below [`EXTRACTION_CAP`] until the result arrives.
//!
//! Nothing here reads a clock: every event takes the `Instant` it happened at, so tests drive the
//! meter with a simulated one.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::semantic::progress::{Lane, Stage, TargetId, TargetWeight};

/// Each stage's share of a page's time until the run has measured it (extraction, enrichment,
/// embedding, writing), normalised over the stages that run.
const DEFAULT_WEIGHTS: [f64; 4] = [0.7, 0.1, 0.15, 0.05];
/// MinerU's seconds per page until the run has measured them.
const DEFAULT_SECONDS_PER_PAGE: f64 = 1.0;
/// An estimated extraction stays below this fraction until its result arrives.
const EXTRACTION_CAP: f64 = 0.9;

/// The position of a lane's entry in the per-lane arrays.
const fn slot(lane: Lane) -> usize {
    match lane {
        Lane::Extract => 0,
        Lane::Enrich => 1,
        Lane::Embed => 2,
        Lane::Write => 3,
    }
}

/// The order of the stages: a document that reached a later stage has completed the earlier ones.
const fn rank(stage: Stage) -> u8 {
    match stage {
        Stage::Extract => 0,
        Stage::Read | Stage::Chunk => 1,
        Stage::Enrich => 2,
        Stage::Embed => 3,
        Stage::Write => 4,
    }
}

const fn lane_rank(lane: Lane) -> u8 {
    match lane {
        Lane::Extract => 0,
        Lane::Enrich => 2,
        Lane::Embed => 3,
        Lane::Write => 4,
    }
}

/// A lane's completed and queued units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct LaneCount {
    pub(super) done: u64,
    pub(super) total: u64,
}

/// A planned target as the meter tracks it.
#[derive(Debug, Default)]
pub(super) struct Target {
    pub(super) label: String,
    pub(super) pages: u32,
    /// The page count is a size-based estimate.
    pub(super) estimated: bool,
    pub(super) stage: Option<Stage>,
    /// The weighted stages the target goes through, by [`slot`].
    runs: [bool; 4],
    /// The rank of the latest stage reached.
    furthest: Option<u8>,
    /// MinerU returned the result.
    extracted: bool,
    /// When MinerU was first seen parsing the target.
    parsing: Option<Instant>,
    queued: [u64; 4],
    advanced: [u64; 4],
    /// The timed stage the target is in, and since when.
    current: Option<(Lane, Instant)>,
    entered: [bool; 4],
    /// Time spent per stage, and how much of it the run's measurements already hold.
    spent: [Duration; 4],
    recorded: [Duration; 4],
    /// The target's pages are in the run's measurement of the stage.
    measured: [bool; 4],
    finished: bool,
}

impl Target {
    /// The target is in `lane`'s stage.
    pub(super) fn in_lane(&self, lane: Lane) -> bool {
        !self.finished && self.stage.and_then(Stage::lane) == Some(lane)
    }
}

/// What the bars show at one moment.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct View {
    pub(super) elapsed: Duration,
    /// Pages done (weighted) and planned.
    pub(super) overall: LaneCount,
    /// Per lane, in [`Lane::ALL`] order; extraction includes the estimated pages in flight.
    pub(super) lanes: [LaneCount; 4],
    /// `None` until something was measured.
    pub(super) left: Option<Duration>,
}

/// The live display's counts and estimates.
#[derive(Debug, Default)]
pub(super) struct Meter {
    targets: BTreeMap<TargetId, Target>,
    lanes: [LaneCount; 4],
    /// The weighted stages some target goes through.
    runs: [bool; 4],
    started: Option<Instant>,
    /// Seconds and pages measured per stage over the documents that completed it.
    measured: [(f64, u64); 4],
    /// The largest values shown so far: the bars never move backwards.
    shown_overall: f64,
    shown_extract: f64,
}

impl Meter {
    /// The targets not finished yet.
    pub(super) fn targets(&self) -> impl Iterator<Item = &Target> {
        self.targets.values().filter(|target| !target.finished)
    }

    pub(super) fn target_mut(&mut self, id: TargetId) -> Option<&mut Target> {
        self.targets.get_mut(&id).filter(|target| !target.finished)
    }

    pub(super) fn planned(&mut self, targets: &[TargetWeight], now: Instant) {
        self.started.get_or_insert(now);
        for weight in targets {
            let mut target = Target {
                pages: weight.pages,
                estimated: weight.estimated,
                runs: [weight.extract, weight.enrich, weight.embed, weight.write],
                ..Target::default()
            };
            if weight.extract {
                target.queued[slot(Lane::Extract)] = u64::from(weight.pages);
                self.lanes[slot(Lane::Extract)].total += u64::from(weight.pages);
            }
            if weight.write {
                target.queued[slot(Lane::Write)] = 1;
                self.lanes[slot(Lane::Write)].total += 1;
            }
            for (run, stage) in self.runs.iter_mut().zip(target.runs) {
                *run |= stage;
            }
            self.targets.insert(weight.id, target);
        }
    }

    /// The target entered `stage`; closes the timed stage it leaves and measures the stages it
    /// has moved past.
    pub(super) fn stage(&mut self, id: TargetId, stage: Stage, now: Instant) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| !target.finished) else {
            return;
        };
        target.stage = Some(stage);
        close(target, now);
        let rank = rank(stage);
        for lane in [Lane::Enrich, Lane::Embed] {
            if target.entered[slot(lane)] && lane_rank(lane) < rank {
                record(&mut self.measured, target, lane);
            }
        }
        if let Some(lane) = stage.lane().filter(|lane| *lane != Lane::Extract) {
            target.current = Some((lane, now));
            target.entered[slot(lane)] = true;
        }
        target.furthest = target.furthest.max(Some(rank));
    }

    /// MinerU is parsing the target; the first call starts its extraction estimate.
    pub(super) fn parsing(&mut self, id: TargetId, now: Instant) {
        if let Some(target) = self.target_mut(id) {
            target.parsing.get_or_insert(now);
        }
    }

    /// Replaces a target's page estimate with its real count.
    pub(super) fn pages(&mut self, id: TargetId, pages: u32) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| !target.finished) else {
            return;
        };
        let (old, new) = (u64::from(target.pages), u64::from(pages));
        target.pages = pages;
        target.estimated = false;
        let extract = slot(Lane::Extract);
        if target.runs[extract] && target.advanced[extract] == 0 {
            target.queued[extract] = new;
            let lane = &mut self.lanes[extract];
            lane.total = lane.total + new - old.min(lane.total);
        }
    }

    pub(super) fn queued(&mut self, id: TargetId, lane: Lane, units: u64) {
        if let Some(target) = self.target_mut(id) {
            target.queued[slot(lane)] += units;
        }
        self.lanes[slot(lane)].total += units;
    }

    /// The target completed `units` of `lane`'s work. Extraction is complete with its result;
    /// writing once every queued unit is written.
    pub(super) fn advance(&mut self, id: TargetId, lane: Lane, units: u64, now: Instant) {
        self.lanes[slot(lane)].done += units;
        let Some(target) = self.targets.get_mut(&id).filter(|target| !target.finished) else {
            return;
        };
        let at = slot(lane);
        target.advanced[at] += units;
        match lane {
            Lane::Extract if !target.extracted => {
                target.extracted = true;
                if let Some(since) = target.parsing {
                    target.spent[at] = now.saturating_duration_since(since);
                    record(&mut self.measured, target, lane);
                }
            }
            Lane::Write if target.advanced[at] >= target.queued[at] => {
                close(target, now);
                record(&mut self.measured, target, lane);
            }
            _ => {}
        }
    }

    /// The target is done: its pages count in full and its unfinished lane work leaves the totals.
    pub(super) fn finished(&mut self, id: TargetId, now: Instant) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| !target.finished) else {
            return;
        };
        close(target, now);
        target.finished = true;
        for (lane, (queued, advanced)) in self.lanes.iter_mut().zip(target.queued.iter().zip(target.advanced)) {
            lane.total = lane.total.saturating_sub(queued.saturating_sub(advanced));
        }
    }

    /// A stage's measured seconds per page.
    fn rate(&self, lane: Lane) -> Option<f64> {
        let (seconds, pages) = self.measured[slot(lane)];
        (pages > 0).then(|| seconds / pages as f64)
    }

    /// The stage weights, by [`slot`]: each stage's share of the time per page. Stages not
    /// measured yet keep their default share relative to the measured ones; stages no target
    /// goes through weigh nothing.
    pub(super) fn weights(&self) -> [f64; 4] {
        let defaults = |runs: [bool; 4]| {
            let mut weights = [0.0; 4];
            for ((weight, default), run) in weights.iter_mut().zip(DEFAULT_WEIGHTS).zip(runs) {
                if run {
                    *weight = default;
                }
            }
            weights
        };
        let (mut measured, mut default) = (0.0, 0.0);
        for lane in Lane::ALL {
            if let (true, Some(rate)) = (self.runs[slot(lane)], self.rate(lane)) {
                measured += rate;
                default += DEFAULT_WEIGHTS[slot(lane)];
            }
        }
        let scale = if default > 0.0 {
            measured / default
        } else {
            1.0
        };
        let mut rates = defaults(self.runs);
        for lane in Lane::ALL {
            let rate = &mut rates[slot(lane)];
            if *rate > 0.0 {
                *rate = self.rate(lane).unwrap_or(*rate * scale);
            }
        }
        if rates.iter().sum::<f64>() <= 0.0 {
            rates = defaults(self.runs);
        }
        normalise(rates)
    }

    /// The fraction of the target's extraction done, and whether it is a time-based estimate.
    fn extraction(&self, target: &Target, now: Instant) -> (f64, bool) {
        if !target.runs[slot(Lane::Extract)] || target.extracted || target.furthest.is_some_and(|rank| rank > 0) {
            return (1.0, false);
        }
        let Some(since) = target.parsing else {
            return (0.0, false);
        };
        let seconds_per_page = self.rate(Lane::Extract).filter(|rate| *rate > 0.0).unwrap_or(DEFAULT_SECONDS_PER_PAGE);
        let expected = f64::from(target.pages.max(1)) * seconds_per_page;
        ((now.saturating_duration_since(since).as_secs_f64() / expected).min(EXTRACTION_CAP), true)
    }

    /// The target's extracted pages, and whether they are estimated.
    pub(super) fn extracted_pages(&self, target: &Target, now: Instant) -> (u64, bool) {
        let (fraction, estimated) = self.extraction(target, now);
        ((f64::from(target.pages) * fraction) as u64, estimated)
    }

    /// The fraction of `lane`'s stage the target has done; a stage it skips is complete.
    fn fraction(&self, target: &Target, lane: Lane, now: Instant) -> f64 {
        let at = slot(lane);
        if !target.runs[at] {
            return 1.0;
        }
        if lane == Lane::Extract {
            return self.extraction(target, now).0;
        }
        match target.queued[at] {
            0 if target.furthest.is_some_and(|rank| rank > lane_rank(lane)) => 1.0,
            0 => 0.0,
            queued => (target.advanced[at] as f64 / queued as f64).min(1.0),
        }
    }

    /// Weighted pages done, and the part of them credited for skipped stages.
    fn weighted(&self, now: Instant) -> (f64, f64) {
        let weights = self.weights();
        let (mut done, mut credited) = (0.0, 0.0);
        for target in self.targets.values() {
            let pages = f64::from(target.pages);
            let skipped: f64 =
                Lane::ALL.iter().filter(|lane| !target.runs[slot(**lane)]).map(|lane| weights[slot(*lane)]).sum();
            credited += pages * skipped;
            done += if target.finished {
                pages
            } else {
                pages
                    * Lane::ALL.iter().map(|lane| weights[slot(*lane)] * self.fraction(target, *lane, now)).sum::<f64>()
            };
        }
        (done, credited)
    }

    /// The bars at `now`. The overall and extraction counts never decrease.
    pub(super) fn view(&mut self, now: Instant) -> View {
        let total = self.targets.values().map(|target| u64::from(target.pages)).sum::<u64>();
        let (done, credited) = self.weighted(now);
        self.shown_overall = self.shown_overall.max(done).min(total as f64);
        let extract = slot(Lane::Extract);
        let estimating: f64 = self
            .targets()
            .filter(|target| target.runs[extract] && !target.extracted)
            .map(|target| f64::from(target.pages) * self.extraction(target, now).0)
            .sum();
        let lane = self.lanes[extract];
        self.shown_extract = self.shown_extract.max(lane.done as f64 + estimating).min(lane.total as f64);
        let mut lanes = self.lanes;
        lanes[extract].done = self.shown_extract as u64;
        let elapsed = self.started.map(|started| now.saturating_duration_since(started)).unwrap_or_default();
        // Pages credited for skipped stages took no time, so the rate counts only the work done.
        let worked = (self.shown_overall - credited).max(0.0);
        let to_work = (total as f64 - credited).max(0.0);
        let extraction = (lane.total > 0).then_some((self.shown_extract, lane.total as f64));
        View {
            elapsed,
            overall: LaneCount {
                done: self.shown_overall as u64,
                total,
            },
            lanes,
            left: remaining_time(elapsed, extraction, (worked, to_work)),
        }
    }
}

/// Ends the target's timed stage at `now`.
fn close(target: &mut Target, now: Instant) {
    if let Some((lane, since)) = target.current.take() {
        target.spent[slot(lane)] += now.saturating_duration_since(since);
    }
}

/// Adds the target's time in `lane` not measured yet to the run's measurement, and its pages the
/// first time.
fn record(measured: &mut [(f64, u64); 4], target: &mut Target, lane: Lane) {
    let at = slot(lane);
    let delta = target.spent[at].saturating_sub(target.recorded[at]);
    target.recorded[at] = target.spent[at];
    measured[at].0 += delta.as_secs_f64();
    if !target.measured[at] {
        target.measured[at] = true;
        measured[at].1 += u64::from(target.pages);
    }
}

fn normalise(values: [f64; 4]) -> [f64; 4] {
    let sum: f64 = values.iter().sum();
    if sum <= 0.0 {
        return [0.0; 4];
    }
    values.map(|value| value / sum)
}

/// The time left: the larger of the extraction lane's remaining pages at its page rate and the
/// remaining work at the overall rate, each given as (done, total). `None` until something was
/// measured.
fn remaining_time(elapsed: Duration, extract: Option<(f64, f64)>, overall: (f64, f64)) -> Option<Duration> {
    let at_rate = |(done, total): (f64, f64)| {
        (done > 0.0)
            .then(|| Duration::try_from_secs_f64(elapsed.as_secs_f64() * (total - done).max(0.0) / done).ok())
            .flatten()
    };
    [extract.and_then(at_rate), at_rate(overall)].into_iter().flatten().max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weight(id: TargetId, pages: u32, extract: bool, enrich: bool) -> TargetWeight {
        TargetWeight {
            id,
            pages,
            estimated: false,
            extract,
            enrich,
            embed: true,
            write: true,
        }
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// Runs a target from its extracted result through embedding and writing.
    fn process(meter: &mut Meter, id: TargetId, chunks: u64, start: Instant, embed: Duration, write: Duration) {
        meter.stage(id, Stage::Read, start);
        meter.stage(id, Stage::Embed, start);
        meter.queued(id, Lane::Embed, chunks);
        meter.advance(id, Lane::Embed, chunks, start + embed);
        meter.stage(id, Stage::Write, start + embed);
        meter.advance(id, Lane::Write, 1, start + embed + write);
        meter.finished(id, start + embed + write);
    }

    #[test]
    fn a_long_document_advances_while_mineru_parses_it_and_stays_below_the_cap() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 300, true, false)], t0);
        meter.stage(0, Stage::Extract, t0);
        // Downloading, uploading and waiting in MinerU's queue count nothing.
        let queued = meter.view(t0 + secs(60));
        assert_eq!(queued.overall.done, 0);
        assert_eq!(meter.extracted_pages(&meter.targets[&0], t0 + secs(60)), (0, false));

        meter.parsing(0, t0 + secs(60));
        let early = meter.view(t0 + secs(120));
        let half = meter.view(t0 + secs(210));
        assert!(0 < early.overall.done && early.overall.done < half.overall.done, "{early:?} {half:?}");
        assert!(half.overall.done < 300);
        assert!(half.lanes[slot(Lane::Extract)].done > 0, "the extraction lane counts estimated pages");
        let (pages, estimated) = meter.extracted_pages(&meter.targets[&0], t0 + secs(210));
        assert!(estimated && 0 < pages && pages < 300, "{pages}");

        // Far past the expected time the estimate holds below the cap.
        let late = t0 + secs(100_000);
        let (capped, _) = meter.extracted_pages(&meter.targets[&0], late);
        assert_eq!(capped, (300.0 * EXTRACTION_CAP) as u64);
        assert!(meter.view(late).lanes[slot(Lane::Extract)].done < 300);

        // The result arrives: extraction is complete and no longer estimated.
        meter.pages(0, 300);
        meter.advance(0, Lane::Extract, 300, late);
        assert_eq!(meter.extracted_pages(&meter.targets[&0], late), (300, false));
        assert_eq!(meter.view(late).lanes[slot(Lane::Extract)].done, 300);
    }

    #[test]
    fn a_document_half_embedded_counts_more_than_its_extraction_and_less_than_all() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 100, true, false)], t0);
        meter.stage(0, Stage::Extract, t0);
        meter.parsing(0, t0);
        meter.pages(0, 100);
        meter.advance(0, Lane::Extract, 100, t0 + secs(100));
        meter.stage(0, Stage::Read, t0 + secs(100));
        let extracted = meter.view(t0 + secs(100)).overall.done;
        meter.stage(0, Stage::Embed, t0 + secs(100));
        meter.queued(0, Lane::Embed, 40);
        meter.advance(0, Lane::Embed, 20, t0 + secs(101));
        let half = meter.view(t0 + secs(101)).overall.done;
        assert!(extracted < half && half < 100, "{extracted} < {half} < 100");
        meter.advance(0, Lane::Embed, 20, t0 + secs(102));
        meter.stage(0, Stage::Write, t0 + secs(102));
        assert!(meter.view(t0 + secs(102)).overall.done > half);
        meter.advance(0, Lane::Write, 1, t0 + secs(103));
        meter.finished(0, t0 + secs(103));
        assert_eq!(
            meter.view(t0 + secs(103)).overall,
            LaneCount {
                done: 100,
                total: 100
            }
        );
    }

    #[test]
    fn skipped_stages_count_as_complete_but_not_as_work_done() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        // A cached paper and one MinerU must extract; enrichment is off.
        meter.planned(&[weight(0, 10, false, false), weight(1, 10, true, false)], t0);
        let start = meter.view(t0 + secs(5));
        let cached = meter.weighted(t0 + secs(5)).0;
        assert!(start.overall.done > 0, "the cached paper's extraction is done");
        assert!(start.overall.done < 10, "only its extraction");
        assert_eq!(start.left, None, "skipped stages took no time and give no rate");
        assert!(meter.weights()[slot(Lane::Enrich)].abs() < f64::EPSILON, "enrichment does not run");

        // The other paper's extraction completes: both count the same.
        meter.stage(1, Stage::Extract, t0);
        meter.advance(1, Lane::Extract, 10, t0 + secs(5));
        meter.stage(1, Stage::Read, t0 + secs(5));
        meter.stage(0, Stage::Read, t0 + secs(5));
        assert!((meter.weighted(t0 + secs(5)).0 - 2.0 * cached).abs() < 1e-9);
        assert!(meter.view(t0 + secs(5)).left.is_some(), "the extraction was work done");
    }

    #[test]
    fn weights_follow_the_time_per_page_measured_in_the_run() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 10, true, true), weight(1, 10, true, true)], t0);
        let defaults = meter.weights();
        assert!((defaults.iter().sum::<f64>() - 1.0).abs() < 1e-9);

        // One stage measured keeps the defaults' proportions.
        meter.stage(0, Stage::Extract, t0);
        meter.parsing(0, t0);
        meter.advance(0, Lane::Extract, 10, t0 + secs(100));
        let one = meter.weights();
        assert!(one.iter().zip(defaults).all(|(one, default)| (one - default).abs() < 1e-9), "{one:?}");

        // Enrichment takes as long per page as extraction did: they weigh the same.
        meter.stage(0, Stage::Enrich, t0 + secs(100));
        meter.queued(0, Lane::Enrich, 5);
        meter.advance(0, Lane::Enrich, 5, t0 + secs(200));
        meter.stage(0, Stage::Embed, t0 + secs(200));
        let two = meter.weights();
        assert!((two[slot(Lane::Extract)] - two[slot(Lane::Enrich)]).abs() < 1e-9, "{two:?}");
        assert!(two[slot(Lane::Enrich)] > defaults[slot(Lane::Enrich)]);

        // Extraction measured faster on the next document moves weight away from it.
        meter.stage(1, Stage::Extract, t0);
        meter.parsing(1, t0);
        meter.advance(1, Lane::Extract, 10, t0 + secs(10));
        assert!(meter.weights()[slot(Lane::Extract)] < two[slot(Lane::Extract)]);
    }

    #[test]
    fn the_overall_count_never_decreases_when_weights_change() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 100, false, false), weight(1, 10, true, false)], t0);
        // The cached document waits in embedding: only its extraction is done.
        meter.stage(0, Stage::Read, t0);
        meter.stage(0, Stage::Embed, t0);
        meter.queued(0, Lane::Embed, 100);
        let mut shown = vec![meter.view(t0).overall.done];
        let before = meter.weighted(t0).0;
        // The other document extracts quickly and embeds slowly, which shifts weight from
        // extraction (done for the first) to embedding (not done for it).
        meter.stage(1, Stage::Extract, t0);
        meter.parsing(1, t0);
        meter.advance(1, Lane::Extract, 10, t0 + secs(1));
        shown.push(meter.view(t0 + secs(1)).overall.done);
        process(&mut meter, 1, 10, t0 + secs(1), secs(600), secs(1));
        let after = meter.weighted(t0 + secs(602)).0;
        shown.push(meter.view(t0 + secs(602)).overall.done);
        assert!(after - 10.0 < before, "the first document's weighted pages dropped: {before} -> {after}");
        assert!(shown.windows(2).all(|pair| pair[0] <= pair[1]), "{shown:?}");
    }

    #[test]
    fn a_failed_target_counts_in_full_and_drops_its_unfinished_lane_work() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        let mut thesis = weight(0, 3, true, false);
        thesis.estimated = true;
        meter.planned(&[thesis, weight(1, 10, false, false), weight(2, 10, true, false)], t0);
        let view = meter.view(t0);
        assert_eq!(view.overall.total, 23);
        assert_eq!(
            view.lanes[slot(Lane::Extract)],
            LaneCount {
                done: 0,
                total: 13
            }
        );

        // MinerU reports the thesis's real size.
        meter.pages(0, 300);
        meter.advance(0, Lane::Extract, 300, t0);
        let view = meter.view(t0);
        assert_eq!(view.overall.total, 320);
        assert_eq!(
            view.lanes[slot(Lane::Extract)],
            LaneCount {
                done: 300,
                total: 310
            }
        );

        // The other paper fails in extraction: its lane work is dropped.
        meter.finished(2, t0);
        let view = meter.view(t0);
        assert_eq!(
            view.lanes[slot(Lane::Extract)],
            LaneCount {
                done: 300,
                total: 300
            }
        );
        assert_eq!(
            view.lanes[slot(Lane::Write)],
            LaneCount {
                done: 0,
                total: 2
            }
        );
        assert!(view.overall.done >= 10);
    }

    #[test]
    fn without_stages_targets_count_when_they_finish() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        let query = |id| TargetWeight {
            id,
            pages: 1,
            estimated: false,
            extract: false,
            enrich: false,
            embed: false,
            write: false,
        };
        meter.planned(&[query(0), query(1)], t0);
        assert_eq!(meter.view(t0).overall.done, 0);
        meter.finished(0, t0 + secs(1));
        let view = meter.view(t0 + secs(1));
        assert_eq!(
            view.overall,
            LaneCount {
                done: 1,
                total: 2
            }
        );
        assert_eq!(view.left, Some(secs(1)));
    }

    #[test]
    fn the_estimate_follows_the_slower_of_extraction_and_the_whole_run() {
        let minute = Duration::from_secs(60);
        assert_eq!(remaining_time(minute, None, (0.0, 100.0)), None, "nothing measured yet");
        assert_eq!(remaining_time(minute, None, (25.0, 100.0)), Some(minute * 3));
        // Extraction is the bottleneck: 10 of 100 pages extracted in a minute.
        assert_eq!(remaining_time(minute, Some((10.0, 100.0)), (25.0, 100.0)), Some(minute * 9));
        // Extraction is done; the rest of the run decides.
        assert_eq!(remaining_time(minute, Some((100.0, 100.0)), (50.0, 100.0)), Some(minute));
    }
}
