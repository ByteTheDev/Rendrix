use rendrix_native_host::Plugin;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("Native inspection requires a desktop host");
    std::process::exit(1)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("provide a trusted library path")?;
    let hash = args.next().ok_or("provide SHA-256")?;
    let plugin = unsafe { Plugin::load(std::path::Path::new(&path), &hash.to_string_lossy())? };
    let schema = plugin.describe()?;
    if args.next().is_some_and(|a| a == "--open") {
        let rt = rquickjs::Runtime::new().map_err(|e| e.to_string())?;
        let ctx = rquickjs::Context::full(&rt).map_err(|e| e.to_string())?;
        ctx.with(|c| rendrix_native_host::install(&c, "test", plugin, 0, schema.clone()))?;
    }
    println!("{schema}");
    Ok(())
}
