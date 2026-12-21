//! Windows gives the main thread 1 MB of stack, an eighth of what Linux and macOS do. Layout and
//! painting recurse with the depth of the document, so a hundred nested elements could overflow
//! it. This reserves address space only; memory is used as the stack grows.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let flag = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
        println!("cargo:rustc-link-arg-bins={flag}");
    }
}
