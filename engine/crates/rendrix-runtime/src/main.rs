//! `rendrix-runtime`: run a Rendrix application.
//!
//! ```text
//! rendrix-runtime [run] <dir | app.rdxapp> [--headless] [--screenshot out.png] [--script steps.json] [--size WxH] [--scale S] [--devtools] [--devtools-port P]
//! rendrix-runtime soak <dir | app.rdxapp> [--seconds N] [--frame-ms MS] [--size WxH]  (memory soak driver)
//! rendrix-runtime pack <dir | app.rdxapp> --out app.exe [--runtime path/to/rendrix-runtime.exe]
//! rendrix-runtime                         (runs the bundle attached to this executable)
//!
//! Render outputs (headless only): `--screenshot out.png` (single PNG), `--pdf out.pdf`
//! (one-page PDF), `--frame-dir dir [--frames N] [--frame-ms MS]` (PNG sequence for /video).
//! mp4 encoding belongs to /video and is intentionally absent here.
//! ```

/// Native-only CLI: on wasm32 the app is driven by `rendrix-web`, not this binary.
#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
use rendrix_runtime::{bundle::AppBundle, headless::Headless, window};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
fn usage() -> ! {
    eprintln!(
        "usage:\n  rendrix-runtime [run] <dir | app.rdxapp> [--headless] [--screenshot out.png] [--script steps.json] [--size WxH] [--scale S] [--devtools] [--devtools-port P] [--inspect out.json]\n  rendrix-runtime [run] <dir | app.rdxapp> --headless --pdf out.pdf [--size WxH]\n  rendrix-runtime [run] <dir | app.rdxapp> --headless --frame-dir dir [--frames N] [--frame-ms MS] [--size WxH]\n  rendrix-runtime soak <dir | app.rdxapp> [--seconds N] [--frame-ms MS] [--size WxH]\n  rendrix-runtime pack <dir | app.rdxapp> --out app[.exe] [--runtime path]\n  rendrix-runtime            (run the bundle attached to this executable)"
    );
    std::process::exit(2);
}

#[cfg(not(target_arch = "wasm32"))]
struct Args {
    cmd: String,
    path: Option<PathBuf>,
    headless: bool,
    screenshot: Option<PathBuf>,
    pdf: Option<PathBuf>,
    frame_dir: Option<PathBuf>,
    frames: usize,
    frame_ms: u64,
    seconds: u64,
    script: Option<PathBuf>,
    inspect: Option<PathBuf>,
    devtools: bool,
    devtools_port: Option<u16>,
    size: Option<(u32, u32)>,
    scale: f32,
    out: Option<PathBuf>,
    runtime: Option<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse() -> Args {
    let mut it = std::env::args().skip(1).peekable();
    let mut a = Args { cmd: "run".into(), path: None, headless: false, screenshot: None, pdf: None, frame_dir: None, frames: 60, frame_ms: 50, seconds: 60, script: None, inspect: None, devtools: false, devtools_port: None, size: None, scale: 1.0, out: None, runtime: None };
    if let Some(first) = it.peek() {
        if first == "run" || first == "pack" || first == "doctor" || first == "bench" || first == "soak" {
            a.cmd = it.next().unwrap();
        }
    }
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--headless" => a.headless = true,
            "--screenshot" => a.screenshot = it.next().map(PathBuf::from),
            "--pdf" => a.pdf = it.next().map(PathBuf::from),
            "--frame-dir" => a.frame_dir = it.next().map(PathBuf::from),
            "--frames" => a.frames = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage()),
            "--seconds" => a.seconds = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage()),
            "--frame-ms" => a.frame_ms = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage()),
            "--script" => a.script = it.next().map(PathBuf::from),
            "--inspect" => a.inspect = it.next().map(PathBuf::from),
            "--devtools" => a.devtools = true,
            "--devtools-port" => {
                a.devtools_port = Some(it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage()));
            }
            other if other.starts_with("--devtools-port=") => {
                let v = other.trim_start_matches("--devtools-port=");
                a.devtools_port = Some(v.parse().unwrap_or_else(|_| usage()));
            }
            "--out" => a.out = it.next().map(PathBuf::from),
            "--runtime" => a.runtime = it.next().map(PathBuf::from),
            "--scale" => a.scale = it.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage()),
            "--size" => {
                let s = it.next().unwrap_or_else(|| usage());
                let (w, h) = s.split_once('x').unwrap_or_else(|| usage());
                a.size = Some((w.parse().unwrap_or_else(|_| usage()), h.parse().unwrap_or_else(|_| usage())));
            }
            "-h" | "--help" => usage(),
            other if other.starts_with("--") => usage(),
            other => a.path = Some(PathBuf::from(other)),
        }
    }
    a
}

#[cfg(not(target_arch = "wasm32"))]
pub fn main() {
    let args = parse();
    if let Err(e) = real_main(args) {
        eprintln!("rendrix-runtime: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn doctor() -> Result<(), String> {
    let backends = rendrix_gfx::context::default_backends();
    println!("Runtime: rendrix-runtime {}", env!("CARGO_PKG_VERSION"));
    println!("Platform: {}-{}", std::env::consts::OS, std::env::consts::ARCH);
    println!("JavaScript engine: QuickJS (ES modules, async/await, promises)");
    println!("Enabled backends: {backends:?}");
    match rendrix_gfx::GpuContext::headless() {
        Ok(ctx) => {
            let info = ctx.adapter.get_info();
            println!("Native WebGPU API: available (navigator.gpu over {:?})", info.backend);
            println!("GPU adapter: {}", ctx.adapter_name());
            println!("Graphics backend: {:?}", info.backend);
            println!("GPU device type: {:?}", info.device_type);
            let driver = match (info.driver.is_empty(), info.driver_info.is_empty()) {
                (true, true) => String::new(),
                (false, true) => info.driver.clone(),
                (true, false) => info.driver_info.clone(),
                (false, false) => format!("{} ({})", info.driver, info.driver_info),
            };
            if !driver.is_empty() {
                println!("GPU driver: {driver}");
            }
        }
        Err(e) => {
            println!("Native WebGPU API: unavailable (no GPU adapter)");
            println!("GPU adapter: no suitable adapter found ({e})");
            return Err("no GPU adapter".into());
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn real_main(args: Args) -> Result<(), String> {
    if args.cmd == "doctor" {
        return doctor();
    }
    if args.cmd == "bench" {
        // `bench graphics`; RENDRIX_BENCH picks scenarios by part of their name
        if args.path.as_ref().is_some_and(|p| p.to_str() == Some("graphics")) {
            return rendrix_runtime::bench_graphics::run(std::env::var("RENDRIX_BENCH").ok().as_deref());
        }
        let items = args.path.as_ref().and_then(|p| p.to_str()).and_then(|s| s.parse().ok()).unwrap_or(1000);
        return rendrix_runtime::bench::run(items, 30);
    }
    let bundle = AppBundle::load(args.path.as_deref())?;
    if args.cmd == "soak" {
        // Memory soak driver: run the app's frame loop (timers, rAF, style, layout, paint and
        // GPU submission) for a fixed wall-clock span, printing progress. RSS is sampled from
        // outside (`Get-Process rendrix-runtime | Select WorkingSet64` on Windows, `ps -o rss=`
        // elsewhere) — see docs/RELEASE_CHECKLIST.md for the procedure and the results log.
        let mut h = Headless::new(&bundle, args.size.unwrap_or((bundle.width, bundle.height)), args.scale)?;
        eprintln!("[rendrix] soak on {}", h.adapter);
        h.settle(Duration::from_secs(2));
        let started = std::time::Instant::now();
        let span = Duration::from_secs(args.seconds.max(1));
        let cadence = Duration::from_millis(args.frame_ms.max(1));
        let mut frames: u64 = 0;
        let mut next_report = Duration::from_secs(60);
        while started.elapsed() < span {
            let _ = h.session.frame();
            let _ = h.render_timed();
            frames += 1;
            let elapsed = started.elapsed();
            if elapsed >= next_report {
                let stats = h.session.engine.borrow().stats.clone();
                println!(
                    "[soak] {:>6.0}s frames {} ({:.1} fps) engine restyles {} layouts {} shapes {}",
                    elapsed.as_secs_f64(),
                    frames,
                    frames as f64 / elapsed.as_secs_f64(),
                    stats.restyles,
                    stats.layouts,
                    stats.shape_count
                );
                next_report += Duration::from_secs(60);
            }
            std::thread::sleep(cadence);
        }
        let elapsed = started.elapsed();
        println!("[soak] done: {} frames in {:.1}s ({:.1} fps)", frames, elapsed.as_secs_f64(), frames as f64 / elapsed.as_secs_f64());
        return Ok(());
    }
    if args.cmd == "pack" {
        let out = args.out.ok_or("pack needs --out <file>")?;
        let runtime = match args.runtime {
            Some(r) => r,
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        bundle.pack(&runtime, &out)?;
        println!("packed '{}' -> {}", bundle.name, out.display());
        return Ok(());
    }
    if args.headless || args.screenshot.is_some() || args.pdf.is_some() || args.frame_dir.is_some() || args.script.is_some() || args.inspect.is_some() {
        let size = args.size.unwrap_or((bundle.width, bundle.height));
        let mut h = Headless::new(&bundle, size, args.scale)?;
        eprintln!("[rendrix] headless on {}", h.adapter);
        h.settle(Duration::from_secs(2));
        // `--devtools` opens the overlay before any script runs, so a scripted run can pick
        // elements and screenshot the panel exactly as a developer would see it.
        if args.devtools {
            h.enable_devtools()?;
            h.settle(Duration::from_millis(400));
            eprintln!("[devtools] overlay open");
        }
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        if let Some(port) = args.devtools_port {
            let bound = h.enable_devtools_server(port)?;
            eprintln!("[devtools] listening on http://127.0.0.1:{bound} (ws://127.0.0.1:{bound}/devtools/page/1)");
        }
        if let Some(path) = &args.inspect {
            let snap = rendrix_runtime::inspector::snapshot(&h.session);
            std::fs::write(path, serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            println!("[inspect] {}", path.display());
        }
        if let Some(script) = &args.script {
            let text = std::fs::read_to_string(script).map_err(|e| format!("{}: {e}", script.display()))?;
            let steps: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", script.display()))?;
            let dir = args.screenshot.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
            let n = h.run_steps(&steps, &dir)?;
            eprintln!("[rendrix] ran {n} scripted steps");
        }
        if let Some(path) = &args.screenshot {
            h.settle(Duration::from_secs(1));
            h.screenshot().save_png(path)?;
            println!("[screenshot] {}", path.display());
        }
        if let Some(path) = &args.pdf {
            h.settle(Duration::from_secs(1));
            h.screenshot().save_pdf(path)?;
            println!("[pdf] {}", path.display());
        }
        if let Some(dir) = &args.frame_dir {
            let paths = h.save_frames(dir, args.frames, args.frame_ms)?;
            println!("[frames] {} frames → {}", paths.len(), dir.display());
        }
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        if args.devtools_port.is_some()
            && args.screenshot.is_none()
            && args.pdf.is_none()
            && args.frame_dir.is_none()
            && args.script.is_none()
        {
            h.serve_devtools();
        }
        return Ok(());
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    {
        window::run_with_devtools_port(bundle, args.devtools, args.devtools_port)
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
    {
        window::run(bundle, args.devtools)
    }
}
