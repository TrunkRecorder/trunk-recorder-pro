//! A queue of calls worked off the event thread — what an uploader needs:
//! retries with backoff, a warning status while calls are waiting, results
//! and [`Metrics`] (queue depth, upload time, how the service is answering)
//! reported for you, and calls still waiting at shutdown saved to the data
//! folder and picked up at the next start.
//!
//! ```ignore
//! let queue = CallQueue::start(host.clone(), QueueOptions::saved_in(&setup.data_dir), move |call| {
//!     match post(call) {
//!         Ok(resp) if resp.ok() => Attempt::Done { url: resp.url() },
//!         // Retried, waited on (`Retry-After`) or given up on, as its status says.
//!         Ok(resp) => Attempt::from_status(resp.status(), resp.header("retry-after"), format!("HTTP {}", resp.status())),
//!         Err(e) => Attempt::Retry(e.to_string()),
//!     }
//! });
//! // call_concluded returns   queue.push(call)   (Report::Later: the queue reports on it)
//! // in shutdown:         self.queue.shutdown(grace);
//! ```
//!
//! A plugin that sends calls to more than one place (a system's settings can
//! name a server of its own) starts it with [`CallQueue::start_by`] and says
//! which place each call goes to: each place is a lane of its own, with its
//! own workers, retries, capacity and endpoint status, so one that's down
//! doesn't hold up the others.
//!
//! **Each call is sent at least once**, a stop in between or not. [`CallQueue::shutdown`] returns by
//! its deadline whatever the workers are doing, and saves what's still being tried with what waits.
//! A try that ends after that takes its call out of the file again, if the process is still there,
//! so it's sent twice only when the process ends between the service taking it and that: as a call is
//! whose answer never came, and is retried. (While the plugin runs, its calls are in memory: killed
//! without a shutdown, it loses them.)

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::http::Failure;
use crate::protocol::{ConcludedCall, Endpoint, EndpointState, Metrics, Outcome, State};
use crate::sdk::{Host, Report};

/// What became of one try at a call.
#[derive(Clone, Debug)]
pub enum Attempt {
    /// Done; `url`: where it can be found now (or empty).
    Done { url: String },
    /// Not for this plugin (reported as skipped).
    Skip(String),
    /// The service answered and didn't take it, as it means to (it has the call already,
    /// from another recorder hearing the system, or doesn't take that kind): reported as
    /// declined, with what it said, and the service counts as answering (its status is up).
    Declined(String),
    /// Failed for now (the service is down, the network's out): try again later.
    Retry(String),
    /// Failed for now, and the service said how long to wait (`Retry-After`): try again no
    /// sooner than that (and no later than an hour), or than the next retry would be.
    Wait(String, Duration),
    /// Failed for good (it was refused): report it and move on.
    Fail(String),
}

/// The longest a service's `Retry-After` holds a call back.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

impl Attempt {
    /// What an HTTP answer with `status` (and its `Retry-After` header, if any) makes of a try,
    /// as [`Failure::from_status`] reads it: `2xx` done (no URL), busy waited on, a server
    /// error or timeout retried, anything else (a refused key, a wrong address or request)
    /// failed. `why`: what to report if it isn't done.
    pub fn from_status(status: u16, retry_after: Option<&str>, why: impl Into<String>) -> Attempt {
        match Failure::from_status(status, retry_after) {
            None => Attempt::Done { url: String::new() },
            Some(Failure::Busy(Some(wait))) => Attempt::Wait(why.into(), wait),
            Some(f) if f.retry() => Attempt::Retry(why.into()),
            Some(_) => Attempt::Fail(why.into()),
        }
    }

    /// One call's tries, one for each place it went (an upload to several systems or servers),
    /// as one: tried again if any should be (waiting the longest any service asked), else
    /// failed if any failed, else done if any took it, else declined if any service answered,
    /// else skipped.
    pub fn together(attempts: impl IntoIterator<Item = Attempt>) -> Attempt {
        let rank = |a: &Attempt| match a {
            Attempt::Wait(_, w) => (5, *w),
            Attempt::Retry(_) => (4, Duration::ZERO),
            Attempt::Fail(_) => (3, Duration::ZERO),
            Attempt::Done { .. } => (2, Duration::ZERO),
            Attempt::Declined(_) => (1, Duration::ZERO),
            Attempt::Skip(_) => (0, Duration::ZERO),
        };
        attempts.into_iter().max_by_key(rank).unwrap_or(Attempt::Skip("nowhere to send it".into()))
    }
}

#[derive(Clone, Debug)]
pub struct QueueOptions {
    /// How long to wait before each retry; after the last, the call fails.
    pub retry_after: Vec<Duration>,
    /// Calls worked on at once (in each lane).
    pub threads: usize,
    /// Where to save calls still waiting at shutdown (None: they fail).
    pub save_to: Option<PathBuf>,
    /// Calls waiting beyond this (in a lane) are refused (reported as failed).
    pub capacity: usize,
    /// A name for the status line, e.g. "upload" → "3 uploads waiting to retry".
    pub noun: &'static str,
    /// The service the work goes to ("Broadcastify Calls"), for the
    /// dashboard's endpoint status ("Broadcastify Calls at <lane>" for a
    /// lane). None: the plugin's own name is shown (or the lane's).
    pub endpoint: Option<String>,
}

impl Default for QueueOptions {
    fn default() -> Self {
        QueueOptions { retry_after: [10, 60, 300, 900].map(Duration::from_secs).to_vec(), threads: 2, save_to: None, capacity: 10_000, noun: "call", endpoint: None }
    }
}

impl QueueOptions {
    /// The defaults, saving waiting calls to `queue.jsonl` in `data_dir`.
    pub fn saved_in(data_dir: &Path) -> Self {
        QueueOptions { save_to: Some(data_dir.join("queue.jsonl")), ..Default::default() }
    }

    /// The endpoint status's name for `lane`.
    fn endpoint_name(&self, lane: &str) -> Option<String> {
        match (&self.endpoint, lane) {
            (Some(e), "") => Some(e.clone()),
            (Some(e), l) => Some(format!("{e} at {l}")),
            (None, "") => None,
            (None, l) => Some(l.to_string()),
        }
    }
}

struct Item {
    /// (Shared with [`Lane::working`] or [`Inner::saved`]: the same one is the same call.)
    call: Arc<ConcludedCall>,
    tries: usize,
    due: Instant,
    last_error: String,
}

/// The calls for one place, and how it's answering.
#[derive(Default)]
struct Lane {
    ready: VecDeque<Item>,
    waiting: Vec<Item>,
    /// Those being worked on.
    working: Vec<Arc<ConcludedCall>>,
    last_error: String,
    stats: Tally,
}

#[derive(Default)]
struct Inner {
    lanes: BTreeMap<String, Lane>,
    closing: Option<Instant>,
    /// What [`CallQueue::shutdown`] left in the save file.
    saved: Vec<Arc<ConcludedCall>>,
    /// The waiting count last reported in a status.
    reported: usize,
    /// The last error of any lane, for the status line.
    last_error: String,
    /// Something changed since metrics last went out.
    changed: bool,
    sent: Option<Instant>,
    /// Each lane's state when metrics last went out.
    sent_states: Vec<EndpointState>,
}

/// What a lane has done, for [`Metrics`].
#[derive(Default)]
struct Tally {
    retries: u64,
    bytes: u64,
    latency_ms: Option<f64>,
    last_ok: Option<f64>,
    last_error: Option<f64>,
    /// Failed tries in a row (0 after a success).
    in_a_row: u32,
    tried: bool,
    /// Unix s of the first try (the clock for "silent" before any success).
    first_try: Option<f64>,
}

/// Metrics go out at most this often, and at least this often while something changes.
const METRICS_MIN: Duration = Duration::from_secs(5);
const METRICS_MAX: Duration = Duration::from_secs(30);
/// The service counts as down after this many failed tries in a row, or
/// this long without a success while calls wait.
const DOWN_AFTER: u32 = 3;
const DOWN_SILENT: Duration = Duration::from_secs(300);

fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

impl Lane {
    fn endpoint_state(&self) -> EndpointState {
        let t = &self.stats;
        if !t.tried {
            return EndpointState::Unknown;
        }
        let since = t.last_ok.or(t.first_try).unwrap_or_else(unix_now);
        let silent = !self.waiting.is_empty() && unix_now() - since > DOWN_SILENT.as_secs_f64();
        if t.in_a_row >= DOWN_AFTER || silent {
            EndpointState::Down
        } else if t.in_a_row > 0 || !self.waiting.is_empty() {
            EndpointState::Degraded
        } else {
            EndpointState::Up
        }
    }
}

impl Inner {
    fn states(&self) -> Vec<EndpointState> {
        self.lanes.values().map(Lane::endpoint_state).collect()
    }

    fn waiting(&self) -> usize {
        self.lanes.values().map(|l| l.waiting.len()).sum()
    }

    /// The lanes' figures together, and each lane's endpoint.
    fn metrics(&self, o: &QueueOptions) -> Metrics {
        let mut m = Metrics { queued: Some(0), retrying: Some(0), in_flight: Some(0), retries: Some(0), bytes_sent: Some(0), ..Default::default() };
        let add = |a: &mut Option<u64>, b: usize| *a = Some(a.unwrap_or(0) + b as u64);
        let later = |a: &mut Option<f64>, b: Option<f64>| {
            if b > *a {
                *a = b;
            }
        };
        for (name, l) in &self.lanes {
            let t = &l.stats;
            add(&mut m.queued, l.ready.len() + l.waiting.len());
            add(&mut m.retrying, l.waiting.len());
            add(&mut m.in_flight, l.working.len());
            add(&mut m.retries, t.retries as usize);
            add(&mut m.bytes_sent, t.bytes as usize);
            let latency = t.latency_ms.map(|l| (l * 10.0).round() / 10.0);
            // The slowest place is the one to know about.
            later(&mut m.latency_ms, latency);
            later(&mut m.last_ok, t.last_ok);
            if t.last_error > m.last_error {
                m.last_error = t.last_error;
                m.last_error_text = l.last_error.clone();
            }
            if let Some(n) = o.endpoint_name(name) {
                let state = l.endpoint_state();
                let last_error = if state == EndpointState::Up { String::new() } else { l.last_error.clone() };
                m.endpoints.push(Endpoint { name: n, state, latency_ms: t.latency_ms, last_ok: t.last_ok, last_error });
            }
        }
        m
    }

    /// Send metrics when something changed and it's been a while (or a
    /// service's state changed: at once).
    fn report(&mut self, host: &Host, o: &QueueOptions) {
        let states = self.states();
        let since = self.sent.map_or(Duration::MAX, |t| t.elapsed());
        let due = (self.changed && since >= METRICS_MIN) || since >= METRICS_MAX || states != self.sent_states;
        if due {
            host.metrics(&self.metrics(o));
            self.sent = Some(Instant::now());
            self.sent_states = states;
            self.changed = false;
        }
    }
}

struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
}

type Work = dyn Fn(&ConcludedCall) -> Attempt + Send + Sync;
type LaneOf = dyn Fn(&ConcludedCall) -> String + Send + Sync;

pub struct CallQueue {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    host: Host,
    opts: QueueOptions,
    work: Arc<Work>,
    lane_of: Box<LaneOf>,
}

impl CallQueue {
    /// Start `opts.threads` workers running `work` on each call pushed — and
    /// on calls saved by the last shutdown, first.
    pub fn start<F>(host: Host, opts: QueueOptions, work: F) -> CallQueue
    where
        F: Fn(&ConcludedCall) -> Attempt + Send + Sync + 'static,
    {
        Self::start_by(host, opts, |_| String::new(), work)
    }

    /// [`start`](Self::start), with each call put in the lane `lane` names
    /// (the server it goes to, say): each lane has `opts.threads` workers of
    /// its own, and its own retries and endpoint status. Calls saved by the
    /// last shutdown are put in the lane `lane` names for them now.
    pub fn start_by<L, F>(host: Host, opts: QueueOptions, lane: L, work: F) -> CallQueue
    where
        L: Fn(&ConcludedCall) -> String + Send + Sync + 'static,
        F: Fn(&ConcludedCall) -> Attempt + Send + Sync + 'static,
    {
        let shared = Arc::new(Shared { inner: Mutex::new(Inner::default()), wake: Condvar::new() });
        let q = CallQueue { shared, workers: Mutex::new(Vec::new()), host, opts, work: Arc::new(work), lane_of: Box::new(lane) };
        if let Some(path) = &q.opts.save_to {
            let saved = load(path).unwrap_or_else(|e| {
                // (Put aside, not deleted, nor written over by the next shutdown.)
                let aside = beside(path, ".unread");
                let kept = match std::fs::rename(path, &aside) {
                    Ok(()) => format!("kept as {}", aside.display()),
                    Err(e) => format!("and couldn't be put aside ({e})"),
                };
                q.host.error(format!("the {}s left from last time can't be read ({e}): {} is {kept}", q.opts.noun, path.display()));
                Vec::new()
            });
            if !saved.is_empty() {
                q.host.info(format!("{} {}(s) left from last time", saved.len(), q.opts.noun));
                let now = Instant::now();
                let mut g = q.shared.inner.lock().unwrap();
                for call in saved {
                    let key = (q.lane_of)(&call);
                    q.lane(&mut g, &key).ready.push_back(Item { call: Arc::new(call), tries: 0, due: now, last_error: String::new() });
                }
            }
            // (Only now that they're queued.)
            let _ = std::fs::remove_file(path);
        }
        q
    }

    /// Lane `key`, started (its workers) if it's new.
    fn lane<'a>(&self, g: &'a mut Inner, key: &str) -> &'a mut Lane {
        if !g.lanes.contains_key(key) {
            g.lanes.insert(key.to_string(), Lane::default());
            let mut workers = self.workers.lock().unwrap();
            for i in 0..self.opts.threads.max(1) {
                let (sh, h, w, o, k) = (self.shared.clone(), self.host.clone(), self.work.clone(), self.opts.clone(), key.to_string());
                let name = if key.is_empty() { format!("queue-{i}") } else { format!("queue-{key}-{i}") };
                workers.push(std::thread::Builder::new().name(name).spawn(move || worker(&sh, &k, &h, &*w, &o)).expect("thread"));
            }
        }
        g.lanes.get_mut(key).unwrap()
    }

    /// Queue `call` for the workers: [`Report::Later`], as the queue reports on it (refused
    /// at once, when stopping or full), so [`crate::Plugin::call_concluded`] can return it.
    pub fn push(&self, call: ConcludedCall) -> Report {
        let key = (self.lane_of)(&call);
        let mut g = self.shared.inner.lock().unwrap();
        if g.closing.is_some() {
            drop(g);
            self.host.call_result(&call.path, Outcome::Failed, "recorder stopping", "");
            return Report::Later;
        }
        let lane = self.lane(&mut g, &key);
        if lane.ready.len() + lane.waiting.len() >= self.opts.capacity {
            drop(g);
            self.host.call_result(&call.path, Outcome::Failed, format!("too many {}s waiting", self.opts.noun), "");
            return Report::Later;
        }
        lane.ready.push_back(Item { call: Arc::new(call), tries: 0, due: Instant::now(), last_error: String::new() });
        g.changed = true;
        drop(g);
        self.shared.wake.notify_all();
        Report::Later
    }

    /// Calls queued or being worked on.
    pub fn len(&self) -> usize {
        let g = self.shared.inner.lock().unwrap();
        g.lanes.values().map(|l| l.ready.len() + l.waiting.len() + l.working.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Work what's ready until `grace` is nearly up; save the rest (or fail it), the calls still
    /// being tried then too: it returns by then even if a try doesn't, so `work` may still be running
    /// after it. Call it from [`crate::Plugin::shutdown`]; calls pushed after it are refused.
    pub fn shutdown(&mut self, grace: Duration) {
        // Leave a little of the grace period for saving.
        let deadline = Instant::now() + grace.mul_f64(0.8);
        {
            let mut g = self.shared.inner.lock().unwrap();
            if g.closing.is_some() {
                return;
            }
            g.closing = Some(deadline);
        }
        self.shared.wake.notify_all();
        // (Not joined: a try can take longer than the process has left.)
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        while Instant::now() < deadline && !workers.iter().all(JoinHandle::is_finished) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut g = self.shared.inner.lock().unwrap();
        // (Those being tried first: they've been here longest. Their workers find them gone, and end: [`late`].)
        let left: Vec<Arc<ConcludedCall>> = g
            .lanes
            .values_mut()
            .flat_map(|l| {
                let queued = l.ready.drain(..).chain(l.waiting.drain(..)).map(|i| i.call);
                l.working.drain(..).chain(queued).collect::<Vec<_>>()
            })
            .collect();
        if left.is_empty() {
            return;
        }
        if let Some(path) = &self.opts.save_to {
            match save(path, &left) {
                Ok(()) => {
                    self.host.info(format!("{} {}(s) saved for next time", left.len(), self.opts.noun));
                    g.saved = left;
                    return;
                }
                Err(e) => self.host.error(format!("couldn't save {} waiting {}(s): {e}", left.len(), self.opts.noun)),
            }
        }
        left.iter().for_each(|c| self.host.call_result(&c.path, Outcome::Failed, "recorder stopped", ""));
    }
}

/// A try at `call` that ended after [`CallQueue::shutdown`] gave up waiting for it: settled after
/// all, it's reported and leaves the save file, so it isn't sent again next time. To be retried,
/// it's there for that. (Reported as failed already, with nowhere to save it: nothing more to say.)
fn late(g: &mut Inner, host: &Host, o: &QueueOptions, call: &Arc<ConcludedCall>, r: Attempt, took: Duration) {
    let (Some(path), Some(i)) = (&o.save_to, g.saved.iter().position(|c| Arc::ptr_eq(c, call))) else { return };
    // (The file is another queue's by now, started in the same process: the call is that one's.)
    if matches!(r, Attempt::Retry(_) | Attempt::Wait(..)) || std::fs::read(path).ok() != Some(lines(&g.saved)) {
        return;
    }
    g.saved.remove(i);
    let written = if g.saved.is_empty() { std::fs::remove_file(path) } else { save(path, &g.saved) };
    if let Err(e) = written {
        host.warn(format!("a {} finished while stopping is still among those saved, and goes again next time: {e}", o.noun));
    }
    report(host, call, r, took);
}

/// Report what became of `call`, unless it's to be tried again.
fn report(host: &Host, call: &ConcludedCall, r: Attempt, took: Duration) {
    match r {
        Attempt::Done { url } => host.call_result_took(&call.path, Outcome::Ok, "", url, took),
        Attempt::Skip(m) => host.call_result(&call.path, Outcome::Skipped, m, ""),
        Attempt::Declined(m) => host.call_result(&call.path, Outcome::Declined, m, ""),
        Attempt::Fail(m) => host.call_result(&call.path, Outcome::Failed, m, ""),
        Attempt::Retry(_) | Attempt::Wait(..) => {}
    }
}

/// Work lane `key`'s calls.
fn worker(sh: &Shared, key: &str, host: &Host, work: &Work, o: &QueueOptions) {
    let mut g = sh.inner.lock().unwrap();
    loop {
        let now = Instant::now();
        let closing = g.closing;
        let lane = g.lanes.get_mut(key).expect("lane");
        // Retries that are due go to the front: they've waited longest.
        let mut i = 0;
        while i < lane.waiting.len() {
            if lane.waiting[i].due <= now {
                let it = lane.waiting.swap_remove(i);
                lane.ready.push_front(it);
            } else {
                i += 1;
            }
        }
        if let Some(deadline) = closing {
            // Stopping: work what's ready (retries not yet due are saved) until the deadline.
            if now >= deadline || lane.ready.is_empty() {
                return;
            }
        }
        let Some(mut it) = lane.ready.pop_front() else {
            let next = lane.waiting.iter().map(|w| w.due).min();
            g.report(host, o);
            let wait = next.map_or(Duration::from_secs(1), |t| t.saturating_duration_since(now)).min(Duration::from_secs(1));
            g = sh.wake.wait_timeout(g, wait).unwrap().0;
            continue;
        };
        lane.working.push(it.call.clone());
        drop(g);
        let started = Instant::now();
        let r = work(&it.call);
        let took = started.elapsed();
        let took_ms = took.as_secs_f64() * 1000.0;
        g = sh.inner.lock().unwrap();
        let lane = g.lanes.get_mut(key).expect("lane");
        let Some(i) = lane.working.iter().position(|c| Arc::ptr_eq(c, &it.call)) else {
            return late(&mut g, host, o, &it.call, r, took);
        };
        lane.working.swap_remove(i);
        g.changed = true;
        let lane = g.lanes.get_mut(key).expect("lane");
        {
            let t = &mut lane.stats;
            t.first_try.get_or_insert_with(unix_now);
            match &r {
                // The service answered: it's up, whether it took the call or not.
                Attempt::Done { .. } | Attempt::Declined(_) => {
                    t.tried = true;
                    t.in_a_row = 0;
                    t.last_ok = Some(unix_now());
                    t.latency_ms = Some(t.latency_ms.map_or(took_ms, |l| l + 0.2 * (took_ms - l)));
                    if matches!(r, Attempt::Done { .. }) {
                        let f = &it.call.files;
                        t.bytes += f.m4a.as_ref().and_then(|m| std::fs::metadata(m).ok()).or_else(|| std::fs::metadata(&f.wav).ok()).map_or(0, |m| m.len());
                    }
                }
                Attempt::Retry(_) | Attempt::Wait(..) | Attempt::Fail(_) => {
                    t.tried = true;
                    t.in_a_row += 1;
                    t.last_error = Some(unix_now());
                    t.retries += !matches!(r, Attempt::Fail(_)) as u64;
                }
                Attempt::Skip(_) => {}
            }
        }
        // What went wrong, and where (when there's more than one place).
        let said = |m: &str| if key.is_empty() { m.to_string() } else { format!("{key}: {m}") };
        let mut error = None;
        // How long the service asked for, if it did: the next try waits for it.
        let wait = if let Attempt::Wait(_, w) = &r { (*w).min(LONGEST_WAIT) } else { Duration::ZERO };
        match r {
            Attempt::Retry(m) | Attempt::Wait(m, _) => match o.retry_after.get(it.tries) {
                Some(d) => {
                    it.tries += 1;
                    it.due = Instant::now() + (*d).max(wait);
                    it.last_error = m.clone();
                    lane.last_error = m.clone();
                    error = Some(said(&m));
                    lane.waiting.push(it);
                }
                None => host.call_result(&it.call.path, Outcome::Failed, format!("gave up after {} tries: {m}", it.tries + 1), ""),
            },
            r => {
                if let Attempt::Fail(m) = &r {
                    lane.last_error = m.clone();
                    error = Some(said(m));
                }
                report(host, &it.call, r, took);
            }
        }
        if let Some(e) = error {
            g.last_error = e;
        }
        // Say when calls start or stop waiting on retries (not on every change).
        let n = g.waiting();
        if (n == 0) != (g.reported == 0) || n >= g.reported * 2 && n >= 10 {
            g.reported = n;
            if n == 0 {
                host.status(State::Ok, "");
            } else {
                let noun = if n == 1 { o.noun.to_string() } else { format!("{}s", o.noun) };
                host.status(State::Warning, format!("{n} {noun} waiting to retry: {}", g.last_error));
            }
        }
        g.report(host, o);
    }
}

/// The calls saved in `path` (none: no file). Err: it's there and can't be read.
fn load(path: &Path) -> std::io::Result<Vec<ConcludedCall>> {
    let text = match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    // (By the bytes: a line that's no call is passed over, and none after it is.)
    let calls = text.split(|&b| b == b'\n').filter_map(|l| serde_json::from_slice::<ConcludedCall>(l).ok());
    // (The user may have deleted the call meanwhile.)
    Ok(calls.filter(|c| c.files.wav.exists() || c.files.m4a.as_ref().is_some_and(|m| m.exists())).collect())
}

/// What's written of `calls`: one a line.
fn lines(calls: &[Arc<ConcludedCall>]) -> Vec<u8> {
    calls.iter().map(|c| serde_json::to_string(&**c).unwrap_or_default() + "\n").collect::<String>().into_bytes()
}

/// `path` with `end` after its name.
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(end);
    path.with_file_name(name)
}

/// Save `calls` in `path`: ended meanwhile, what was there before is still there whole.
fn save(path: &Path, calls: &[Arc<ConcludedCall>]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = beside(path, ".tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&lines(calls))?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn quick(dir: &Path) -> QueueOptions {
        QueueOptions { retry_after: vec![Duration::from_millis(20), Duration::from_millis(20)], threads: 1, ..QueueOptions::saved_in(dir) }
    }

    #[test]
    fn retries_then_succeeds_and_reports() {
        let dir = testing::temp_dir("queue");
        let (host, out) = testing::capture();
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        let mut q = CallQueue::start(host, quick(&dir), move |_| {
            if t.fetch_add(1, Ordering::SeqCst) == 0 {
                Attempt::Retry("down".into())
            } else {
                Attempt::Done { url: "u".into() }
            }
        });
        let call = testing::call(&dir, "sys1", 5);
        let _ = q.push(call.clone());
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        let out = out.output();
        assert_eq!(tries.load(Ordering::SeqCst), 2);
        assert_eq!(out.results(), vec![(call.path, Outcome::Ok, String::new(), "u".into())]);
        assert!(matches!(out.status(), Some((State::Ok, _))));
    }

    #[test]
    fn an_answers_status_says_what_becomes_of_the_try() {
        let of = |status: u16, after: Option<&str>| Attempt::from_status(status, after, "why");
        assert!(matches!(of(200, None), Attempt::Done { url } if url.is_empty()));
        assert!(matches!(of(503, Some("30")), Attempt::Wait(m, w) if m == "why" && w == Duration::from_secs(30)));
        assert!(matches!((of(503, None), of(429, None), of(500, None), of(408, None)), (Attempt::Retry(_), Attempt::Retry(_), Attempt::Retry(_), Attempt::Retry(_))));
        assert!(matches!((of(401, None), of(404, None), of(413, None)), (Attempt::Fail(_), Attempt::Fail(_), Attempt::Fail(_))));
    }

    #[test]
    fn tries_at_several_places_are_one() {
        let w = |s: u64| Attempt::Wait(format!("{s}"), Duration::from_secs(s));
        let done = || Attempt::Done { url: String::new() };
        assert!(matches!(Attempt::together([done(), Attempt::Fail("x".into())]), Attempt::Fail(_)));
        assert!(matches!(Attempt::together([Attempt::Fail("x".into()), Attempt::Retry("y".into()), done()]), Attempt::Retry(_)));
        assert!(matches!(Attempt::together([w(30), Attempt::Retry("y".into()), w(90), w(60)]), Attempt::Wait(_, d) if d.as_secs() == 90));
        assert!(matches!(Attempt::together([done(), Attempt::Skip("s".into())]), Attempt::Done { .. }));
        assert!(matches!(Attempt::together([Attempt::Skip("s".into()), Attempt::Declined("d".into())]), Attempt::Declined(m) if m == "d"));
        assert!(matches!(Attempt::together([Attempt::Declined("d".into()), done()]), Attempt::Done { .. }));
        assert!(matches!(Attempt::together([]), Attempt::Skip(m) if m == "nowhere to send it"));
    }

    /// A service that says how long to wait (`Retry-After`) isn't tried again sooner.
    #[test]
    fn a_retry_waits_as_long_as_the_service_asked() {
        let dir = testing::temp_dir("queue");
        let (host, out) = testing::capture();
        let tries = Arc::new(Mutex::new(Vec::new()));
        let t = tries.clone();
        let mut q = CallQueue::start(host, quick(&dir), move |_| {
            let mut t = t.lock().unwrap();
            t.push(Instant::now());
            if t.len() == 1 { Attempt::Wait("busy".into(), Duration::from_millis(300)) } else { Attempt::Done { url: String::new() } }
        });
        let _ = q.push(testing::call(&dir, "sys1", 5));
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        let t = tries.lock().unwrap();
        assert_eq!(t.len(), 2);
        assert!(t[1] - t[0] >= Duration::from_millis(300), "{:?}, not the queue's 20 ms", t[1] - t[0]);
        assert_eq!(out.output().results()[0].1, Outcome::Ok);
    }

    #[test]
    fn metrics_follow_the_service() {
        let dir = testing::temp_dir("queue");
        let (host, out) = testing::capture();
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        let opts = QueueOptions { endpoint: Some("Example Calls".into()), ..quick(&dir) };
        let mut q = CallQueue::start(host, opts, move |_| {
            if t.fetch_add(1, Ordering::SeqCst) == 0 {
                Attempt::Retry("503".into())
            } else {
                Attempt::Done { url: String::new() }
            }
        });
        let _ = q.push(testing::call(&dir, "sys1", 5));
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        let m = out.output().metrics();
        // The service went degraded on the retry (reported at once), then up.
        let states: Vec<EndpointState> = m.iter().filter_map(|x| x.endpoints.first().map(|e| e.state)).collect();
        assert!(states.contains(&EndpointState::Degraded), "{states:?}");
        assert_eq!(states.last(), Some(&EndpointState::Up), "{states:?}");
        let last = m.last().unwrap();
        assert_eq!(last.retries, Some(1));
        assert_eq!(last.queued, Some(0));
        assert!(last.latency_ms.is_some() && last.last_ok.is_some());
        assert_eq!(last.endpoints[0].name, "Example Calls");
    }

    /// A call the service turns away as it means to (it has it already) is declined, with what
    /// it said, and the service is up; one skipped without asking it leaves it unknown.
    #[test]
    fn a_declined_call_is_declined_and_the_service_is_up() {
        let state_after = |attempt: Attempt| {
            let dir = testing::temp_dir("queue");
            let (host, out) = testing::capture();
            let opts = QueueOptions { endpoint: Some("Example Calls".into()), ..quick(&dir) };
            let mut q = CallQueue::start(host, opts, move |_| attempt.clone());
            let call = testing::call(&dir, "sys1", 5);
            let _ = q.push(call.clone());
            let t0 = Instant::now();
            while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            q.shutdown(Duration::from_secs(1));
            let out = out.output();
            let m = out.metrics();
            let last = m.last().unwrap();
            (out.results(), last.endpoints[0].state, last.bytes_sent)
        };
        let (results, state, bytes) = state_after(Attempt::Declined("already have it".into()));
        assert_eq!((results[0].1, results[0].2.as_str()), (Outcome::Declined, "already have it"));
        assert_eq!((state, bytes), (EndpointState::Up, Some(0)));
        let (results, state, _) = state_after(Attempt::Skip("encrypted".into()));
        assert_eq!((results[0].1, state), (Outcome::Skipped, EndpointState::Unknown));
    }

    #[test]
    fn gives_up_after_the_last_retry() {
        let dir = testing::temp_dir("queue");
        let (host, out) = testing::capture();
        let mut q = CallQueue::start(host, quick(&dir), |_| Attempt::Retry("down".into()));
        let _ = q.push(testing::call(&dir, "sys1", 5));
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        let r = out.output().results();
        assert_eq!(r[0].1, Outcome::Failed);
        assert!(r[0].2.contains("3 tries"), "{}", r[0].2);
    }

    #[test]
    fn saves_what_waits_at_shutdown_and_resumes() {
        let dir = testing::temp_dir("queue");
        let (host, _) = testing::capture();
        let opts = QueueOptions { retry_after: vec![Duration::from_secs(3600)], threads: 1, ..QueueOptions::saved_in(&dir) };
        let mut q = CallQueue::start(host, opts.clone(), |_| Attempt::Retry("down".into()));
        let _ = q.push(testing::call(&dir, "sys1", 5));
        std::thread::sleep(Duration::from_millis(50));
        q.shutdown(Duration::from_secs(1));
        assert!(dir.join("queue.jsonl").exists());
        // Next start: it's worked first.
        let (host, out) = testing::capture();
        let mut q = CallQueue::start(host, opts, |_| Attempt::Done { url: String::new() });
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        assert_eq!(out.output().results()[0].1, Outcome::Ok);
        assert!(!dir.join("queue.jsonl").exists());
    }

    /// A queue of three calls whose first is being tried as it's shut down: what `shutdown` leaves,
    /// and the way to end that try. (Its one worker answers with what it's sent.)
    fn stopped_mid_try(dir: &Path, opts: QueueOptions) -> (CallQueue, testing::Captured, std::sync::mpsc::Sender<Attempt>, Vec<String>) {
        let (host, out) = testing::capture();
        let (end, ended) = std::sync::mpsc::channel();
        let (began, begun) = std::sync::mpsc::channel();
        let ended = Mutex::new(ended);
        let mut q = CallQueue::start(host, opts, move |_| {
            let _ = began.send(());
            ended.lock().unwrap().recv().unwrap_or(Attempt::Retry("gone".into()))
        });
        let calls: Vec<ConcludedCall> = (1..=3).map(|tg| testing::call(dir, "sys1", tg)).collect();
        calls.iter().for_each(|c| drop(q.push(c.clone())));
        begun.recv_timeout(Duration::from_secs(5)).unwrap();
        let t0 = Instant::now();
        q.shutdown(Duration::from_millis(200));
        assert!(t0.elapsed() < Duration::from_secs(3), "it doesn't wait for the try: {:?}", t0.elapsed());
        (q, out, end, calls.into_iter().map(|c| c.path).collect())
    }

    fn saved(dir: &Path) -> Vec<String> {
        load(&dir.join("queue.jsonl")).unwrap().into_iter().map(|c| c.path).collect()
    }

    fn within_5_s(what: &str, mut done: impl FnMut() -> bool) {
        let t0 = Instant::now();
        while !done() {
            assert!(t0.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// An upload that outlasts the grace period doesn't lose the queue: every call is saved by the
    /// deadline, the one being tried too, and that one goes from the file if the try ends well after all.
    #[test]
    fn a_try_that_outlasts_the_grace_period_loses_no_call() {
        let dir = testing::temp_dir("queue");
        let (_q, out, end, paths) = stopped_mid_try(&dir, quick(&dir));
        assert_eq!(saved(&dir), paths, "ended now, the next start has them all");
        assert!(out.output().results().is_empty(), "nothing's become of them yet");
        end.send(Attempt::Done { url: "u".into() }).unwrap();
        within_5_s("reported", || !out.output().results().is_empty());
        assert_eq!(out.output().results(), vec![(paths[0].clone(), Outcome::Ok, String::new(), "u".into())]);
        assert_eq!(saved(&dir), paths[1..], "not sent twice");
        // The next start sends the others, once each.
        let (host, out) = testing::capture();
        let mut q = CallQueue::start(host, quick(&dir), |_| Attempt::Done { url: String::new() });
        within_5_s("sent", || q.is_empty());
        q.shutdown(Duration::from_secs(1));
        assert_eq!(out.output().results().into_iter().map(|r| r.0).collect::<Vec<_>>(), paths[1..]);
        assert!(!dir.join("queue.jsonl").exists());
    }

    /// One that ends to be retried stays saved; with the file taken by another queue meanwhile, a late
    /// end leaves that alone.
    #[test]
    fn a_late_retry_stays_saved() {
        let dir = testing::temp_dir("queue");
        let (q, out, end, paths) = stopped_mid_try(&dir, quick(&dir));
        let ended = |q: &CallQueue| Arc::strong_count(&q.shared) == 1;
        end.send(Attempt::Retry("down".into())).unwrap();
        within_5_s("the worker ends", || ended(&q));
        assert_eq!((saved(&dir), out.output().results().len()), (paths, 0));
        let dir = testing::temp_dir("queue");
        let (q, out, end, _) = stopped_mid_try(&dir, quick(&dir));
        std::fs::remove_file(dir.join("queue.jsonl")).unwrap();
        end.send(Attempt::Done { url: String::new() }).unwrap();
        within_5_s("the worker ends", || ended(&q));
        assert!(!dir.join("queue.jsonl").exists() && out.output().results().is_empty(), "not written back: they'd be sent again");
    }

    /// With nowhere to save them they all fail, the one being tried too, and each is reported once.
    #[test]
    fn with_nowhere_to_save_them_each_fails_once() {
        let dir = testing::temp_dir("queue");
        let (q, out, end, paths) = stopped_mid_try(&dir, QueueOptions { save_to: None, ..quick(&dir) });
        end.send(Attempt::Done { url: String::new() }).unwrap();
        within_5_s("the worker ends", || Arc::strong_count(&q.shared) == 1);
        let results = out.output().results();
        assert_eq!(results.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), paths);
        assert!(results.iter().all(|r| r.1 == Outcome::Failed));
    }

    /// A saved file is deleted once its calls are queued: one that can't be read is put aside, and a
    /// line of one that's no call loses only itself.
    #[test]
    fn saved_calls_are_not_deleted_unread() {
        let dir = testing::temp_dir("queue");
        let file = dir.join("queue.jsonl");
        // (A folder in its place stands for a file that can't be read.)
        std::fs::create_dir_all(&file).unwrap();
        let (host, _) = testing::capture();
        let mut q = CallQueue::start(host, quick(&dir), |_| Attempt::Done { url: String::new() });
        q.shutdown(Duration::from_secs(1));
        assert!(!file.exists() && dir.join("queue.jsonl.unread").exists());
        let call = |tg| serde_json::to_string(&testing::call(&dir, "sys1", tg)).unwrap();
        std::fs::write(&file, [call(1).as_bytes(), b"\n\xff\xfe\n", call(2).as_bytes()].concat()).unwrap();
        assert_eq!(saved(&dir).len(), 2);
    }

    /// Two places: one that hangs and is down doesn't hold up the other,
    /// and each has its own endpoint status.
    #[test]
    fn a_lane_that_is_down_holds_up_no_other() {
        let dir = testing::temp_dir("queue");
        let (host, out) = testing::capture();
        let opts = QueueOptions { endpoint: Some("Example".into()), retry_after: vec![Duration::from_secs(3600)], ..quick(&dir) };
        let mut q = CallQueue::start_by(
            host,
            opts,
            |c| if c.call.short_name == "down" { "down.example".into() } else { "up.example".into() },
            |c| {
                if c.call.short_name == "down" {
                    std::thread::sleep(Duration::from_millis(300));
                    Attempt::Retry("timed out".into())
                } else {
                    Attempt::Done { url: String::new() }
                }
            },
        );
        let _ = q.push(testing::call(&dir, "down", 1));
        std::thread::sleep(Duration::from_millis(20));
        let up = testing::call(&dir, "up", 2);
        let _ = q.push(up.clone());
        let t0 = Instant::now();
        while out.output().results().is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(t0.elapsed() < Duration::from_millis(250), "the up lane waited on the down one");
        assert_eq!(out.output().results(), vec![(up.path, Outcome::Ok, String::new(), String::new())]);
        // The down lane's try ends; it waits to retry, and says where.
        while q.len() > 1 || out.output().status().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(out.output().status(), Some((State::Warning, "1 call waiting to retry: down.example: timed out".into())));
        let m = q.shared.inner.lock().unwrap().metrics(&q.opts);
        let ends: Vec<(&str, EndpointState)> = m.endpoints.iter().map(|e| (e.name.as_str(), e.state)).collect();
        assert_eq!(ends, [("Example at down.example", EndpointState::Degraded), ("Example at up.example", EndpointState::Up)]);
        assert_eq!((m.queued, m.retrying), (Some(1), Some(1)));
        q.shutdown(Duration::from_secs(1));
        // Saved, and put back in its lane next time.
        let (host, out) = testing::capture();
        let mut q = CallQueue::start_by(host, quick(&dir), |c| c.call.short_name.clone(), |_| Attempt::Done { url: String::new() });
        assert_eq!(q.shared.inner.lock().unwrap().lanes.keys().collect::<Vec<_>>(), ["down"]);
        let t0 = Instant::now();
        while !q.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        q.shutdown(Duration::from_secs(1));
        assert_eq!(out.output().results()[0].1, Outcome::Ok);
    }
}
