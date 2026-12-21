use rendrix_runtime::{session::MemoryClipboard, AppBundle, Session};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
    time::Instant,
};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
#[global_allocator]
static ALLOC: Counting = Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Relaxed);
        unsafe {
            System.dealloc(p, l);
        }
    }
}

fn session() -> Session {
    let mut b = AppBundle::from_json(
        r#"{"format":"rendrix-app/1","name":"isolation","html":"","width":400,"height":300}"#,
    )
    .unwrap();
    b.html = "<div id=d></div><canvas width=128 height=128 id=c></canvas>".into();
    Session::new_in_memory(&b, Box::new(MemoryClipboard::default()), (400., 300., 1.)).unwrap()
}
fn cycle() -> [i64; 5] {
    let before = LIVE.load(Relaxed);
    let start = Instant::now();
    let mut s = session();
    let create = start.elapsed();
    s.js.run_script("setup", "globalThis.d=document.getElementById('d'); const ctx=document.getElementById('c').getContext('2d'); ctx.fillRect(0,0,128,128); globalThis.p=new Path2D(); p.rect(0,0,2,2)").unwrap();
    let start = Instant::now();
    s.js.run_script(
        "mutation",
        "for(let i=0;i<1000;i++)d.setAttribute('data-v',String(i))",
    )
    .unwrap();
    let mutate = start.elapsed();
    let live = LIVE.load(Relaxed) - before;
    let start = Instant::now();
    drop(s);
    [
        create.as_micros() as i64,
        start.elapsed().as_micros() as i64,
        mutate.as_nanos() as i64 / 1000,
        live as i64,
        (LIVE.load(Relaxed) - before) as i64,
    ]
}
fn main() {
    for _ in 0..5 {
        cycle();
    }
    let mut runs = [[0; 5]; 50];
    for run in &mut runs {
        *run = cycle();
    }
    let retained: i64 = runs.iter().map(|r| r[4]).sum();
    let medians: [i64; 4] = std::array::from_fn(|i| {
        runs.sort_unstable_by_key(|r| r[i]);
        runs[25][i]
    });
    println!("median [create us, drop us, mutation ns, live Rust bytes] {medians:?}, net Rust bytes after 50 drops {retained}");
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..10 {
                    cycle();
                }
            });
        }
    });
    println!("4 threads x 10 cycles {:?}", start.elapsed());
}
