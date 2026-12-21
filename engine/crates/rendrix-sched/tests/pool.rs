use rendrix_sched::{Pool, Priority, Tasks, MAX_QUEUED};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::mpsc::channel;
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

fn leak(workers: usize) -> &'static Pool {
    Box::leak(Box::new(Pool::new(workers)))
}

fn eventually(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn every_index_runs_once_for_any_shape() {
    for workers in [0, 1, 3, 7] {
        let p = Pool::new(workers);
        for len in [0, 1, 2, 63, 64, 65, 1000] {
            for grain in [0, 1, 7, 64, 5000] {
                let seen: Vec<AtomicUsize> = (0..len).map(|_| AtomicUsize::new(0)).collect();
                p.run(len, grain, workers + 1, |r| r.for_each(|i| { seen[i].fetch_add(1, Relaxed); }));
                assert!(seen.iter().all(|s| s.load(Relaxed) == 1), "workers {workers} len {len} grain {grain}");
            }
        }
    }
}

#[test]
fn map_keeps_index_order() {
    let p = Pool::new(4);
    for _ in 0..200 {
        assert_eq!(p.map(100, 3, 5, |i| i * 2), (0..100).map(|i| i * 2).collect::<Vec<_>>());
    }
}

#[test]
fn one_thread_starts_no_workers() {
    let p = Pool::new(4);
    let me = std::thread::current().id();
    p.run(1000, 1, 1, |_| assert_eq!(std::thread::current().id(), me));
    // A single piece is not worth a wakeup either.
    p.run(10, 10, 5, |_| assert_eq!(std::thread::current().id(), me));
    assert_eq!(p.stats().workers, 0);
}

#[test]
fn threads_are_limited_and_shared() {
    let p = Pool::new(6);
    let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    p.run(64, 1, 3, |_| {
        most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
        std::thread::sleep(Duration::from_millis(1));
        now.fetch_sub(1, SeqCst);
    });
    let most = most.into_inner();
    assert!((2..=3).contains(&most), "ran on {most} threads");
}

#[test]
fn loops_nest() {
    let p = Pool::new(3);
    let n = AtomicUsize::new(0);
    p.run(8, 1, 4, |_| p.run(8, 1, 4, |r| { n.fetch_add(r.len(), Relaxed); }));
    assert_eq!(n.into_inner(), 64);
}

#[test]
fn borrowed_data_is_released_before_return() {
    let p = Pool::new(4);
    for _ in 0..2000 {
        let mut v = vec![0u32; 32];
        let cells: Vec<Mutex<&mut u32>> = v.iter_mut().map(Mutex::new).collect();
        p.run(32, 1, 5, |r| r.for_each(|i| **cells[i].lock().unwrap() += 1));
        drop(cells);
        assert_eq!(v, [1; 32]);
    }
}

#[test]
fn a_panic_reaches_the_caller_and_the_pool_survives() {
    let p = Pool::new(3);
    for bad in 0..32 {
        let r = catch_unwind(AssertUnwindSafe(|| p.run(32, 1, 4, |r| assert_ne!(r.start, bad, "piece failed"))));
        assert!(r.is_err());
    }
    assert_eq!(p.map(50, 1, 4, |i| i).len(), 50);
}

#[test]
fn a_busy_pool_does_not_hold_back_frame_work() {
    let p = leak(2);
    let tasks = Tasks::new(p);
    let (gate, held) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    for _ in 0..4 {
        let (gate, held) = (gate.clone(), held.clone());
        assert!(tasks
            .spawn(Priority::Idle, move |_| {
                held.fetch_add(1, SeqCst);
                while !gate.load(SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
            .is_ok());
    }
    eventually("a background job starts", || held.load(SeqCst) > 0);
    let n = AtomicUsize::new(0);
    p.run(100, 1, 3, |r| { n.fetch_add(r.len(), Relaxed); });
    assert_eq!(n.into_inner(), 100);
    // Background work leaves one of two workers alone.
    assert_eq!(held.load(SeqCst), 1);
    gate.store(true, SeqCst);
    eventually("the rest runs", || held.load(SeqCst) == 4);
}

#[test]
fn visible_jobs_run_before_idle_ones() {
    let p = leak(1);
    let tasks = Tasks::new(p);
    let start = Arc::new(Barrier::new(2));
    let b = start.clone();
    assert!(tasks.spawn(Priority::Visible, move |_| { b.wait(); }).is_ok());
    let (tx, rx) = channel();
    for (i, pr) in [Priority::Idle, Priority::Idle, Priority::Visible, Priority::Visible].into_iter().enumerate() {
        let tx = tx.clone();
        assert!(tasks.spawn(pr, move |_| tx.send(i).unwrap()).is_ok());
    }
    drop(tx);
    start.wait();
    assert_eq!(rx.iter().collect::<Vec<_>>(), [2, 3, 0, 1]);
}

#[test]
fn owners_take_turns() {
    let p = leak(1);
    let (a, b) = (Tasks::new(p), Tasks::new(p));
    let start = Arc::new(Barrier::new(2));
    let s = start.clone();
    assert!(a.spawn(Priority::Visible, move |_| { s.wait(); }).is_ok());
    let (tx, rx) = channel();
    for _ in 0..50 {
        let tx = tx.clone();
        assert!(a.spawn(Priority::Visible, move |_| tx.send('a').unwrap()).is_ok());
    }
    assert!(b.spawn(Priority::Visible, move |_| tx.send('b').unwrap()).is_ok());
    start.wait();
    let order: Vec<char> = rx.iter().collect();
    let at = order.iter().position(|c| *c == 'b').unwrap();
    assert!(at <= 2, "the second owner waited behind {at} jobs of the first");
}

#[test]
fn a_full_queue_hands_the_job_back() {
    let p = leak(1);
    let tasks = Tasks::new(p);
    let start = Arc::new(Barrier::new(2));
    let s = start.clone();
    let ran = Arc::new(AtomicUsize::new(0));
    assert!(tasks.spawn(Priority::Visible, move |_| { s.wait(); }).is_ok());
    eventually("the first job starts", || p.stats().queued == 0);
    let job = |ran: &Arc<AtomicUsize>| {
        let ran = ran.clone();
        move |_: &rendrix_sched::Cancel| { ran.fetch_add(1, SeqCst); }
    };
    for _ in 0..MAX_QUEUED {
        assert!(tasks.spawn(Priority::Idle, job(&ran)).is_ok());
    }
    assert!(tasks.spawn(Priority::Visible, job(&ran)).is_err());
    assert_eq!(p.stats().rejected, 1);
    start.wait();
    eventually("the queue drains", || ran.load(SeqCst) == MAX_QUEUED);
    assert!(tasks.spawn(Priority::Idle, job(&ran)).is_ok());
}

#[test]
fn dropping_an_owner_cancels_its_jobs_only() {
    let p = leak(1);
    let (a, b) = (Tasks::new(p), Tasks::new(p));
    let (started, stopped) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (s, t) = (started.clone(), stopped.clone());
    assert!(a
        .spawn(Priority::Visible, move |c| {
            s.store(true, SeqCst);
            while !c.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            t.store(true, SeqCst);
        })
        .is_ok());
    let (tx, rx) = channel();
    for (o, name) in [(&a, 'a'), (&b, 'b')] {
        for _ in 0..5 {
            let tx = tx.clone();
            assert!(o.spawn(Priority::Visible, move |_| tx.send(name).unwrap()).is_ok());
        }
    }
    drop(tx);
    eventually("the long job starts", || started.load(SeqCst));
    drop(a);
    // Every sender is gone once the waiting jobs were dropped or run: nothing leaks.
    assert_eq!(rx.iter().collect::<String>(), "bbbbb");
    assert!(stopped.load(SeqCst));
    eventually("counted", || p.stats().cancelled == 6);
}

#[test]
fn a_panicking_job_does_not_take_its_worker_down() {
    let p = leak(1);
    let tasks = Tasks::new(p);
    assert!(tasks.spawn(Priority::Visible, |_| panic!("job failed")).is_ok());
    let (tx, rx) = channel();
    assert!(tasks.spawn(Priority::Visible, move |_| tx.send(1).unwrap()).is_ok());
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(1));
    eventually("counted", || p.stats().panicked == 1 && p.stats().completed == 1);
}

#[test]
fn without_workers_jobs_run_in_place() {
    let tasks = Tasks::new(leak(0));
    let ran = Arc::new(AtomicBool::new(false));
    let r = ran.clone();
    assert!(tasks.spawn(Priority::Idle, move |_| r.store(true, SeqCst)).is_ok());
    assert!(ran.load(SeqCst));
}

#[test]
fn dropping_a_pool_joins_its_threads() {
    for _ in 0..50 {
        let p = Pool::new(4);
        p.run(16, 1, 5, |_| {});
        drop(p);
    }
}

#[test]
fn many_callers_share_one_pool() {
    let p = Pool::new(3);
    std::thread::scope(|s| {
        for t in 0..8usize {
            let p = &p;
            s.spawn(move || {
                for i in 0..300 {
                    let n = 1 + (i * 7 + t) % 40;
                    assert_eq!(p.map(n, 1 + i % 3, 4, |k| k + t).iter().sum::<usize>(), (0..n).map(|k| k + t).sum());
                }
            });
        }
    });
}

#[test]
fn an_idle_pool_sleeps() {
    let p = Pool::new(4);
    p.run(64, 1, 5, |_| {});
    std::thread::sleep(Duration::from_millis(50));
    let before = p.stats().busy_nanos;
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(p.stats().busy_nanos, before);
}
