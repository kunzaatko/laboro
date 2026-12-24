//! The arithmetic behind the live display: what each stage has done, how long its work takes, the
//! time it has left and the run's time left through the pipeline.
//!
//! Every estimate comes from the run; nothing is assumed before it is measured. Extraction is
//! measured per document in its three phases at MinerU: the upload (bytes per second), the
//! server's parse (seconds per page over the server's busy time, the union of the parse
//! intervals, so that documents parsed at once count once) and the download (bytes per second, and
//! result bytes per page). Its time left is a timeline over the documents still to extract: the
//! next upload before the server has work, the server's remaining work, and the last download
//! after it ([`Meter::extraction_left`]). Enrichment and embedding are timed per unit from the
//! moment a request got its slot of the service's limit to its answer, so time spent waiting in a
//! queue is not work; an embedding batch's time is divided over its chunks, and a unit answered
//! from a cache counts as done in no time. Their time left is the mean time per unit times the
//! units left in the run (queued, and expected from the documents not chunked yet), divided by the
//! units the service works on at once ([`Concurrency`]). Until a stage
//! (or an extraction phase with work left) has been measured, its time left is unknown. Embedding
//! is measured per endpoint (`[embeddings.NAME]`), each with its own mean and limit, and the
//! embedding stage's time is the sum over its endpoints.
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

use crate::semantic::progress::{Lane, MineruEvent, Stage, TargetId, TargetWeight};
use crate::semantic::usage::Kind;

/// How many units each service works on at once: the divisor of its time left. Extraction has
/// none: `[mineru].concurrency` bounds what Laboro sends, not what the server parses at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Concurrency {
    /// The enrichment models' `concurrency`, summed.
    pub(crate) enrich: usize,
    /// `[embeddings.NAME].concurrency` by endpoint name.
    pub(crate) embed: BTreeMap<String, usize>,
    /// Targets without stages at once: 1 for `eval`, `[translator].concurrency` for lookups.
    pub(crate) targets: usize,
}

impl Default for Concurrency {
    fn default() -> Self {
        Self {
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
            Track::Lane(Lane::Enrich) => self.enrich,
            Track::Lane(Lane::Extract | Lane::Embed) => 1,
            Track::Targets => self.targets,
        };
        count.max(1)
    }

    /// The limit of an embedding endpoint (1 when it is not configured).
    fn endpoint(&self, name: &str) -> usize {
        self.embed.get(name).copied().unwrap_or(1).max(1)
    }
}

/// A service's remaining work: its units still to come, all of it in seconds, and its part of the
/// last document.
#[derive(Debug, Clone, Copy, Default)]
struct Work {
    units: f64,
    all: f64,
    last: f64,
}

/// What a stage bar counts: a pipeline lane, or the targets themselves when they have no stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    /// When the stage's first unit started and its latest finished: the span of its rate.
    since: Option<Instant>,
    last: Option<Instant>,
}

impl Queue {
    /// Mean seconds per unit done by work, once some unit has been: cache hits take no time and
    /// would make the rest of the run look faster than its requests are. While every unit came
    /// from a cache and no request was sent, the rest is taken to as well (no time).
    fn mean(&self) -> Option<f64> {
        if self.worked_units > 0 {
            Some(self.worked.as_secs_f64() / self.worked_units as f64)
        } else {
            (self.reused > 0 && self.since.is_none()).then_some(0.0)
        }
    }

    const fn left(&self) -> u64 {
        self.queued.saturating_sub(self.done)
    }

    /// Units done by work per second, from the first unit's start to the latest one's end: idle
    /// time after the latest unit does not lower it.
    fn rate(&self) -> Option<f64> {
        let units = self.done.saturating_sub(self.reused);
        let span = self.last?.saturating_duration_since(self.since?).as_secs_f64();
        (units > 0 && span > 0.0).then_some(units as f64 / span)
    }

    fn began(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }
}

/// What a stage's model requests cost so far: the priced part, and whether some had no price.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Spend {
    pub(super) priced: f64,
    pub(super) unpriced: bool,
}

/// Where a document's extraction is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ExtractPhase {
    /// Not sent yet, or held in MinerU's queue.
    #[default]
    Queued,
    Uploading,
    /// MinerU is parsing it.
    Parsing,
    Downloading,
}

/// A transfer to or from MinerU: when it started, its bytes when known, and when it ended.
#[derive(Debug, Clone, Copy)]
struct Transfer {
    from: Instant,
    bytes: Option<u64>,
    to: Option<Instant>,
}

/// MinerU's parse of a document: when its end was seen, and the server's timing.
#[derive(Debug, Clone, Copy)]
struct Parse {
    at: Instant,
    took: Option<Duration>,
    /// Start and end on the server's clock, in seconds.
    span: Option<(f64, f64)>,
}

/// A document's way through MinerU: what its line shows and what the extraction estimate measures.
#[derive(Debug, Default)]
struct Extraction {
    phase: ExtractPhase,
    /// The PDF's size from the plan.
    bytes: Option<u64>,
    upload: Option<Transfer>,
    /// MinerU holds the file: it was uploaded, or needed no upload.
    held: bool,
    /// When MinerU was first seen parsing it.
    parsing: Option<Instant>,
    parsed: Option<Parse>,
    download: Option<Transfer>,
}

/// What the finished phases of the run's extractions measured.
#[derive(Debug, Clone, Copy, Default)]
struct Rates {
    /// Seconds per uploaded byte, and uploaded bytes per page.
    upload: Option<f64>,
    upload_bytes_per_page: Option<f64>,
    /// The server's busy seconds per page parsed, and its parallelism: the documents' parse times
    /// over the busy time (at least 1).
    page: Option<f64>,
    parallel: f64,
    /// Seconds per downloaded byte, and result bytes per page.
    download: Option<f64>,
    result_bytes_per_page: Option<f64>,
}

/// The length of the union of `intervals`.
fn busy(mut intervals: Vec<(f64, f64)>) -> f64 {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0;
    let mut reach = f64::NEG_INFINITY;
    for (start, end) in intervals {
        if end > reach {
            total += end - start.max(reach);
            reach = end;
        }
    }
    total
}

/// `units` at `rate` seconds each: no time without units, unknown without a rate.
fn timed(units: f64, rate: Option<f64>) -> Option<f64> {
    if units <= 0.0 {
        Some(0.0)
    } else {
        Some(units * rate?)
    }
}

/// The state of one of a target's stages, for its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StageState {
    /// Extraction, not done yet.
    Extracting(ExtractPhase),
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
    /// Its way through MinerU.
    mineru: Extraction,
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
    /// Its units in the lane are final, by [`slot`]: enrichment queues all of them at once, and
    /// so does embedding, before the target reaches it.
    settled: [bool; 3],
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
                    } else {
                        StageState::Extracting(self.mineru.phase)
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
    /// `total` includes the units expected from documents that have not reached the stage.
    pub(super) estimated: bool,
    /// Units the stage has completed: until one has, nothing is measured.
    pub(super) measured: bool,
    /// Units done by work per second.
    pub(super) rate: Option<f64>,
    /// What its model requests cost so far; `None` before any.
    pub(super) spend: Option<Spend>,
    /// `None` until a unit has been worked.
    pub(super) left: Option<Duration>,
    /// Once the stage is done, the span from its first unit's start to its last one's end.
    pub(super) took: Option<Duration>,
    pub(super) activity: Activity,
}

/// Whether a stage has work in hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Activity {
    /// Some of its units are queued or in flight.
    Working,
    /// It has nothing in hand, but documents still to reach it.
    Waiting,
    /// No document has work left for it.
    Done,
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
    /// What each track's model requests cost so far.
    spend: BTreeMap<Track, Spend>,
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
                mineru: Extraction {
                    bytes: weight.bytes,
                    ..Extraction::default()
                },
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
            let document = target.is_document();
            self.order.push(id);
            if !document {
                self.whole.began(now);
            }
        }
    }

    /// The target entered `stage`; a stage past extraction completes it.
    pub(super) fn stage(&mut self, id: TargetId, stage: Stage) {
        let Some(target) = self.live(id) else {
            return;
        };
        target.stage = Some(stage);
        if let Some(lane) = stage.lane() {
            target.entered[slot(lane)] = true;
        }
        match stage {
            Stage::Embed => target.settled[slot(Lane::Embed)] = true,
            Stage::Write => target.settled = [true; 3],
            _ => {}
        }
        if stage != Stage::Extract {
            let pages = target.queued[slot(Lane::Extract)];
            self.extracted(id, pages);
        }
    }

    /// The target's PDF moved on at MinerU.
    pub(super) fn mineru(&mut self, id: TargetId, event: MineruEvent, now: Instant) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        self.queues[slot(Lane::Extract)].began(now);
        let extraction = &mut target.mineru;
        match event {
            MineruEvent::Uploading {
                bytes,
            } => {
                extraction.phase = ExtractPhase::Uploading;
                extraction.upload = Some(Transfer {
                    from: now,
                    bytes: Some(bytes),
                    to: None,
                });
            }
            MineruEvent::Uploaded | MineruEvent::Queued => {
                extraction.phase = ExtractPhase::Queued;
                extraction.held = true;
                if let Some(upload) = &mut extraction.upload {
                    upload.to.get_or_insert(now);
                }
            }
            MineruEvent::Parsing => {
                extraction.phase = ExtractPhase::Parsing;
                extraction.held = true;
                extraction.parsing.get_or_insert(now);
            }
            MineruEvent::Parsed {
                took,
                span,
            } => {
                extraction.held = true;
                extraction.parsed = Some(Parse {
                    at: now,
                    took,
                    span,
                });
            }
            MineruEvent::Downloading {
                bytes,
            } => {
                extraction.phase = ExtractPhase::Downloading;
                extraction.download = Some(Transfer {
                    from: now,
                    bytes,
                    to: None,
                });
            }
            MineruEvent::Downloaded {
                bytes,
            } => {
                if let Some(download) = &mut extraction.download {
                    download.bytes = Some(bytes);
                    download.to = Some(now);
                }
            }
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
        if lane == Lane::Enrich {
            target.settled[slot(lane)] = true;
        }
        if let (Lane::Embed, Some(name)) = (lane, &target.endpoint) {
            target.embedded.entry(name.clone()).or_default().0 += units;
            self.endpoints.entry(name.clone()).or_default().queued += units;
        }
    }

    /// A request for `units` of the target's work in `lane` was sent.
    pub(super) fn working(&mut self, id: TargetId, lane: Lane, units: u64, now: Instant) {
        let Some(target) = self.targets.get_mut(&id).filter(|target| target.finished.is_none()) else {
            return;
        };
        target.working[slot(lane)].push_back((now, units));
        self.queues[slot(lane)].began(now);
        if let (Lane::Embed, Some(name)) = (lane, &target.endpoint)
            && let Some(queue) = self.endpoints.get_mut(name)
        {
            queue.began(now);
        }
    }

    /// The target completed `units` of `lane`'s work. Extraction completes with its result; a
    /// request's working time is measured from its oldest unanswered start: requests of a target
    /// overlap, but the sum of their times is the same in any pairing.
    pub(super) fn advance(&mut self, id: TargetId, lane: Lane, units: u64, now: Instant) {
        if lane == Lane::Extract {
            self.extracted(id, units);
            self.queues[slot(lane)].last = Some(now);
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
        self.queues[at].last = Some(now);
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

    /// The target's extraction completed with `pages`.
    fn extracted(&mut self, id: TargetId, pages: u64) {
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
    }

    /// Model requests of `kind` cost `cost` (`None`: no price configured). Enrichment and embedding
    /// count on their stage bar; a run without stages (`eval`) counts every kind on its one bar.
    pub(super) fn spent(&mut self, kind: Kind, cost: Option<f64>) {
        let track = match kind {
            Kind::Enrichment if self.runs[slot(Lane::Enrich)] => Track::Lane(Lane::Enrich),
            Kind::Embedding if self.runs[slot(Lane::Embed)] => Track::Lane(Lane::Embed),
            _ => Track::Targets,
        };
        let spend = self.spend.entry(track).or_default();
        match cost {
            Some(cost) => spend.priced += cost,
            None => spend.unpriced = true,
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
            self.whole.last = Some(now);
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

    /// The seconds `track` needs for the rest of the run's work: what is queued and, in enrichment
    /// and embedding, what the documents not chunked yet will add. `None` until it is measured.
    fn stage_left(&self, track: Track, now: Instant) -> Option<f64> {
        match track {
            Track::Lane(Lane::Extract) => self.extraction_left(now),
            Track::Lane(lane) => Some(self.lane_work(lane)?.iter().map(|work| work.all).sum()),
            Track::Targets => {
                let left = self.whole.left();
                if left == 0 {
                    return Some(0.0);
                }
                let at_once = (self.concurrency.of(track) as u64).min(left).max(1);
                Some(left as f64 * self.whole.mean()? / at_once as f64)
            }
        }
    }

    /// Whether `track` has work in hand: extraction while a started document is not extracted,
    /// enrichment and embedding while queued units are not done, and a run without stages while a
    /// started target is unfinished.
    fn activity(&self, track: Track) -> Activity {
        let (working, pending) = match track {
            Track::Lane(lane) => {
                let at = slot(lane);
                let runs: Vec<&Target> = self.unfinished().filter(|target| target.runs[at]).collect();
                match lane {
                    Lane::Extract => (
                        runs.iter().any(|target| target.started.is_some() && !target.extracted),
                        runs.iter().any(|target| !target.extracted),
                    ),
                    Lane::Enrich | Lane::Embed => (
                        self.queues[at].left() > 0,
                        runs.iter().any(|target| !target.settled[at] || target.done[at] < target.queued[at]),
                    ),
                }
            }
            Track::Targets => {
                (self.unfinished().any(|target| target.started.is_some()), self.unfinished().next().is_some())
            }
        };
        match (working, pending) {
            (true, _) => Activity::Working,
            (false, true) => Activity::Waiting,
            (false, false) => Activity::Done,
        }
    }

    fn unfinished(&self) -> impl Iterator<Item = &Target> {
        self.targets.values().filter(|target| target.finished.is_none())
    }

    /// Seconds since the run started, the clock of the local intervals.
    fn at(&self, instant: Instant) -> f64 {
        self.started.map_or(0.0, |started| instant.saturating_duration_since(started).as_secs_f64())
    }

    /// The rates the finished phases of every extraction measured.
    fn rates(&self) -> Rates {
        let transfers = |pick: fn(&Extraction) -> Option<Transfer>| {
            let (mut intervals, mut bytes, mut pages) = (Vec::new(), 0u64, 0u64);
            for target in self.targets.values() {
                if let Some(Transfer {
                    from,
                    bytes: Some(size),
                    to: Some(to),
                }) = pick(&target.mineru)
                {
                    intervals.push((self.at(from), self.at(to)));
                    bytes += size;
                    pages += u64::from(target.pages);
                }
            }
            let per_byte = (bytes > 0).then(|| busy(intervals) / bytes as f64);
            let per_page = (pages > 0).then_some(bytes as f64 / pages as f64);
            (per_byte, per_page)
        };
        let (upload, upload_bytes_per_page) = transfers(|extraction| extraction.upload);
        let (download, result_bytes_per_page) = transfers(|extraction| extraction.download);
        // The parses with a duration: the server's, else the one observed between polls.
        struct Timed {
            took: f64,
            server: Option<(f64, f64)>,
            local: (f64, f64),
            pages: u64,
        }
        let parses: Vec<Timed> = self
            .targets
            .values()
            .filter_map(|target| {
                let parse = target.mineru.parsed?;
                let observed = || target.mineru.parsing.map(|since| parse.at.saturating_duration_since(since));
                let took = parse.took.or_else(observed)?.as_secs_f64();
                let end = self.at(parse.at);
                Some(Timed {
                    took,
                    server: parse.span,
                    local: (end - took, end),
                    pages: u64::from(target.pages),
                })
            })
            .collect();
        // One clock for the union: the server's when every parse has its span.
        let server = parses.iter().all(|parse| parse.server.is_some());
        let spans = parses.iter().map(|parse| parse.server.filter(|_| server).unwrap_or(parse.local));
        let busy_time = busy(spans.collect());
        let pages: u64 = parses.iter().map(|parse| parse.pages).sum();
        let took: f64 = parses.iter().map(|parse| parse.took).sum();
        Rates {
            upload,
            upload_bytes_per_page,
            page: (pages > 0).then_some(busy_time / pages as f64),
            parallel: if busy_time > 0.0 {
                (took / busy_time).max(1.0)
            } else {
                1.0
            },
            download,
            result_bytes_per_page,
        }
    }

    /// The seconds until every document still to extract is downloaded: the next upload before
    /// the server has work, the server's remaining work, and the last download after it; or the
    /// uploads and the downloads when they are slower. `None` while a phase with work left has
    /// not been measured.
    fn extraction_left(&self, now: Instant) -> Option<f64> {
        let rates = self.rates();
        let waiting: Vec<&Target> =
            self.unfinished().filter(|target| target.runs[slot(Lane::Extract)] && !target.extracted).collect();
        let since = |instant: Instant| now.saturating_duration_since(instant).as_secs_f64();
        let mean = |sum: f64, count: usize| {
            if count > 0 {
                sum / count as f64
            } else {
                0.0
            }
        };

        // Uploads: the documents MinerU does not hold yet, less what running uploads have sent.
        let (mut uploads, mut first, mut held) = (0.0, f64::INFINITY, false);
        let (mut to_send, mut to_send_pages) = (0, 0.0);
        for target in &waiting {
            let extraction = &target.mineru;
            if extraction.held {
                held |= extraction.parsed.is_none();
                continue;
            }
            let pages = f64::from(target.pages);
            let bytes = match extraction.upload.and_then(|upload| upload.bytes).or(extraction.bytes) {
                Some(bytes) => bytes as f64,
                None => pages * rates.upload_bytes_per_page?,
            };
            let sent = extraction.upload.map_or(0.0, |upload| since(upload.from));
            let left = (timed(bytes, rates.upload)? - sent).max(0.0);
            uploads += left;
            first = first.min(left);
            to_send += 1;
            to_send_pages += pages;
        }
        let first = if held || to_send == 0 {
            0.0
        } else {
            first
        };

        // Parsing: the pages MinerU has not parsed, less the work done on the ones it parses. A
        // document parsing longer than its pages measure is due now.
        let unparsed: Vec<&&Target> = waiting.iter().filter(|target| target.mineru.parsed.is_none()).collect();
        let mut parsing = 0.0;
        for target in &unparsed {
            let work = timed(f64::from(target.pages), rates.page)?;
            let done = target.mineru.parsing.map_or(0.0, |start| since(start) / rates.parallel);
            parsing += (work - done).max(0.0);
        }
        let last_parse = timed(mean(to_send_pages, to_send), rates.page)? * rates.parallel;

        // Downloads: the result bytes still to come, by the measured result size per page.
        let (mut downloads, mut unparsed_downloads) = (0.0, 0.0);
        for target in &waiting {
            let extraction = &target.mineru;
            let pages = f64::from(target.pages);
            let bytes = match extraction.download.and_then(|download| download.bytes) {
                Some(bytes) => bytes as f64,
                None => pages * rates.result_bytes_per_page?,
            };
            let received = extraction.download.map_or(0.0, |download| since(download.from));
            let left = (timed(bytes, rates.download)? - received).max(0.0);
            downloads += left;
            if extraction.parsed.is_none() {
                unparsed_downloads += left;
            }
        }
        let last_download = mean(unparsed_downloads, unparsed.len());

        let parsed_by = if unparsed.is_empty() {
            0.0
        } else {
            (uploads + last_parse).max(first + parsing)
        };
        Some((parsed_by + last_download).max(downloads))
    }

    /// When `lane` ends, in seconds from now, given that the stage before it ends at `previous`:
    /// the later of `previous` plus the stage's work on the last document to reach it, and all its
    /// work still to come. Embedding sums both over its endpoints.
    fn pipeline_end(&self, lane: Lane, previous: f64) -> Option<f64> {
        let works = self.lane_work(lane)?;
        let all: f64 = works.iter().map(|work| work.all).sum();
        let last: f64 = works.iter().map(|work| work.last).sum();
        if all <= 0.0 {
            return Some(previous);
        }
        Some((previous + last).max(all))
    }

    /// The remaining work of enrichment or embedding, one entry per service: embedding has one
    /// per endpoint. Until an endpoint has been seen, embedding is judged by its documents alone:
    /// none to come once the written documents needed none, unknown before any was written.
    fn lane_work(&self, lane: Lane) -> Option<Vec<Work>> {
        let at = slot(lane);
        if lane == Lane::Embed && !self.endpoints.is_empty() {
            return self
                .endpoints
                .iter()
                .map(|(name, queue)| {
                    let units = |target: &Target| target.embedded.get(name).copied().unwrap_or_default();
                    // An endpoint not measured yet (its first request failed) takes the stage's mean.
                    let mean = queue.mean().or_else(|| self.queues[at].mean());
                    self.work(at, units, mean, self.concurrency.endpoint(name) as f64)
                })
                .collect();
        }
        let units = |target: &Target| (target.queued[at], target.done[at]);
        let concurrency = self.concurrency.of(Track::Lane(lane)) as f64;
        Some(vec![self.work(at, units, self.queues[at].mean(), concurrency)?])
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
            .filter(|target| target.runs[at] && target.settled[at])
            .fold((0, 0), |(sum, pages), target| (sum + units(target).0, pages + u64::from(target.pages)));
        let ratio = (pages > 0).then_some(written as f64 / pages as f64);
        let (mut to_come, mut waiting, mut waiting_pages) = (0.0, 0u64, 0u64);
        for target in self.unfinished().filter(|target| target.runs[at]) {
            let (queued, done) = units(target);
            // Until some document's units are final, a document in the stage counts what it has
            // queued, and one that has not reached it cannot be estimated.
            let expected = match ratio {
                _ if target.settled[at] => queued as f64,
                Some(ratio) => (queued as f64).max(f64::from(target.pages) * ratio),
                None if target.entered[at] => queued as f64,
                None => return None,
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
            units: to_come,
            all: to_come * mean / concurrency,
            last,
        })
    }

    /// The units a stage bar counts to: in enrichment and embedding, once measurable, what is done
    /// plus all the work still to come, estimated while some document has not been chunked.
    fn stage_total(&self, track: Track) -> (u64, bool) {
        let queue = self.queue(track);
        let queued = queue.queued.max(queue.done);
        let Track::Lane(lane @ (Lane::Enrich | Lane::Embed)) = track else {
            return (queued, false);
        };
        let Some(works) = self.lane_work(lane) else {
            return (queued, false);
        };
        let at = slot(lane);
        let to_come: f64 = works.iter().map(|work| work.units).sum();
        let total = (queue.done + to_come.round() as u64).max(queued);
        let estimated = self.unfinished().any(|target| target.runs[at] && !target.settled[at]);
        (total, estimated && total > queued)
    }

    /// The run's time left in seconds, stage after stage.
    fn time_left(&self, now: Instant) -> Option<f64> {
        if self.targets.is_empty() || self.all_finished() {
            return Some(0.0);
        }
        if !self.runs.contains(&true) {
            return self.stage_left(Track::Targets, now);
        }
        let mut end = if self.runs[slot(Lane::Extract)] {
            self.stage_left(Track::Lane(Lane::Extract), now)?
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
                let (total, estimated) = self.stage_total(track);
                let activity = self.activity(track);
                let took = (activity == Activity::Done)
                    .then(|| Some(queue.last?.saturating_duration_since(queue.since?)))
                    .flatten();
                StageView {
                    track,
                    done: queue.done,
                    total,
                    estimated,
                    measured: queue.done > 0,
                    rate: queue.rate(),
                    spend: self.spend.get(&track).copied(),
                    left: self.stage_left(track, now).and_then(seconds),
                    took,
                    activity,
                }
            })
            .collect();
        let left = self.time_left(now).and_then(seconds);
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
            bytes: Some(1000),
            extract,
            enrich,
            embed: true,
        }
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn concurrency(enrich: usize, embed: usize) -> Concurrency {
        Concurrency {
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
        let mut limits = concurrency(1, 1);
        limits.embed = BTreeMap::from([("a".to_owned(), 1), ("b".to_owned(), 2)]);
        let mut meter = Meter::new(limits);
        meter.planned(&[document(0, 10, false, false)], t0);
        meter.started(0, "Paper".into(), t0);
        meter.stage(0, Stage::Embed);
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

    /// Sends a target's 1000 bytes to MinerU at `at` in no time.
    fn upload(meter: &mut Meter, id: TargetId, at: Instant) {
        meter.started(id, format!("doc {id}"), at);
        meter.stage(id, Stage::Extract);
        meter.mineru(
            id,
            MineruEvent::Uploading {
                bytes: 1000,
            },
            at,
        );
        meter.mineru(id, MineruEvent::Uploaded, at);
    }

    /// Ends a target's parse at `at`, `took` after it started, with the server's `span`.
    fn parsed(meter: &mut Meter, id: TargetId, at: Instant, took: Duration, span: Option<(f64, f64)>) {
        meter.mineru(
            id,
            MineruEvent::Parsed {
                took: Some(took),
                span,
            },
            at,
        );
    }

    /// Downloads a target's 100-byte result from `from` to `to` and completes its extraction.
    fn download(meter: &mut Meter, id: TargetId, pages: u32, from: Instant, to: Instant) {
        let bytes = 100;
        meter.mineru(
            id,
            MineruEvent::Downloading {
                bytes: Some(bytes),
            },
            from,
        );
        meter.mineru(
            id,
            MineruEvent::Downloaded {
                bytes,
            },
            to,
        );
        meter.pages(id, pages);
        meter.advance(id, Lane::Extract, u64::from(pages), to);
    }

    /// Extracts a target through MinerU: uploaded and parsing from `start`, its result `parse`
    /// later; upload and download take no time.
    fn extract(meter: &mut Meter, id: TargetId, pages: u32, start: Instant, parse: Duration) {
        upload(meter, id, start);
        meter.mineru(id, MineruEvent::Parsing, start);
        parsed(meter, id, start + parse, parse, None);
        download(meter, id, pages, start + parse, start + parse);
    }

    /// Embeds `chunks` in one request taking `work`, sent at `start`, then writes the target.
    fn embed(meter: &mut Meter, id: TargetId, chunks: u64, start: Instant, work: Duration) {
        meter.stage(id, Stage::Embed);
        meter.embedding(id, "e");
        meter.queued(id, Lane::Embed, chunks);
        meter.working(id, Lane::Embed, chunks, start);
        meter.advance(id, Lane::Embed, chunks, start + work);
        meter.stage(id, Stage::Write);
        meter.finished(id, true, start + work);
    }

    #[test]
    fn extraction_time_left_is_unknown_until_a_document_is_downloaded() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&[document(0, 10, true, false), document(1, 10, true, false)], t0);
        upload(&mut meter, 0, t0);
        meter.mineru(0, MineruEvent::Parsing, t0);
        parsed(&mut meter, 0, t0 + secs(20), secs(20), None);
        meter.mineru(
            0,
            MineruEvent::Downloading {
                bytes: Some(100),
            },
            t0 + secs(20),
        );
        let view = meter.view(t0 + secs(21));
        let extraction = stage(&view, Track::Lane(Lane::Extract));
        assert_eq!((extraction.done, extraction.total, extraction.left), (0, 20, None), "no download measured");
        assert_eq!((view.left, view.share), (None, None));
        download(&mut meter, 0, 10, t0 + secs(20), t0 + secs(21));
        // The other document: its upload in no time, 10 pages at 2 s, 100 bytes at 1 s.
        assert_eq!(stage(&meter.view(t0 + secs(21)), Track::Lane(Lane::Extract)).left, Some(secs(21)));
    }

    #[test]
    fn every_stage_keeps_an_estimate_when_its_work_is_cached_overdue_or_failed() {
        let t0 = Instant::now();
        // Enrichment answered from the cache: the rest is taken as cached too.
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&[document(0, 10, false, true), document(1, 10, false, true)], t0);
        meter.started(0, "first".into(), t0);
        meter.stage(0, Stage::Enrich);
        meter.queued(0, Lane::Enrich, 4);
        meter.reused(0, Lane::Enrich, 4);
        embed(&mut meter, 0, 8, t0, secs(8));
        assert_eq!(meter.view(t0 + secs(8)).left, Some(secs(8)), "the second document's chunks");

        // An endpoint whose first request failed takes the stage's mean.
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(
            &[document(0, 10, false, false), document(1, 10, false, false), document(2, 10, false, false)],
            t0,
        );
        meter.started(0, "first".into(), t0);
        embed(&mut meter, 0, 8, t0, secs(8));
        meter.started(1, "second".into(), t0 + secs(8));
        meter.stage(1, Stage::Embed);
        meter.embedding(1, "images");
        meter.queued(1, Lane::Embed, 2);
        meter.working(1, Lane::Embed, 2, t0 + secs(8));
        meter.finished(1, false, t0 + secs(9));
        assert!(meter.view(t0 + secs(9)).left.is_some());

        // A parse running past its pages' measure is due now.
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&[document(0, 10, true, false), document(1, 10, true, false)], t0);
        extract(&mut meter, 0, 10, t0, secs(20));
        upload(&mut meter, 1, t0 + secs(20));
        meter.mineru(1, MineruEvent::Parsing, t0 + secs(20));
        let late = stage(&meter.view(t0 + secs(200)), Track::Lane(Lane::Extract));
        assert_eq!(late.left, Some(secs(0)), "only its instant download is left");
    }

    #[test]
    fn a_server_that_parses_one_document_at_a_time_is_measured_per_page() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        let planned: Vec<TargetWeight> =
            [10, 10, 10, 20].into_iter().enumerate().map(|(id, pages)| document(id, pages, true, false)).collect();
        meter.planned(&planned, t0);
        // Two documents parsed one after the other, 20 s each on the server's clock.
        for id in [0, 1] {
            upload(&mut meter, id, t0);
        }
        let end = |id: u64| t0 + secs(20 * (id + 1));
        for id in [0, 1] {
            let start = 20.0 * id as f64;
            parsed(&mut meter, id as usize, end(id), secs(20), Some((start, start + 20.0)));
            download(&mut meter, id as usize, 10, end(id), end(id));
        }
        // 30 pages wait at MinerU: 60 s at 2 s a page.
        for id in [2, 3] {
            upload(&mut meter, id, t0 + secs(40));
        }
        assert_eq!(stage(&meter.view(t0 + secs(40)), Track::Lane(Lane::Extract)).left, Some(secs(60)));
        // The 10-page one has been parsing for 10 s: half of its work is done.
        meter.mineru(2, MineruEvent::Parsing, t0 + secs(40));
        assert_eq!(stage(&meter.view(t0 + secs(50)), Track::Lane(Lane::Extract)).left, Some(secs(50)));
        // Parsing it for longer than its 20 s makes it due now: the 20-page one's 40 s are left.
        assert_eq!(stage(&meter.view(t0 + secs(61)), Track::Lane(Lane::Extract)).left, Some(secs(40)));
    }

    #[test]
    fn a_server_that_parses_two_at_once_counts_its_busy_time_once() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&(0..3).map(|id| document(id, 10, true, false)).collect::<Vec<_>>(), t0);
        // Two 10-page documents parsed over the same 40 s: 2 s a page, two at once.
        for id in [0, 1] {
            upload(&mut meter, id, t0);
            parsed(&mut meter, id, t0 + secs(40), secs(40), Some((100.0, 140.0)));
            download(&mut meter, id, 10, t0 + secs(40), t0 + secs(40));
        }
        // The third waits at the server: 10 pages at 2 s, not at the 4 s each document took.
        upload(&mut meter, 2, t0 + secs(40));
        assert_eq!(stage(&meter.view(t0 + secs(40)), Track::Lane(Lane::Extract)).left, Some(secs(20)));
    }

    #[test]
    fn the_first_upload_and_the_last_download_frame_the_parsing() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&[document(0, 10, true, false), document(1, 10, true, false)], t0);
        // 1000 bytes up in 2 s, 10 pages parsed in 20 s, 100 bytes down in 1 s.
        meter.started(0, "doc 0".into(), t0);
        meter.mineru(
            0,
            MineruEvent::Uploading {
                bytes: 1000,
            },
            t0,
        );
        meter.mineru(0, MineruEvent::Uploaded, t0 + secs(2));
        meter.mineru(0, MineruEvent::Parsing, t0 + secs(2));
        parsed(&mut meter, 0, t0 + secs(22), secs(20), None);
        download(&mut meter, 0, 10, t0 + secs(22), t0 + secs(23));
        // The other document: 2 s up, 20 s parsing, 1 s down.
        assert_eq!(stage(&meter.view(t0 + secs(23)), Track::Lane(Lane::Extract)).left, Some(secs(23)));
        // Half way through its upload.
        meter.started(1, "doc 1".into(), t0 + secs(23));
        meter.mineru(
            1,
            MineruEvent::Uploading {
                bytes: 1000,
            },
            t0 + secs(23),
        );
        assert_eq!(stage(&meter.view(t0 + secs(24)), Track::Lane(Lane::Extract)).left, Some(secs(22)));
    }

    #[test]
    fn queue_waits_are_not_working_time_and_concurrency_divides_the_time_left() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(4, 1));
        meter.planned(&[document(0, 10, false, true)], t0);
        meter.started(0, "paper".into(), t0);
        meter.stage(0, Stage::Enrich);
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
    fn a_batch_divides_its_time_over_its_chunks_and_cache_hits_do_not_count() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 2));
        meter.planned(&[document(0, 10, false, false)], t0);
        meter.started(0, "paper".into(), t0);
        meter.stage(0, Stage::Embed);
        meter.embedding(0, "e");
        meter.queued(0, Lane::Embed, 100);
        meter.working(0, Lane::Embed, 32, t0);
        meter.reused(0, Lane::Embed, 32);
        assert_eq!(stage(&meter.view(t0), Track::Lane(Lane::Embed)).left, None, "a cache hit measures nothing");
        meter.advance(0, Lane::Embed, 32, t0 + secs(16));
        // 16 s over the 32 chunks embedded is 0.5 s a chunk; the 32 cache hits do not lower it. 36
        // left, two batches at once.
        let left = stage(&meter.view(t0 + secs(16)), Track::Lane(Lane::Embed)).left;
        assert_eq!(left, Some(secs(9)));
    }

    #[test]
    fn the_time_left_follows_the_pipeline() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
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
        meter.stage(1, Stage::Embed);
        meter.embedding(1, "e");
        meter.queued(1, Lane::Embed, 2000);
        let view = meter.view(t0 + secs(210));
        // Its 2000 chunks are final once it embeds, so they count in the chunks per page: 2020 over
        // 20 pages, 1010 for each of the last two documents. 4020 chunks at 0.5 s.
        assert_eq!(view.left, Some(secs(2010)));
    }

    #[test]
    fn enrichment_feeds_embedding_and_skipped_stages_add_nothing() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(2, 1));
        // Cached extractions: the run has no extraction stage.
        meter.planned(&[document(0, 10, false, true), document(1, 10, false, true)], t0);
        assert!(!meter.view(t0).stages.iter().any(|stage| stage.track == Track::Lane(Lane::Extract)));
        meter.started(0, "first".into(), t0);
        meter.stage(0, Stage::Enrich);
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
    fn a_stage_works_while_it_has_units_in_hand_and_waits_otherwise() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(2, 1));
        meter.planned(&[document(0, 10, true, true), document(1, 10, true, true)], t0);
        let activity = |meter: &mut Meter| meter.view(t0).stages.iter().map(|stage| stage.activity).collect::<Vec<_>>();
        use Activity::{Done, Waiting, Working};
        assert_eq!(activity(&mut meter), [Waiting, Waiting, Waiting], "nothing started");
        meter.started(0, "first".into(), t0);
        assert_eq!(activity(&mut meter), [Working, Waiting, Waiting]);
        extract(&mut meter, 0, 10, t0, secs(10));
        meter.stage(0, Stage::Enrich);
        meter.queued(0, Lane::Enrich, 2);
        assert_eq!(activity(&mut meter), [Waiting, Working, Waiting], "the second is not started");
        meter.working(0, Lane::Enrich, 2, t0 + secs(10));
        meter.advance(0, Lane::Enrich, 2, t0 + secs(20));
        assert_eq!(activity(&mut meter), [Waiting, Waiting, Waiting], "the first is between stages");
        embed(&mut meter, 0, 8, t0 + secs(20), secs(8));
        meter.finished(0, true, t0 + secs(28));
        meter.started(1, "second".into(), t0 + secs(28));
        assert_eq!(activity(&mut meter), [Working, Waiting, Waiting]);
        meter.finished(1, false, t0 + secs(30));
        assert_eq!(activity(&mut meter), [Done, Done, Done]);
    }

    #[test]
    fn stage_bars_count_the_documents_not_chunked_yet() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        // Ten cached extractions of 10 pages; the first is enriched (4 requests at 10 s) and
        // embedded (8 chunks at 1 s) while the others wait.
        let planned: Vec<TargetWeight> = (0..10).map(|id| document(id, 10, false, true)).collect();
        meter.planned(&planned, t0);
        meter.started(0, "first".into(), t0);
        meter.stage(0, Stage::Enrich);
        meter.queued(0, Lane::Enrich, 4);
        for request in 0..4 {
            meter.working(0, Lane::Enrich, 1, t0 + secs(request * 10));
            meter.advance(0, Lane::Enrich, 1, t0 + secs(request * 10 + 10));
        }
        embed(&mut meter, 0, 8, t0 + secs(40), secs(8));
        let view = meter.view(t0 + secs(48));
        // Nothing is queued, yet nine documents of 4 requests and 8 chunks each are to come.
        let enrich = stage(&view, Track::Lane(Lane::Enrich));
        assert_eq!((enrich.done, enrich.total, enrich.estimated), (4, 40, true));
        assert_eq!(enrich.left, Some(secs(360)));
        let embed = stage(&view, Track::Lane(Lane::Embed));
        assert_eq!((embed.done, embed.total), (8, 80));
        assert_eq!(embed.left, Some(secs(72)));
        assert_eq!(view.left, Some(secs(368)));
    }

    #[test]
    fn a_stage_rate_spans_its_work_and_ignores_cache_hits_and_idle_time() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        meter.planned(&[document(0, 10, false, false), document(1, 10, false, false)], t0);
        meter.started(0, "first".into(), t0);
        meter.stage(0, Stage::Embed);
        meter.embedding(0, "e");
        meter.queued(0, Lane::Embed, 30);
        meter.reused(0, Lane::Embed, 10);
        assert_eq!(stage(&meter.view(t0), Track::Lane(Lane::Embed)).rate, None, "a cache hit is no work");
        meter.working(0, Lane::Embed, 20, t0 + secs(2));
        meter.advance(0, Lane::Embed, 20, t0 + secs(6));
        // 20 chunks from the request's start at 2 s to its answer at 6 s, however long the run idles.
        assert_eq!(stage(&meter.view(t0 + secs(60)), Track::Lane(Lane::Embed)).rate, Some(5.0));
    }

    #[test]
    fn the_share_never_decreases() {
        let t0 = Instant::now();
        let mut meter = Meter::new(concurrency(1, 1));
        let mut planned: Vec<TargetWeight> = (0..3).map(|id| document(id, 10, true, false)).collect();
        planned[2].estimated = true;
        meter.planned(&planned, t0);
        extract(&mut meter, 0, 10, t0, secs(10));
        meter.stage(0, Stage::Write);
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
            meter.stage(id, Stage::Write);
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
        meter.stage(0, Stage::Extract);
        let queued = StageState::Extracting(ExtractPhase::Queued);
        assert_eq!(meter.started_targets().next().map(Target::stages), Some(vec![(Lane::Extract, queued)]));
        meter.mineru(0, MineruEvent::Parsing, t0);
        meter.pages(0, 300);
        assert_eq!(stage(&meter.view(t0), Track::Lane(Lane::Extract)).total, 310);
        meter.advance(0, Lane::Extract, 300, t0 + secs(30));
        meter.stage(0, Stage::Chunk);
        meter.stage(0, Stage::Enrich);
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
        // The failed target's requests leave the queue; the other document's 10 pages are expected
        // to add one, at the failed one's 30 requests for 300 pages.
        assert_eq!((enrich.done, enrich.total, enrich.estimated), (1, 2, true));
        assert_eq!(meter.started_targets().next().and_then(|target| target.finished), Some((t0 + secs(33), false)));
    }
}
