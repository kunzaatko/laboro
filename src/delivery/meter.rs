//! The arithmetic behind the live display: what each stage has done, how long its work takes, the
//! time it has left and the run's time left through the pipeline.
//!
//! Every estimate comes from the run; nothing is assumed before it is measured. Extraction is
//! timed per page over the MinerU tasks that finished, from the first status poll that saw the
//! task parsing to its result (MinerU reports no progress within a document). Enrichment and
//! embedding are timed per unit from the moment a request got its slot of the service's limit to
//! its answer, so time spent waiting in a queue is not work; an embedding batch's time is divided
//! over its chunks, and a unit answered from a cache counts as done in no time. A stage's time
//! left is its mean time per unit times the units left, divided by the units the service works on
//! at once ([`Concurrency`]). Until a unit of a stage has been worked, its time left is unknown.
//! Embedding is measured per endpoint (`[embeddings.NAME]`), each with its own mean and limit, and
//! the embedding stage's time is the sum over its endpoints.
//!
//! The stages form a pipeline, so the run's time left is composed from the end of the stage
//! before: each stage ends at the later of the previous stage's end plus its own work on the last
//! document to reach it, and all its work still to come at its measured rate. Work still to come
//! is what is queued plus, for the documents that have not been chunked yet, their pages times
//! the units per page measured on the documents that went through the stage. Targets without
//! stages (`eval` queries, identifiers to look up) are timed from their start to their end.
//!
//! Nothing here reads a clock: every event takes the `Instant` it happened at, so tests drive the
//! meter with a simulated one.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use crate::semantic::progress::{Lane, Stage, TargetId, TargetWeight};

/// How many units each service works on at once: the divisor of its time left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Concurrency {
    /// `[mineru].concurrency`.
    pub(crate) extract: usize,
    /// `[enrichment].concurrency`.
    pub(crate) enrich: usize,
    /// `[embeddings.NAME].concurrency` by endpoint name.
    pub(crate) embed: BTreeMap<String, usize>,
    /// Targets without stages at once: 1 for `eval`, `[translator].concurrency` for lookups.
    pub(crate) targets: usize,
}

impl Default for Concurrency {
    fn default() -> Self {
        Self {
            extract: 1,
            enrich: 1,
            embed: BTreeMap::new(),
            targets: 1,
        }
    }
}

impl Concurrency {
    /// The limit of a track without endpoints (extraction, enrichment, targets).
    fn of(&self, track: Track) -> usize {
        let count = match track {
            Track::Lane(Lane::Extract) => self.extract,
            Track::Lane(Lane::Enrich) => self.enrich,
            Track::Lane(Lane::Embed) => 1,
            Track::Targets => self.targets,
        };
        count.max(1)
    }

    /// The limit of an embedding endpoint (1 when it is not configured).
    fn endpoint(&self, name: &str) -> usize {
        self.embed.get(name).copied().unwrap_or(1).max(1)
    }
}

/// A service's remaining work in seconds: all of it, and its part of the last document.
#[derive(Debug, Clone, Copy, Default)]
struct Work {
    all: f64,
    last: f64,
}

/// What a stage bar counts: a pipeline lane, or the targets themselves when they have no stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Track {
    Lane(Lane),
    Targets,
}

/// The position of a lane's entry in the per-lane arrays.
const fn slot(lane: Lane) -> usize {
    match lane {
        Lane::Extract => 0,
        Lane::Enrich => 1,
        Lane::Embed => 2,
    }
}

/// The work of one stage over the whole run.
#[derive(Debug, Clone, Copy, Default)]
struct Queue {
    queued: u64,
    done: u64,
    /// The working time of the units done by work, and how many units that was.
    worked: Duration,
    worked_units: u64,
    /// Units answered from a cache, in no time.
    reused: u64,
}

impl Queue {
    /// Mean seconds per unit, once some unit has been worked on.
    fn mean(&self) -> Option<f64> {
        (self.worked_units > 0).then(|| self.worked.as_secs_f64() / (self.worked_units + self.reused) as f64)
    }

    const fn left(&self) -> u64 {
        self.queued.saturating_sub(self.done)
    }
}

/// The state of one of a target's stages, for its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StageState {
    /// Waiting for MinerU to start parsing.
    Queued,
    Working {
        done: u64,
        total: u64,
    },
    Done,
}

/// A planned target as the meter tracks it.
#[derive(Debug, Default)]
pub(super) struct Target {
    pub(super) label: String,
    pub(super) pages: u32,
    /// The page count is a size-based estimate.
    pub(super) estimated: bool,
    /// The lanes the target goes through, by [`slot`].
    runs: [bool; 3],
    pub(super) started: Option<Instant>,
    /// When it finished, and whether it succeeded.
    pub(super) finished: Option<(Instant, bool)>,
    stage: Option<Stage>,
    /// When MinerU was first seen parsing it.
    parsing: Option<Instant>,
    extracted: bool,
    queued: [u64; 3],
    done: [u64; 3],
    entered: [bool; 3],
    /// Requests sent and not answered yet: when, and for how many units.
    working: [VecDeque<(Instant, u64)>; 3],
    /// The embedding endpoint its current vector is embedded with.
    endpoint: Option<String>,
    /// Its embedding units queued and done, by endpoint.
    embedded: BTreeMap<String, (u64, u64)>,
    /// It reached writing: its units per stage are final.
    wrote: bool,
}

impl Target {
    /// The target is a document: it goes through some stage.
    pub(super) fn is_document(&self) -> bool {
        self.runs.contains(&true)
    }

    /// The states of the stages it goes through and has reached, in pipeline order.
    pub(super) fn stages(&self) -> Vec<(Lane, StageState)> {
        Lane::ALL
            .into_iter()
            .filter(|lane| self.runs[slot(*lane)])
            .filter_map(|lane| {
                let at = slot(lane);
                let state = if lane == Lane::Extract {
                    if self.extracted {
                        StageState::Done
                    } else if self.parsing.is_some() {
                        StageState::Working {
                            done: 0,
                            total: self.queued[at],
                        }
                    } else {
                        StageState::Queued
                    }
                } else if !self.entered[at] {
                    return None;
                } else if self.stage.and_then(Stage::lane) != Some(lane) && self.done[at] >= self.queued[at] {
                    StageState::Done
                } else {
                    StageState::Working {
                        done: self.done[at],
                        total: self.queued[at],
                    }
                };
                Some((lane, state))
            })
            .collect()
    }

    /// The step between the stages it is on (reading, chunking, writing), if any.
    pub(super) fn step(&self) -> Option<Stage> {
        self.stage.filter(|stage| stage.lane().is_none())
    }
}

/// One stage bar at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StageView {
    pub(super) track: Track,
    pub(super) done: u64,
    pub(super) total: u64,
    /// Units the stage has completed: until one has, nothing is measured.
    pub(super) measured: bool,
    /// `None` until a unit has been worked.
    pub(super) left: Option<Duration>,
}

/// What the display shows at one moment.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct View {
    pub(super) elapsed: Duration,
    pub(super) stages: Vec<StageView>,
    /// The run's time left; `None` while some running stage is not measured.
    pub(super) left: Option<Duration>,
    /// Elapsed over the estimated total time, never decreasing; `None` while `left` is.
    pub(super) share: Option<f64>,
}

/// The live display's counts and estimates.
#[derive(Debug, Default)]
pub(super) struct Meter {
    targets: BTreeMap<TargetId, Target>,
    /// Started targets, in the order they started.
    order: Vec<TargetId>,
    queues: [Queue; 3],
    /// Embedding work by endpoint: the source of the embedding estimates.
    endpoints: BTreeMap<String, Queue>,
    /// The targets themselves, when none has stages.
    whole: Queue,
    /// Some target goes through the lane, by [`slot`].
    runs: [bool; 3],
    concurrency: Concurrency,
    started: Option<Instant>,
    /// The largest share shown so far.
    shown: f64,
}

impl Meter {
    pub(super) fn new(concurrency: Concurrency) -> Self {
        Self {
            concurrency,
            ..Self::default()
        }
    }

    pub(super) fn planned_count(&self) -> usize {
        self.targets.len()
    }

    /// Every planned target has finished.
    pub(super) fn all_finished(&self) -> bool {
        self.targets.values().all(|target| target.finished.is_some())
    }

    /// The started targets, in the order they started.
    pub(super) fn started_targets(&self) -> impl Iterator<Item = &Target> {
        self.order.iter().filter_map(|id| self.targets.get(id))
    }

    fn live(&mut self, id: TargetId) -> Option<&mut Target> {
        self.targets.get_mut(&id).filter(|target| target.finished.is_none())
    }

    pub(super) fn planned(&mut self, targets: &[TargetWeight], now: Instant) {
        self.started.get_or_insert(now);
        for weight in targets {
            let runs = [weight.extract, weight.enrich, weight.embed];
            let mut target = Target {
                pages: weight.pages,
                estimated: weight.estimated,
                runs,
                ..Target::default()
            };
            if weight.extract {
                target.queued[slot(Lane::Extract)] = u64::from(weight.pages);
                self.queues[slot(Lane::Extract)].queued += u64::from(weight.pages);
            }
            for (run, lane) in self.runs.iter_mut().zip(runs) {
                *run |= lane;
            }
            if !runs.contains(&true) {
                self.whole.queued += 1;
            }
            self.targets.insert(weight.id, target);
        }
    }

    pub(super) fn started(&mut self, id: TargetId, label: String, now: Instant) {
        let Some(target) = self.live(id) else {
            return;
        };
        target.label = label;
        if target.started.is_none() {
            target.started = Some(now);
            self.order.push(id);
        }
    }

    /// The target entered `stage`; a stage past extraction completes it.
    pub(super) fn stage(&mut self, id: TargetId, stage: Stage, now: Instant) {
        let Some(target) = self.live(id) else {
            return;
        };
        target.stage = Some(stage);
        if let Some(lane) = stage.lane() {
            target.entered[slot(lane)] = true;
        }
        if stage == Stage::Write {
            target.wrote = true;
        }
        if stage != Stage::Extract {
            let pages = target.queued[slot(Lane::Extract)];
            self.extracted(id, pages, now);
        }
    }

    /// MinerU is parsing the target; the first call starts the timing of its extraction.
    pub(super) fn parsing(&mut self, id: TargetId, now: Instant) {
        if let Some(target) = self.live(id) {
            target.parsing.get_or_insert(now);
        }
    }

    /// Replaces a target's page estimate with its real count.
    pub(super) fn pages(&mut self, id: TargetId, pages: u32) {
        let Some(target) = self.live(id) else {
            return;
        };
        target.pages = pages;
        target.estimated = false;
        let at = slot(Lane::Extract);
        if target.runs[at] && !target.extracted {
            let old = std::mem::replace(&mut target.queued[at], u64::from(pages));
            let queue = &mut self.queues[at];
            queue.queued = queue.queued.saturating_sub(old) + u64::from(pages);
        }
    }

    /// The target's next embedding units go to the endpoint `name`.
    pub(super) fn embedding(&mut self, id: TargetId, name: &str) {
        if let Some(target) = self.live(id) {
            target.endpoint = Some(name.to_owned());
        }
    }

    pub(super) fn queued(&mut self, id: TargetId, lane: Lane, units: u64) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        target.queued[slot(lane)] += units;
        self.queues[slot(lane)].queued += units;
        if let (Lane::Embed, Some(name)) = (lane, &target.endpoint) {
            target.embedded.entry(name.clone()).or_default().0 += units;
            self.endpoints.entry(name.clone()).or_default().queued += units;
        }
    }

    /// A request for `units` of the target's work in `lane` was sent.
    pub(super) fn working(&mut self, id: TargetId, lane: Lane, units: u64, now: Instant) {
        if let Some(target) = self.live(id) {
            target.working[slot(lane)].push_back((now, units));
        }
    }

    /// The target completed `units` of `lane`'s work. Extraction completes with its result; a
    /// request's working time is measured from its oldest unanswered start: requests of a target
    /// overlap, but the sum of their times is the same in any pairing.
    pub(super) fn advance(&mut self, id: TargetId, lane: Lane, units: u64, now: Instant) {
        if lane == Lane::Extract {
            self.extracted(id, units, now);
            return;
        }
        let at = slot(lane);
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        target.done[at] += units;
        let worked = target.working[at].pop_front().map(|(since, _)| now.saturating_duration_since(since));
        let endpoint = (lane == Lane::Embed).then(|| target.endpoint.clone()).flatten();
        if let Some(name) = &endpoint {
            target.embedded.entry(name.clone()).or_default().1 += units;
        }
        let queues = [Some(&mut self.queues[at]), endpoint.and_then(|name| self.endpoints.get_mut(&name))];
        for queue in queues.into_iter().flatten() {
            queue.done += units;
            if let Some(worked) = worked {
                queue.worked += worked;
                queue.worked_units += units;
            }
        }
    }

    /// `units` of the target's work in `lane` came from a cache.
    pub(super) fn reused(&mut self, id: TargetId, lane: Lane, units: u64) {
        let at = slot(lane);
        let Some(target) = self.live(id) else {
            return;
        };
        target.done[at] += units;
        let endpoint = (lane == Lane::Embed).then(|| target.endpoint.clone()).flatten();
        if let Some(name) = &endpoint {
            target.embedded.entry(name.clone()).or_default().1 += units;
        }
        let queues = [Some(&mut self.queues[at]), endpoint.and_then(|name| self.endpoints.get_mut(&name))];
        for queue in queues.into_iter().flatten() {
            queue.done += units;
            queue.reused += units;
        }
    }

    /// The target's extraction completed with `pages`; measured when its parsing was seen.
    fn extracted(&mut self, id: TargetId, pages: u64, now: Instant) {
        let at = slot(Lane::Extract);
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        if !target.runs[at] || target.extracted {
            return;
        }
        target.extracted = true;
        let queue = &mut self.queues[at];
        queue.queued = queue.queued.saturating_sub(target.queued[at]) + pages;
        target.queued[at] = pages;
        target.done[at] = pages;
        queue.done += pages;
        if let Some(since) = target.parsing {
            queue.worked += now.saturating_duration_since(since);
            queue.worked_units += pages;
        }
    }

    /// The target is done: its unfinished work leaves the queues, and a target without stages
    /// counts as one unit of work from its start.
    pub(super) fn finished(&mut self, id: TargetId, ok: bool, now: Instant) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        target.finished = Some((now, ok));
        for (queue, (queued, done)) in self.queues.iter_mut().zip(target.queued.iter().zip(target.done)) {
            queue.queued = queue.queued.saturating_sub(queued.saturating_sub(done));
        }
        for (name, (queued, done)) in &target.embedded {
            if let Some(queue) = self.endpoints.get_mut(name) {
                queue.queued = queue.queued.saturating_sub(queued.saturating_sub(*done));
            }
        }
        if !target.is_document() {
            self.whole.done += 1;
            if let Some(started) = target.started {
                self.whole.worked += now.saturating_duration_since(started);
                self.whole.worked_units += 1;
            }
        }
    }

    /// The tracks the run shows bars for.
    fn tracks(&self) -> Vec<Track> {
        let lanes: Vec<Track> = Lane::ALL.into_iter().filter(|lane| self.runs[slot(*lane)]).map(Track::Lane).collect();
        if lanes.is_empty() && !self.targets.is_empty() {
            vec![Track::Targets]
        } else {
            lanes
        }
    }

    fn queue(&self, track: Track) -> &Queue {
        match track {
            Track::Lane(lane) => &self.queues[slot(lane)],
            Track::Targets => &self.whole,
        }
    }

    /// The seconds `track` needs for the units it has queued; `None` until one was worked.
    fn stage_left(&self, track: Track) -> Option<f64> {
        if track == Track::Lane(Lane::Embed) {
            // Each endpoint at its own rate and limit, summed.
            return self.endpoints.iter().try_fold(0.0, |sum, (name, queue)| match queue.left() {
                0 => Some(sum),
                left => Some(sum + left as f64 * queue.mean()? / self.concurrency.endpoint(name) as f64),
            });
        }
        let queue = self.queue(track);
        let concurrency = self.concurrency.of(track) as u64;
        let (left, at_once) = match track {
            // MinerU runs as many tasks at once as it has, at most the documents left.
            Track::Lane(Lane::Extract) => {
                let waiting = self.unfinished().filter(|target| target.runs[0] && !target.extracted);
                let (documents, pages) =
                    waiting.fold((0, 0), |(documents, pages), target| (documents + 1, pages + target.queued[0]));
                (pages, concurrency.min(documents))
            }
            Track::Targets => (queue.left(), concurrency.min(queue.left())),
            Track::Lane(_) => (queue.left(), concurrency),
        };
        if left == 0 {
            return Some(0.0);
        }
        Some(left as f64 * queue.mean()? / at_once.max(1) as f64)
    }

    fn unfinished(&self) -> impl Iterator<Item = &Target> {
        self.targets.values().filter(|target| target.finished.is_none())
    }

    /// When `lane` ends, in seconds from now, given that the stage before it ends at `previous`:
    /// the later of `previous` plus the stage's work on the last document to reach it, and all its
    /// work still to come. Embedding sums both over its endpoints.
    fn pipeline_end(&self, lane: Lane, previous: f64) -> Option<f64> {
        let at = slot(lane);
        let mut works: Vec<Work> = Vec::new();
        // Until an endpoint has been seen, embedding is judged by its documents alone: none to
        // come once the written documents needed none, unknown before any was written.
        if lane == Lane::Embed && !self.endpoints.is_empty() {
            for (name, queue) in &self.endpoints {
                let units = |target: &Target| target.embedded.get(name).copied().unwrap_or_default();
                works.push(self.work(at, units, queue.mean(), self.concurrency.endpoint(name) as f64)?);
            }
        } else {
            let units = |target: &Target| (target.queued[at], target.done[at]);
            let concurrency = self.concurrency.of(Track::Lane(lane)) as f64;
            works.push(self.work(at, units, self.queues[at].mean(), concurrency)?);
        }
        let all: f64 = works.iter().map(|work| work.all).sum();
        let last: f64 = works.iter().map(|work| work.last).sum();
        if all <= 0.0 {
            return Some(previous);
        }
        Some((previous + last).max(all))
    }

    /// One service's remaining work in stage `at`, where `units` gives a target's queued and done
    /// units with that service.
    fn work(
        &self,
        at: usize,
        units: impl Fn(&Target) -> (u64, u64),
        mean: Option<f64>,
        concurrency: f64,
    ) -> Option<Work> {
        // Units per page of the documents whose units in the stage are final.
        let (written, pages) = self
            .targets
            .values()
            .filter(|target| target.runs[at] && target.wrote)
            .fold((0, 0), |(sum, pages), target| (sum + units(target).0, pages + u64::from(target.pages)));
        let ratio = (pages > 0).then(|| written as f64 / pages as f64);
        let (mut to_come, mut waiting, mut waiting_pages) = (0.0, 0u64, 0u64);
        for target in self.unfinished().filter(|target| target.runs[at]) {
            let (queued, done) = units(target);
            let expected = if target.wrote {
                queued as f64
            } else {
                (queued as f64).max(f64::from(target.pages) * ratio?)
            };
            to_come += (expected - done as f64).max(0.0);
            if !target.entered[at] {
                waiting += 1;
                waiting_pages += u64::from(target.pages);
            }
        }
        if to_come <= 0.0 {
            return Some(Work::default());
        }
        let mean = mean?;
        let last = if waiting > 0 {
            let units = waiting_pages as f64 / waiting as f64 * ratio.unwrap_or(0.0);
            units * mean / concurrency.min(units.ceil()).max(1.0)
        } else {
            0.0
        };
        Some(Work {
            all: to_come * mean / concurrency,
            last,
        })
    }

    /// The run's time left in seconds, stage after stage.
    fn time_left(&self) -> Option<f64> {
        if self.targets.is_empty() || self.all_finished() {
            return Some(0.0);
        }
        if !self.runs.contains(&true) {
            return self.stage_left(Track::Targets);
        }
        let mut end = if self.runs[slot(Lane::Extract)] {
            self.stage_left(Track::Lane(Lane::Extract))?
        } else {
            0.0
        };
        for lane in [Lane::Enrich, Lane::Embed] {
            if self.runs[slot(lane)] {
                end = self.pipeline_end(lane, end)?;
            }
        }
        Some(end)
    }

    /// The display at `now`. The share never decreases.
    pub(super) fn view(&mut self, now: Instant) -> View {
        let elapsed = self.started.map(|started| now.saturating_duration_since(started)).unwrap_or_default();
        let seconds = |left: f64| Duration::try_from_secs_f64(left).ok();
        let stages = self
            .tracks()
            .into_iter()
            .map(|track| {
                let queue = self.queue(track);
                StageView {
                    track,
                    done: queue.done,
                    total: queue.queued.max(queue.done),
                    measured: queue.done > 0,
                    left: self.stage_left(track).and_then(seconds),
                }
            })
            .collect();
        let left = self.time_left().and_then(seconds);
        let share = left.map(|left| {
            let total = (elapsed + left).as_secs_f64();
            let share = if total > 0.0 {
                elapsed.as_secs_f64() / total
            } else {
                1.0
            };
            self.shown = self.shown.max(share);
            self.shown
        });
        View {
            elapsed,
            stages,
            left,
            share,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(id: TargetId, pages: u32, extract: bool, enrich: bool) -> TargetWeight {
        TargetWeight {
            id,
            pages,
            estimated: false,
            bytes: None,
            extract,
            enrich,
            embed: true,
        }
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn concurrency(extract: usize, enrich: usize, embed: usize) -> Concurrency {
        Concurrency {
            extract,
            enrich,
            embed: BTreeMap::from([("e".to_owned(), embed)]),
            targets: 1,
        }
    }

    fn stage(view: &View, track: Track) -> StageView {
        view.stages.iter().copied().find(|stage| stage.track == track).expect("the stage has a bar")
    }

    #[test]
    fn embedding_time_left_sums_its_endpoints_each_at_its_own_rate() {
        let t0 = Instant::now();
        let mut limits = concurrency(1, 1, 1);
        limits.embed = BTreeMap::from([("a".to_owned(), 1), ("b".to_owned(), 2)]);
        let mut meter = Meter::new(limits);
        meter.planned(&[document(0, 10, false, false)], t0);
        meter.started(0, "Paper".into(), t0);
        meter.stage(0, Stage::Embed, t0);
        // Endpoint a: 2 chunks in 2 s, 8 left at one request at a time.
        meter.embedding(0, "a");
        meter.queued(0, Lane::Embed, 10);
        meter.working(0, Lane::Embed, 2, t0);
        meter.advance(0, Lane::Embed, 2, t0 + secs(2));
        // Endpoint b: 4 chunks in 2 s, 16 left at two requests at a time.
        meter.embedding(0, "b");
        meter.queued(0, Lane::Embed, 20);
        meter.working(0, Lane::Embed, 4, t0 + secs(2));
        meter.advance(0, Lane::Embed, 4, t0 + secs(4));
        let view = meter.view(t0 + secs(4));
        let embed = stage(&view, Track::Lane(Lane::Embed));
        assert_eq!((embed.done, embed.total), (6, 30));
        assert_eq!(embed.left, Some(secs(8 + 4)));
    }

    /// Extracts a target through MinerU: parsing from `start`, its result `parse` later.
    fn extract(meter: &mut Meter, id: TargetId, pages: u32, start: Instant, parse: Duration) {
        meter.started(id, format!("doc {id}"), start);
        meter.stage(id, Stage::Extract, start);
        meter.parsing(id, start);
        meter.pages(id, pages);
        meter.advance(id, Lane::Extract, u64::from(pages), start + parse);
    }

    /// Embeds `chunks` in one request taking `work`, sent at `start`, then writes the target.
    fn embed(meter: &mut Meter, id: TargetId, chunks: u64, start: Instant, work: Duration) {
        meter.stage(id, Stage::Embed, start);
        meter.embedding(id, "e");
        meter.queued(id, Lane::Embed, chunks);
        meter.working(id, Lane::Embed, chunks, start);
        meter.advance(id, Lane::Embed, chunks, start + work);
        meter.stage(id, Stage::Write, start + work);
        meter.finished(id, true, start + work);
    }

    #[test]
    fn extraction_time_left_is_unknown_until_a_document_is_extracted() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(2, 1, 1));
        meter.planned(&[document(0, 300, true, false), document(1, 10, true, false), document(2, 90, true, false)], t0);
        meter.started(0, "thesis".into(), t0);
        meter.stage(0, Stage::Extract, t0);
        meter.parsing(0, t0 + secs(5));
        let view = meter.view(t0 + secs(1000));
        let extraction = stage(&view, Track::Lane(Lane::Extract));
        assert_eq!((extraction.done, extraction.total, extraction.left), (0, 400, None));
        assert_eq!((view.left, view.share), (None, None), "nothing measured yet");

        // The paper parsed 10 pages in 20 s: 2 s a page, 390 pages left, two tasks at once.
        extract(&mut meter, 1, 10, t0, secs(20));
        let view = meter.view(t0 + secs(20));
        let extraction = stage(&view, Track::Lane(Lane::Extract));
        assert_eq!((extraction.done, extraction.total), (10, 400));
        assert_eq!(extraction.left, Some(secs(390)));
    }

    #[test]
    fn queue_waits_are_not_working_time_and_concurrency_divides_the_time_left() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 4, 1));
        meter.planned(&[document(0, 10, false, true)], t0);
        meter.started(0, "paper".into(), t0);
        meter.stage(0, Stage::Enrich, t0);
        meter.queued(0, Lane::Enrich, 42);
        // Every request waits a minute for its slot, then takes two seconds.
        for request in 0..2 {
            let sent = t0 + secs(60 * (request + 1));
            meter.working(0, Lane::Enrich, 1, sent);
            meter.advance(0, Lane::Enrich, 1, sent + secs(2));
        }
        let view = meter.view(t0 + secs(122));
        // 40 requests left at 2 s each, four at a time.
        assert_eq!(stage(&view, Track::Lane(Lane::Enrich)).left, Some(secs(20)));
    }

    #[test]
    fn a_batch_divides_its_time_over_its_chunks_and_cache_hits_take_none() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1, 2));
        meter.planned(&[document(0, 10, false, false)], t0);
        meter.started(0, "paper".into(), t0);
        meter.stage(0, Stage::Embed, t0);
        meter.embedding(0, "e");
        meter.queued(0, Lane::Embed, 100);
        meter.working(0, Lane::Embed, 32, t0);
        meter.reused(0, Lane::Embed, 32);
        assert_eq!(stage(&meter.view(t0), Track::Lane(Lane::Embed)).left, None, "a cache hit measures nothing");
        meter.advance(0, Lane::Embed, 32, t0 + secs(16));
        // 16 s over 64 chunks done is 0.25 s a chunk; 36 left, two batches at once.
        let left = stage(&meter.view(t0 + secs(16)), Track::Lane(Lane::Embed)).left;
        assert_eq!(left, Some(Duration::from_millis(4500)));
    }

    #[test]
    fn the_time_left_follows_the_pipeline() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1, 1));
        let planned: Vec<TargetWeight> = (0..4).map(|id| document(id, 10, true, false)).collect();
        meter.planned(&planned, t0);
        // The first document: 10 pages extracted in 100 s, 20 chunks embedded in 10 s.
        extract(&mut meter, 0, 10, t0, secs(100));
        let view = meter.view(t0 + secs(100));
        assert_eq!(view.left, None, "embedding is not measured yet");
        embed(&mut meter, 0, 20, t0 + secs(100), secs(10));
        // Extraction is the bottleneck: 30 pages at 10 s, then the last document's 20 chunks at
        // 0.5 s each; embedding everything at its rate would take only 30 s.
        let view = meter.view(t0 + secs(110));
        assert_eq!(stage(&view, Track::Lane(Lane::Extract)).left, Some(secs(300)));
        assert_eq!(view.left, Some(secs(310)));

        // Embedding becomes the bottleneck: a document waits with many queued chunks.
        extract(&mut meter, 1, 10, t0 + secs(110), secs(100));
        meter.stage(1, Stage::Embed, t0 + secs(210));
        meter.embedding(1, "e");
        meter.queued(1, Lane::Embed, 2000);
        let view = meter.view(t0 + secs(210));
        // 2000 chunks plus two documents of 20 at 0.5 s.
        assert_eq!(view.left, Some(secs(1020)));
    }

    #[test]
    fn enrichment_feeds_embedding_and_skipped_stages_add_nothing() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 2, 1));
        // Cached extractions: the run has no extraction stage.
        meter.planned(&[document(0, 10, false, true), document(1, 10, false, true)], t0);
        assert!(!meter.view(t0).stages.iter().any(|stage| stage.track == Track::Lane(Lane::Extract)));
        meter.started(0, "first".into(), t0);
        meter.stage(0, Stage::Enrich, t0);
        meter.queued(0, Lane::Enrich, 4);
        for request in 0..4 {
            meter.working(0, Lane::Enrich, 1, t0 + secs(request * 10));
            meter.advance(0, Lane::Enrich, 1, t0 + secs(request * 10 + 10));
        }
        embed(&mut meter, 0, 8, t0 + secs(40), secs(8));
        // The second document: 4 requests at 10 s, two at once, then 8 chunks at 1 s.
        let view = meter.view(t0 + secs(48));
        assert_eq!(view.left, Some(secs(28)));
        assert_eq!(view.share.map(|share| (share * 100.0).round()), Some(63.0));
    }

    #[test]
    fn the_share_never_decreases() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1, 1));
        let mut planned: Vec<TargetWeight> = (0..3).map(|id| document(id, 10, true, false)).collect();
        planned[2].estimated = true;
        meter.planned(&planned, t0);
        extract(&mut meter, 0, 10, t0, secs(10));
        meter.stage(0, Stage::Write, t0 + secs(10));
        meter.finished(0, true, t0 + secs(10));
        let before = meter.view(t0 + secs(10));
        assert_eq!(before.left, Some(secs(20)));
        // The estimated paper turns out to be a 1000-page thesis: the time left jumps, the share
        // holds.
        meter.pages(2, 1000);
        let after = meter.view(t0 + secs(11));
        assert_eq!(after.left, Some(secs(1010)));
        assert_eq!(after.share, before.share);
        extract(&mut meter, 1, 10, t0 + secs(11), secs(10));
        extract(&mut meter, 2, 1000, t0 + secs(21), secs(1000));
        for id in [1, 2] {
            meter.stage(id, Stage::Write, t0 + secs(1021));
            meter.finished(id, id == 1, t0 + secs(1021));
        }
        let view = meter.view(t0 + secs(1021));
        assert_eq!((view.left, view.share), (Some(Duration::ZERO), Some(1.0)));
    }

    #[test]
    fn targets_without_stages_are_timed_from_start_to_end() {
        let t0 = Instant::now();
        let mut meter = Meter::new(Concurrency {
            targets: 2,
            ..Concurrency::default()
        });
        meter.planned(&(0..5).map(TargetWeight::plain).collect::<Vec<_>>(), t0);
        assert_eq!(meter.view(t0).stages[0].track, Track::Targets);
        meter.started(0, "query".into(), t0 + secs(10));
        meter.finished(0, true, t0 + secs(14));
        let view = meter.view(t0 + secs(14));
        // Four left at 4 s each, two at once.
        assert_eq!((view.stages[0].done, view.stages[0].total, view.left), (1, 5, Some(secs(8))));
    }

    #[test]
    fn a_failed_target_leaves_the_queues_and_its_line_keeps_its_stages() {
        let t0 = Instant::now();
        let mut meter = Meter::new(Concurrency::default());
        let mut thesis = document(0, 3, true, true);
        thesis.estimated = true;
        meter.planned(&[thesis, document(1, 10, true, true)], t0);
        meter.started(0, "thesis".into(), t0);
        meter.stage(0, Stage::Extract, t0);
        assert_eq!(meter.started_targets().next().map(Target::stages), Some(vec![(Lane::Extract, StageState::Queued)]));
        meter.parsing(0, t0);
        meter.pages(0, 300);
        assert_eq!(stage(&meter.view(t0), Track::Lane(Lane::Extract)).total, 310);
        meter.advance(0, Lane::Extract, 300, t0 + secs(30));
        meter.stage(0, Stage::Chunk, t0 + secs(30));
        meter.stage(0, Stage::Enrich, t0 + secs(31));
        meter.queued(0, Lane::Enrich, 30);
        meter.working(0, Lane::Enrich, 1, t0 + secs(31));
        meter.advance(0, Lane::Enrich, 1, t0 + secs(32));
        let line = meter.started_targets().next().map(|target| (target.stages(), target.step()));
        let enriching = StageState::Working {
            done: 1,
            total: 30,
        };
        assert_eq!(line, Some((vec![(Lane::Extract, StageState::Done), (Lane::Enrich, enriching)], None)));
        meter.finished(0, false, t0 + secs(33));
        let view = meter.view(t0 + secs(33));
        let enrich = stage(&view, Track::Lane(Lane::Enrich));
        assert_eq!((enrich.done, enrich.total), (1, 1), "the failed target's requests leave the queue");
        assert_eq!(meter.started_targets().next().and_then(|target| target.finished), Some((t0 + secs(33), false)));
    }
}
