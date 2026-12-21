//! The one worker pool of a Rendrix process.
//!
//! Two kinds of work share it:
//!
//! * **Frame work** ([`Pool::run`]): a data-parallel loop the calling thread needs finished before
//!   it goes on. The caller takes part, so it never waits for a worker that is busy elsewhere:
//!   with every worker occupied the loop simply runs on the caller, as it would without a pool.
//! * **Background work** ([`Tasks::spawn`]): owned jobs such as image decoding. They are bounded,
//!   prioritised, taken round-robin between owners, and cancelled when their owner is dropped.
//!
//! Workers take frame work first, and background work never occupies all of them. Threads start
//! on first use and sleep on a condition variable when there is nothing to do.

use std::any::Any;
use std::collections::VecDeque;
use std::ops::Range;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// Threads a frame uses at most, the caller included, so that the pool stays small on machines
/// with many cores. Provisional: scaling has not been measured yet.
pub const MAX_THREADS: usize = 8;

/// Background jobs one owner may have waiting. Beyond it [`Tasks::spawn`] hands the job back.
pub const MAX_QUEUED: usize = 256;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // No user code runs while a lock here is held, so a poisoned one still guards valid data.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What `RENDRIX_THREADS` asks for: threads per frame, the caller included. 1 means no worker
/// threads at all.
pub fn requested_threads() -> Option<usize> {
    static N: OnceLock<Option<usize>> = OnceLock::new();
    *N.get_or_init(|| std::env::var("RENDRIX_THREADS").ok()?.trim().parse::<usize>().ok().filter(|n| *n > 0).map(|n| n.min(64)))
}

/// Threads worth using on this machine, the caller included: the cores the process may use, up to
/// [`MAX_THREADS`], unless `RENDRIX_THREADS` says otherwise.
pub fn default_threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    // A target without threads (wasm32) reports an error here.
    *N.get_or_init(|| requested_threads().unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_THREADS)))
}

/// Threads the shared pool is made for, if it does not exist yet.
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Make the shared pool large enough for loops on `threads` threads. Only counts before its first
/// use; later, loops get the threads there are.
pub fn reserve_threads(threads: usize) {
    RESERVED.fetch_max(threads, Relaxed);
}

/// The process-wide pool. Every window and session shares it, so opening more of them does not
/// add threads.
pub fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let reserved = RESERVED.load(Relaxed);
        Pool::new(if reserved > 0 { reserved } else { default_threads() } - 1)
    })
}

/// Counters since the pool was made.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Worker threads running (0 until the first parallel job).
    pub workers: usize,
    /// Parallel loops that were offered to workers, and those a worker joined.
    pub loops: u64,
    pub loops_shared: u64,
    /// Background jobs by outcome.
    pub completed: u64,
    pub cancelled: u64,
    pub rejected: u64,
    pub panicked: u64,
    /// Background jobs waiting now, and the most that ever waited.
    pub queued: usize,
    pub queued_max: usize,
    /// Time workers spent running jobs, summed over workers.
    pub busy_nanos: u64,
    /// Time callers spent waiting for workers to finish the last pieces of a loop.
    pub wait_nanos: u64,
}

#[derive(Default)]
struct Counters {
    loops: AtomicU64,
    loops_shared: AtomicU64,
    completed: AtomicU64,
    cancelled: AtomicU64,
    rejected: AtomicU64,
    panicked: AtomicU64,
    busy_nanos: AtomicU64,
    wait_nanos: AtomicU64,
}

type Body<'a> = dyn Fn(Range<usize>) + Sync + 'a;

/// One parallel loop, shared between its caller and the workers that join it.
struct Loop {
    /// The caller's closure with its lifetime erased. Only valid between `enter` and `leave`.
    body: *const Body<'static>,
    next: AtomicUsize,
    len: usize,
    grain: usize,
    gate: Mutex<Gate>,
    idle: Condvar,
}

#[derive(Default)]
struct Gate {
    /// Workers inside the loop.
    inside: usize,
    /// How many more may join.
    room: usize,
    /// The caller is leaving: nobody may enter any more.
    closed: bool,
    panic: Option<Box<dyn Any + Send>>,
}

// SAFETY: every field but `body` is `Send + Sync` by itself. `body` points at a `Sync` closure, so
// calling it from several threads is allowed; that it is still alive when called is what `enter`
// guarantees (see `Loop::work`).
unsafe impl Send for Loop {}
// SAFETY: as above.
unsafe impl Sync for Loop {}

impl Loop {
    /// Ask to run pieces of this loop. `true` keeps the caller from returning until `leave`.
    fn enter(&self) -> bool {
        let mut g = lock(&self.gate);
        if g.closed || g.room == 0 {
            return false;
        }
        g.room -= 1;
        g.inside += 1;
        true
    }

    fn leave(&self, panic: Option<Box<dyn Any + Send>>) {
        let mut g = lock(&self.gate);
        g.inside -= 1;
        if g.panic.is_none() {
            g.panic = panic;
        }
        if g.inside == 0 {
            self.idle.notify_all();
        }
    }

    /// Take pieces until none are left. Pieces are claimed one at a time, so a thread that drew
    /// cheap ones takes more of them.
    ///
    /// # Safety
    /// The closure behind `body` must be alive for the whole call: the caller of [`Pool::run`]
    /// owns it, and a worker must be between a successful `enter` and its `leave`.
    unsafe fn work(&self) {
        // SAFETY: alive per this function's contract.
        let body = unsafe { &*self.body };
        loop {
            let start = self.next.fetch_add(self.grain, Relaxed);
            if start >= self.len {
                return;
            }
            body(start..(start + self.grain).min(self.len));
        }
    }

    fn exhausted(&self) -> bool {
        self.next.load(Relaxed) >= self.len
    }

    /// Run as a worker, if the loop still wants one.
    fn join(&self) -> bool {
        if self.exhausted() || !self.enter() {
            return false;
        }
        // SAFETY: `enter` succeeded and `leave` follows, whether or not the closure panics.
        let r = catch_unwind(AssertUnwindSafe(|| unsafe { self.work() }));
        if r.is_err() {
            // The loop's result is lost; let every thread stop early.
            self.next.store(self.len, Relaxed);
        }
        self.leave(r.err());
        true
    }
}

/// How soon a background job is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Something on screen waits for it.
    Visible,
    /// Nothing visible depends on it.
    Idle,
}

struct Job {
    run: Box<dyn FnOnce(&Cancel) + Send>,
    cancel: Cancel,
}

/// Background jobs of one owner.
struct Lane {
    owner: u64,
    jobs: [VecDeque<Job>; 2],
}

#[derive(Default)]
struct Queue {
    loops: Vec<Arc<Loop>>,
    /// Owners with waiting jobs. The front one is served next and moves to the back.
    lanes: VecDeque<Lane>,
    /// Background jobs waiting and running.
    queued: usize,
    queued_max: usize,
    running: usize,
    sleeping: usize,
    started: usize,
    stop: bool,
}

impl Queue {
    fn take_job(&mut self) -> Option<Job> {
        for p in 0..2 {
            if let Some(i) = self.lanes.iter().position(|l| !l.jobs[p].is_empty()) {
                let mut lane = self.lanes.remove(i)?;
                let job = lane.jobs[p].pop_front();
                if lane.jobs.iter().any(|j| !j.is_empty()) {
                    self.lanes.push_back(lane);
                }
                self.queued -= 1;
                return job;
            }
        }
        None
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    stats: Counters,
    workers: usize,
    /// Background jobs that may run at once: one worker stays free for frames when there are two.
    background: usize,
}

pub struct Pool {
    shared: Arc<Shared>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Pool {
    /// A pool of up to `workers` threads besides its callers. They start when first needed.
    pub fn new(workers: usize) -> Pool {
        let shared = Shared { queue: Mutex::default(), wake: Condvar::new(), stats: Counters::default(), workers, background: workers.saturating_sub(1).max(1) };
        Pool { shared: Arc::new(shared), threads: Mutex::default() }
    }

    /// Start the workers if none run yet. Returns how many there are: 0 on a target without
    /// threads, or when the system refuses to make one.
    fn start(&self) -> usize {
        if self.shared.workers == 0 {
            return 0;
        }
        let mut threads = lock(&self.threads);
        if threads.is_empty() {
            for i in 0..self.shared.workers {
                let shared = self.shared.clone();
                let Ok(t) = std::thread::Builder::new().name(format!("rendrix-worker-{i}")).spawn(move || worker(&shared)) else { break };
                threads.push(t);
            }
            lock(&self.shared.queue).started = threads.len();
        }
        threads.len()
    }

    /// Call `body` with ranges covering `0..len` exactly once, on up to `threads` threads
    /// including this one, and return when all of them are done. Ranges hold up to `grain`
    /// indices and run in no particular order. A loop of a single piece stays on this thread.
    ///
    /// A panic in `body` ends the loop early and continues on this thread.
    pub fn run(&self, len: usize, grain: usize, threads: usize, body: impl Fn(Range<usize>) + Sync) {
        let grain = grain.max(1);
        let pieces = len.div_ceil(grain);
        let helpers = threads.saturating_sub(1).min(pieces.saturating_sub(1));
        let helpers = if helpers == 0 { 0 } else { helpers.min(self.start()) };
        if helpers == 0 {
            if len > 0 {
                body(0..len);
            }
            return;
        }
        let body: &Body<'_> = &body;
        // SAFETY: only the lifetime changes. The pointer is used by `Loop::work` alone, which runs
        // on this thread below, or on a worker between `enter` and `leave`; `Close` refuses new
        // entries and waits for those inside before this function returns or unwinds.
        let body: *const Body<'static> = unsafe { std::mem::transmute::<*const Body<'_>, *const Body<'static>>(body) };
        let job = Arc::new(Loop { body, next: AtomicUsize::new(0), len, grain, gate: Mutex::new(Gate { room: helpers, ..Gate::default() }), idle: Condvar::new() });
        self.shared.stats.loops.fetch_add(1, Relaxed);
        let wake = {
            let mut q = lock(&self.shared.queue);
            q.loops.push(job.clone());
            q.sleeping.min(helpers)
        };
        for _ in 0..wake {
            self.shared.wake.notify_one();
        }

        struct Close<'a>(&'a Loop, &'a Shared);
        impl Drop for Close<'_> {
            fn drop(&mut self) {
                lock(&self.1.queue).loops.retain(|l| !std::ptr::eq(Arc::as_ptr(l), self.0));
                // Also when unwinding: the remaining pieces have no one to use them.
                self.0.next.store(self.0.len, Relaxed);
                let mut g = lock(&self.0.gate);
                g.closed = true;
                if g.inside > 0 {
                    let t = Instant::now();
                    while g.inside > 0 {
                        g = self.0.idle.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                    self.1.stats.wait_nanos.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
                }
            }
        }
        {
            let _close = Close(&job, &self.shared);
            // SAFETY: `body` is a local of this call.
            unsafe { job.work() };
        }
        let panic = lock(&job.gate).panic.take();
        if let Some(p) = panic {
            resume_unwind(p);
        }
    }

    /// `f(i)` for every index, in index order, computed as by [`Pool::run`].
    pub fn map<T: Send>(&self, len: usize, grain: usize, threads: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
        let done: Mutex<Vec<(usize, Vec<T>)>> = Mutex::default();
        self.run(len, grain, threads, |r| {
            let start = r.start;
            let part: Vec<T> = r.map(&f).collect();
            lock(&done).push((start, part));
        });
        let mut parts = done.into_inner().unwrap_or_else(|e| e.into_inner());
        parts.sort_unstable_by_key(|p| p.0);
        parts.into_iter().flat_map(|p| p.1).collect()
    }

    pub fn stats(&self) -> Stats {
        let (workers, queued, queued_max) = {
            let q = lock(&self.shared.queue);
            (q.started, q.queued, q.queued_max)
        };
        let s = &self.shared.stats;
        Stats {
            workers,
            loops: s.loops.load(Relaxed),
            loops_shared: s.loops_shared.load(Relaxed),
            completed: s.completed.load(Relaxed),
            cancelled: s.cancelled.load(Relaxed),
            rejected: s.rejected.load(Relaxed),
            panicked: s.panicked.load(Relaxed),
            queued,
            queued_max,
            busy_nanos: s.busy_nanos.load(Relaxed),
            wait_nanos: s.wait_nanos.load(Relaxed),
        }
    }
}

impl Drop for Pool {
    /// Waiting background jobs are discarded; running ones finish first.
    fn drop(&mut self) {
        let dropped = {
            let mut q = lock(&self.shared.queue);
            q.stop = true;
            std::mem::take(&mut q.lanes)
        };
        drop(dropped);
        self.shared.wake.notify_all();
        for t in lock(&self.threads).drain(..) {
            let _ = t.join();
        }
    }
}

fn worker(s: &Shared) {
    let mut q = lock(&s.queue);
    loop {
        if q.stop {
            return;
        }
        // Frame work first, oldest first, so one session's loops cannot hold back another's.
        if let Some(l) = q.loops.iter().find(|l| !l.exhausted() && lock(&l.gate).room > 0).cloned() {
            drop(q);
            let t = Instant::now();
            if l.join() {
                s.stats.loops_shared.fetch_add(1, Relaxed);
                s.stats.busy_nanos.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
            }
            q = lock(&s.queue);
            continue;
        }
        if q.running < s.background {
            if let Some(job) = q.take_job() {
                q.running += 1;
                drop(q);
                let t = Instant::now();
                run_job(job, &s.stats);
                s.stats.busy_nanos.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
                q = lock(&s.queue);
                q.running -= 1;
                continue;
            }
        }
        q.sleeping += 1;
        q = s.wake.wait(q).unwrap_or_else(|e| e.into_inner());
        q.sleeping -= 1;
    }
}

fn run_job(job: Job, stats: &Counters) {
    if job.cancel.is_cancelled() {
        stats.cancelled.fetch_add(1, Relaxed);
        return;
    }
    let (run, cancel) = (job.run, job.cancel);
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&cancel)));
    match outcome {
        Ok(()) if cancel.is_cancelled() => &stats.cancelled,
        Ok(()) => &stats.completed,
        // The job's owner sees it as a result that never came; the worker carries on.
        Err(_) => &stats.panicked,
    }
    .fetch_add(1, Relaxed);
}

/// Whether the owner still wants a job's result. Long jobs check it between steps.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Acquire)
    }
}

/// The background jobs of one owner, usually a session. Dropping it discards the waiting ones and
/// tells the running ones to stop, so a closed window's work ends with it.
///
/// Jobs hand results back through whatever they captured, typically a channel whose receiver the
/// owner holds: a job that outlives its owner then finds nobody to deliver to.
pub struct Tasks {
    pool: &'static Pool,
    owner: u64,
    cancel: Cancel,
}

impl Default for Tasks {
    fn default() -> Self {
        Tasks::new(pool())
    }
}

impl Tasks {
    pub fn new(pool: &'static Pool) -> Tasks {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Tasks { pool, owner: NEXT.fetch_add(1, Relaxed), cancel: Cancel::default() }
    }

    /// Queue a job. Without worker threads it runs right here. When [`MAX_QUEUED`] jobs already
    /// wait it comes back unrun, to be offered again later or run by the caller.
    pub fn spawn<F: FnOnce(&Cancel) + Send + 'static>(&self, priority: Priority, f: F) -> Result<(), F> {
        let shared = &self.pool.shared;
        if self.pool.start() == 0 {
            run_job(Job { run: Box::new(f), cancel: self.cancel.clone() }, &shared.stats);
            return Ok(());
        }
        {
            let mut q = lock(&shared.queue);
            let i = match q.lanes.iter().position(|l| l.owner == self.owner) {
                Some(i) => i,
                None => {
                    q.lanes.push_back(Lane { owner: self.owner, jobs: Default::default() });
                    q.lanes.len() - 1
                }
            };
            let lane = &mut q.lanes[i];
            if lane.jobs.iter().map(VecDeque::len).sum::<usize>() >= MAX_QUEUED {
                shared.stats.rejected.fetch_add(1, Relaxed);
                return Err(f);
            }
            lane.jobs[priority as usize].push_back(Job { run: Box::new(f), cancel: self.cancel.clone() });
            q.queued += 1;
            q.queued_max = q.queued_max.max(q.queued);
        }
        shared.wake.notify_one();
        Ok(())
    }

    /// Discard waiting jobs and tell running ones to stop. Later jobs are unaffected.
    pub fn cancel_all(&mut self) {
        self.cancel.0.store(true, Release);
        self.cancel = Cancel::default();
        let shared = &self.pool.shared;
        let gone = {
            let mut q = lock(&shared.queue);
            let gone = q.lanes.iter().position(|l| l.owner == self.owner).and_then(|i| q.lanes.remove(i));
            let n = gone.as_ref().map_or(0, |l| l.jobs.iter().map(VecDeque::len).sum());
            q.queued -= n;
            shared.stats.cancelled.fetch_add(n as u64, Relaxed);
            gone
        };
        // Dropping a job runs destructors of what it captured: not under the lock.
        drop(gone);
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.cancel_all();
    }
}
