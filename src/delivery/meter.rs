//! The arithmetic behind the live bars: lane counts, each document's weighted progress through
//! the stages, the stage weights measured in the run and the time left.
//!
//! A document in flight counts its pages times its weighted completion of extraction, enrichment,
//! embedding and writing; a stage it skips (a cached extraction, no enrichment) is complete, and a
//! finished document counts its full pages. A stage's weight is its share of the time per page
//! the run has measured; nothing is assumed before that: a document in flight counts only once
//! every stage it goes through has been measured on some document, and the time left is unknown
//! until some work has completed. MinerU reports no page progress, so a document's extraction
//! counts when its result arrives.
//!
//! Nothing here reads a clock: every event takes the `Instant` it happened at, so tests drive the
//! meter with a simulated one.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::semantic::progress::{Lane, Stage, TargetId, TargetWeight};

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

    /// The target's completed and queued units in `lane`.
    pub(super) fn units(&self, lane: Lane) -> LaneCount {
        LaneCount {
            done: self.advanced[slot(lane)],
            total: self.queued[slot(lane)],
        }
    }

    /// How long MinerU has been parsing the target, while it parses.
    pub(super) fn parsing_for(&self, now: Instant) -> Option<Duration> {
        self.parsing.filter(|_| !self.extracted).map(|since| now.saturating_duration_since(since))
    }
}

/// What the bars show at one moment.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct View {
    pub(super) elapsed: Duration,
    /// Pages done (weighted) and planned.
    pub(super) overall: LaneCount,
    /// Per lane, in [`Lane::ALL`] order.
    pub(super) lanes: [LaneCount; 4],
    /// `None` until some work has completed.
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
}

impl Meter {
    /// The number of planned targets.
    pub(super) fn planned_count(&self) -> usize {
        self.targets.len()
    }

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

    /// MinerU is parsing the target; the first call starts the timing of its extraction.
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

    /// The stage weights, by [`slot`]: each measured stage's share of the measured time per page.
    /// Stages not measured yet weigh nothing.
    pub(super) fn weights(&self) -> [f64; 4] {
        normalise(Lane::ALL.map(|lane| self.rate(lane).filter(|_| self.runs[slot(lane)]).unwrap_or(0.0)))
    }

    /// Every stage the target goes through has been measured, so its progress can be weighed.
    fn weighable(&self, target: &Target) -> bool {
        Lane::ALL.iter().all(|lane| !target.runs[slot(*lane)] || self.rate(*lane).is_some())
    }

    /// The fraction of `lane`'s stage the target has done; a stage it skips is complete.
    fn fraction(&self, target: &Target, lane: Lane) -> f64 {
        let at = slot(lane);
        if !target.runs[at] {
            return 1.0;
        }
        if lane == Lane::Extract {
            return if target.extracted || target.furthest.is_some_and(|rank| rank > 0) {
                1.0
            } else {
                0.0
            };
        }
        match target.queued[at] {
            0 if target.furthest.is_some_and(|rank| rank > lane_rank(lane)) => 1.0,
            0 => 0.0,
            queued => (target.advanced[at] as f64 / queued as f64).min(1.0),
        }
    }

    /// Weighted pages done, and the part of them credited for skipped stages. A target in flight
    /// counts only once every stage it goes through has been measured.
    fn weighted(&self) -> (f64, f64) {
        let weights = self.weights();
        let (mut done, mut credited) = (0.0, 0.0);
        for target in self.targets.values() {
            let pages = f64::from(target.pages);
            if target.finished {
                done += pages;
                continue;
            }
            if !self.weighable(target) {
                continue;
            }
            let skipped: f64 =
                Lane::ALL.iter().filter(|lane| !target.runs[slot(**lane)]).map(|lane| weights[slot(*lane)]).sum();
            credited += pages * skipped;
            done +=
                pages * Lane::ALL.iter().map(|lane| weights[slot(*lane)] * self.fraction(target, *lane)).sum::<f64>();
        }
        (done, credited)
    }

    /// The bars at `now`. The overall count never decreases.
    pub(super) fn view(&mut self, now: Instant) -> View {
        let total = self.targets.values().map(|target| u64::from(target.pages)).sum::<u64>();
        let (done, credited) = self.weighted();
        self.shown_overall = self.shown_overall.max(done).min(total as f64);
        let lane = self.lanes[slot(Lane::Extract)];
        let elapsed = self.started.map(|started| now.saturating_duration_since(started)).unwrap_or_default();
        // Pages credited for skipped stages took no time, so the rate counts only the work done.
        let worked = (self.shown_overall - credited).max(0.0);
        let to_work = (total as f64 - credited).max(0.0);
        let extraction = (lane.total > 0).then_some((lane.done as f64, lane.total as f64));
        View {
            elapsed,
            overall: LaneCount {
                done: self.shown_overall as u64,
                total,
            },
            lanes: self.lanes,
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
/// remaining work at the overall rate, each given as (done, total). `None` until some work has
/// completed.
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

    /// Runs a target needing extraction through MinerU, from `start` for `parse`.
    fn extract(meter: &mut Meter, id: TargetId, pages: u32, start: Instant, parse: Duration) {
        meter.stage(id, Stage::Extract, start);
        meter.parsing(id, start);
        meter.pages(id, pages);
        meter.advance(id, Lane::Extract, u64::from(pages), start + parse);
    }

    #[test]
    fn a_parsing_document_counts_nothing_until_its_result_arrives() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 300, true, false), weight(1, 10, true, false)], t0);
        meter.stage(0, Stage::Extract, t0);
        meter.parsing(0, t0 + secs(60));
        let long = meter.view(t0 + secs(100_000));
        assert_eq!(long.overall.done, 0);
        assert_eq!(long.lanes[slot(Lane::Extract)].done, 0);
        assert_eq!(long.left, None, "nothing has completed");
        assert_eq!(meter.targets[&0].parsing_for(t0 + secs(90)), Some(secs(30)));

        meter.advance(0, Lane::Extract, 300, t0 + secs(400));
        let parsed = meter.view(t0 + secs(400));
        assert_eq!(parsed.lanes[slot(Lane::Extract)].done, 300);
        assert!(parsed.left.is_some(), "a completed extraction gives a rate");
        assert_eq!(meter.targets[&0].parsing_for(t0 + secs(400)), None);
    }

    #[test]
    fn documents_in_flight_count_once_every_stage_they_run_was_measured() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 100, true, false), weight(1, 100, true, false)], t0);
        // The second document is extracted and half embedded before anything finished.
        extract(&mut meter, 1, 100, t0, secs(100));
        meter.stage(1, Stage::Read, t0 + secs(100));
        meter.stage(1, Stage::Embed, t0 + secs(100));
        meter.queued(1, Lane::Embed, 40);
        meter.advance(1, Lane::Embed, 20, t0 + secs(110));
        assert_eq!(meter.view(t0 + secs(110)).overall.done, 0, "embedding and writing are not measured yet");

        // The first document runs through every stage: the second now counts its share.
        extract(&mut meter, 0, 100, t0, secs(100));
        process(&mut meter, 0, 40, t0 + secs(100), secs(20), secs(1));
        let view = meter.view(t0 + secs(121));
        assert!(100 < view.overall.done && view.overall.done < 200, "{view:?}");
    }

    #[test]
    fn skipped_stages_count_as_complete_but_not_as_work_done() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        // A cached paper and one MinerU must extract; enrichment is off.
        meter.planned(&[weight(0, 10, false, false), weight(1, 10, true, false), weight(2, 10, true, false)], t0);
        extract(&mut meter, 1, 10, t0, secs(50));
        process(&mut meter, 1, 10, t0 + secs(50), secs(40), secs(10));
        let (_, credited) = meter.weighted();
        assert!(credited > 0.0, "the cached paper's extraction is credited");
        assert!(meter.weights()[slot(Lane::Enrich)].abs() < f64::EPSILON, "enrichment does not run");
        let view = meter.view(t0 + secs(100));
        assert!(view.overall.done > 10, "the cached paper counts its extraction");
        // The rate counts the work done, not the credit: of 25 pages of work (the cached paper's
        // extraction, half its weight, is credited) 10 took 100 s.
        assert_eq!(view.left, Some(secs(150)));
    }

    #[test]
    fn weights_are_the_time_per_page_measured_in_the_run() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 10, true, true), weight(1, 10, true, true)], t0);
        assert_eq!(meter.weights(), [0.0; 4], "nothing is assumed before a measurement");

        extract(&mut meter, 0, 10, t0, secs(100));
        assert!((meter.weights()[slot(Lane::Extract)] - 1.0).abs() < 1e-9);

        // Enrichment takes as long per page as extraction did: they weigh the same.
        meter.stage(0, Stage::Enrich, t0 + secs(100));
        meter.queued(0, Lane::Enrich, 5);
        meter.advance(0, Lane::Enrich, 5, t0 + secs(200));
        meter.stage(0, Stage::Embed, t0 + secs(200));
        let two = meter.weights();
        assert!((two[slot(Lane::Extract)] - 0.5).abs() < 1e-9, "{two:?}");
        assert!((two[slot(Lane::Enrich)] - 0.5).abs() < 1e-9, "{two:?}");

        // Extraction measured faster on the next document moves weight away from it.
        extract(&mut meter, 1, 10, t0, secs(10));
        assert!(meter.weights()[slot(Lane::Extract)] < two[slot(Lane::Extract)]);
    }

    #[test]
    fn the_overall_count_never_decreases_when_weights_change() {
        let t0 = Instant::now();
        let mut meter = Meter::default();
        meter.planned(&[weight(0, 100, false, false), weight(1, 10, true, false), weight(2, 10, true, false)], t0);
        // One document measures every stage with fast embedding.
        extract(&mut meter, 1, 10, t0, secs(100));
        process(&mut meter, 1, 10, t0 + secs(100), secs(1), secs(1));
        // The cached document waits in embedding: its extraction is done, which weighs a lot.
        meter.stage(0, Stage::Read, t0);
        meter.stage(0, Stage::Embed, t0);
        meter.queued(0, Lane::Embed, 100);
        let mut shown = vec![meter.view(t0 + secs(102)).overall.done];
        let before = meter.weighted().0;
        // The next document extracts quickly and embeds slowly, shifting weight to embedding.
        extract(&mut meter, 2, 10, t0 + secs(102), secs(1));
        process(&mut meter, 2, 10, t0 + secs(103), secs(600), secs(1));
        let after = meter.weighted().0;
        shown.push(meter.view(t0 + secs(704)).overall.done);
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
