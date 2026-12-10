//! Durable `localStorage`: a committed value survives a killed process, a restarted app reads it
//! back, the pre-SQLite JSON file is imported exactly once, and the quota is enforced.
//!
//! The interesting cases need a real process death, so each test spawns this test binary again
//! (`child_process_body`) with a mode in the environment. The child never unwinds: `abort()` is how
//! a crash looks, and it must not be able to lose a value `setItem` already returned for.

use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::session::{MemoryClipboard, Session};
use std::path::{Path, PathBuf};

const APP: &str = "storage-test-app";
const CHILD_MODE: &str = "RENDRIX_STORAGE_TEST_CHILD";

fn bundle() -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"storage-test-app","html":"","width":400,"height":300}"#).unwrap();
    b.html = "<html><body></body></html>".to_string();
    b.modules.insert("main.js".into(), String::new());
    b
}

fn session() -> Session {
    let mut s = Session::new(&bundle(), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).expect("session");
    s.js.host.borrow_mut().echo_console = false;
    s.frame();
    s
}

fn eval(s: &mut Session, expr: &str) -> String {
    match s.js.eval(&format!("(()=>{{ const v = ({expr}); return typeof v === 'string' ? v : JSON.stringify(v); }})()")) {
        Ok(rendrix_js::Val::Str(v)) => v,
        other => panic!("eval({expr}) -> {other:?}"),
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rendrix-storage-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn app_dir(base: &Path) -> PathBuf {
    base.join("Rendrix").join(APP)
}

/// Run this test binary again in `mode`, with `base` as `RENDRIX_STORAGE_DIR`.
fn run_child(base: &Path, mode: &str) -> std::process::Output {
    std::process::Command::new(std::env::current_exe().expect("current_exe"))
        .args(["--exact", "child_process_body", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD_MODE, mode)
        .env("RENDRIX_STORAGE_DIR", base)
        .output()
        .expect("spawn the child test process")
}

/// The values every "read" child prints: durable pairs, the session area, and the key order.
const READ_EXPR: &str = "[['answer', localStorage.getItem('answer')], ['greeting', localStorage.getItem('greeting')], ['scratch', sessionStorage.getItem('scratch')], ['fromJson', localStorage.getItem('fromJson')], ['late', localStorage.getItem('late')], ['keys', Object.keys(localStorage).sort().join(',')], ['bytes', String(rendrix.store.usage().bytes)]]";

#[test]
#[ignore = "spawned by the storage tests, which pass a mode in RENDRIX_STORAGE_TEST_CHILD"]
fn child_process_body() {
    let mode = std::env::var(CHILD_MODE).expect("child mode");
    let mut s = session();
    match mode.as_str() {
        // Commit, confirm script can read it back, then die without unwinding.
        "write-and-die" => {
            s.js.run_script(
                "t",
                "localStorage.setItem('answer', '42'); localStorage.setItem('greeting', 'hello');
                 localStorage.setItem('many', JSON.stringify(Array.from({ length: 50 }, (_, i) => i)));
                 sessionStorage.setItem('scratch', 'gone');",
            )
            .unwrap();
            assert_eq!(eval(&mut s, "localStorage.getItem('answer')"), "42");
            std::process::abort();
        }
        "read" => {
            println!("read={}", eval(&mut s, READ_EXPR));
            std::process::exit(0);
        }
        "clear" => {
            s.js.run_script("t", "localStorage.clear();").unwrap();
            assert_eq!(eval(&mut s, "localStorage.length"), "0");
            std::process::exit(0);
        }
        "quota" => {
            let name = eval(
                &mut s,
                "(() => { try { localStorage.setItem('big', 'x'.repeat(6 * 1024 * 1024)); return 'stored'; } catch (e) { return e.name; } })()",
            );
            println!("quota={name} readback={}", eval(&mut s, "localStorage.getItem('big')"));
            std::process::exit(0);
        }
        other => panic!("unknown child mode {other}"),
    }
}

fn read(base: &Path) -> String {
    let out = run_child(base, "read");
    assert!(out.status.success(), "reader failed: {}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    // libtest prints the test's name on the same line as its first `println!`.
    let line = stdout.lines().find(|l| l.contains("read=")).unwrap_or_else(|| panic!("reader printed no values: {stdout}"));
    line[line.find("read=").unwrap() + "read=".len()..].to_string()
}

#[test]
fn a_committed_value_survives_a_killed_process() {
    let dir = temp_dir("kill");
    let out = run_child(&dir, "write-and-die");
    assert!(!out.status.success(), "the writer must die mid-run, not exit cleanly: {:?}", out.status);

    // The commit is on disk: a fresh handle over the same file sees exactly the saved pairs.
    let db = rendrix_js::store::Store::open(&app_dir(&dir).join("storage.db")).expect("open the database");
    let stored = db.load().unwrap();
    assert_eq!(stored.get("answer").map(String::as_str), Some("42"));
    assert_eq!(stored.get("greeting").map(String::as_str), Some("hello"));
    let many = stored.get("many").cloned().expect("the 50-element array");
    assert!(many.starts_with("[0,1,2,") && many.ends_with(",49]"), "{many}");
    let expected_bytes = (6 + 2 + 8 + 5 + 4 + many.len()) as u64;
    drop(db);

    // A new process running the app reads them back through `localStorage`.
    let values = read(&dir);
    assert!(values.contains(r#"["answer","42"]"#), "{values}");
    assert!(values.contains(r#"["greeting","hello"]"#), "{values}");
    assert!(values.contains(r#"["keys","answer,greeting,many"]"#), "{values}");
    // `sessionStorage` is per-process, as in a browser: nothing was written for it.
    assert!(values.contains(r#"["scratch",null]"#), "{values}");
    // `rendrix.store.usage()` counts the bytes the quota is measured in (keys + values).
    assert!(values.contains(&format!(r#"["bytes","{expected_bytes}"]"#)), "{values}");

    // clear() is durable too, not just in-memory.
    let out = run_child(&dir, "clear");
    assert!(out.status.success());
    let values = read(&dir);
    assert!(values.contains(r#"["keys",""]"#), "{values}");
    assert!(values.contains(r#"["bytes","0"]"#), "{values}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_legacy_json_file_is_imported_exactly_once() {
    let dir = temp_dir("legacy");
    let app = app_dir(&dir);
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("localStorage.json"), r#"{"fromJson":"kept","n":"1"}"#).unwrap();
    let values = read(&dir);
    assert!(values.contains(r#"["fromJson","kept"]"#), "{values}");
    assert!(app.join("localStorage.json.imported").exists(), "the imported file is kept for recovery");

    // A file that appears after the one-time import does not get picked up behind the app's back.
    std::fs::write(app.join("localStorage.json"), r#"{"late":"no"}"#).unwrap();
    let values = read(&dir);
    assert!(values.contains(r#"["late",null]"#), "{values}");
    assert!(values.contains(r#"["fromJson","kept"]"#), "{values}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_quota_is_enforced_with_a_dom_exception() {
    let dir = temp_dir("quota");
    let out = run_child(&dir, "quota");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("quota=QuotaExceededError readback=null"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_corrupt_database_does_not_take_the_app_down() {
    let dir = temp_dir("corrupt");
    let app = app_dir(&dir);
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("storage.db"), b"this is not a sqlite database, not even close").unwrap();
    // The app still starts and storage still works for the life of the process; it just is not durable.
    let out = run_child(&dir, "read");
    assert!(out.status.success(), "the app must start on a corrupt store: {}", String::from_utf8_lossy(&out.stderr));
    let values = String::from_utf8_lossy(&out.stdout);
    assert!(values.contains(r#"["answer",null]"#), "{values}");
    let _ = std::fs::remove_dir_all(&dir);
}
