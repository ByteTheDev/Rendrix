use rendrix_native::{abi::*, dispatch, prelude::*};
use rendrix_native_host::{install, Plugin};
use rquickjs::{Context, Runtime};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[rendrix_export]
fn create(task: Task<'_>, n: u32) -> Result<u32, NativeError> {
    task.insert(n)
}
#[rendrix_export]
fn get(task: Task<'_>, id: u32) -> Result<u32, NativeError> {
    task.with(id, |n: &mut u32| *n)
}
#[rendrix_export]
fn dispose(task: Task<'_>, id: u32) -> Result<(), NativeError> {
    task.dispose(id)
}
#[rendrix_export]
fn echo(b: NativeBuffer) -> NativeBuffer {
    b
}
#[rendrix_export]
async fn wait(task: Task<'_>) -> bool {
    task.progress(1.into());
    let start = Instant::now();
    while !task.cancelled() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(1))
    }
    task.cancelled()
}
static CLOSED: AtomicUsize = AtomicUsize::new(0);
fn module(m: &mut Module) {
    m.export(create);
    m.export(get);
    m.export(dispose);
    m.export(echo);
    m.export(wait);
    m.lifecycle(
        || Ok(()),
        || {
            CLOSED.fetch_add(1, Ordering::SeqCst);
        },
    );
}
unsafe extern "C" fn entry(r: *mut Request) -> i32 {
    dispatch(r, module)
}
unsafe extern "C" fn broken(r: *mut Request) -> i32 {
    dispatch(r, |m| m.lifecycle(|| Err("init failure".into()), || {}))
}
fn context(rt: &Runtime) -> Context {
    let ctx = Context::full(rt).unwrap();
    let p = unsafe { Plugin::linked(entry) };
    ctx.with(|c| {
        install(&c, "test", p, 0, p.describe().unwrap()).unwrap();
        c.eval::<(), _>(
            r#"
            globalThis.f = globalThis['__rdx:test'];
            globalThis.call = (i,args,b=null) => f('call',i,JSON.stringify(args),b);
        "#,
        )
        .unwrap();
    });
    ctx
}
#[test]
fn reject_bad_version_size_and_initialization() {
    let mut r = Request {
        abi: 2,
        size: 0,
        op: DESCRIBE,
        index: 0,
        instance: std::ptr::null_mut(),
        args: Slice::of(&[]),
        bytes: Slice::of(&[]),
        user: std::ptr::null_mut(),
        emit: ignore,
        cancelled: never,
        capabilities: 0,
    };
    unsafe extern "C" fn ignore(_: *mut std::ffi::c_void, _: u32, _: Slice) {}
    unsafe extern "C" fn never(_: *mut std::ffi::c_void) -> u32 {
        0
    }
    assert_eq!(unsafe { entry(&mut r) }, -1);
    r.abi = 1;
    assert_eq!(unsafe { entry(&mut r) }, -1);
    let rt = Runtime::new().unwrap();
    let p = unsafe { Plugin::linked(broken) };
    Context::full(&rt).unwrap().with(|c| {
        assert!(install(&c, "broken", p, 0, p.describe().unwrap())
            .err()
            .unwrap()
            .contains("init failure"));
        assert!(install(&c, "changed", p, 0, serde_json::Value::Null).is_err());
    });
}
#[test]
fn lifecycle_isolation_copy_and_shutdown() {
    let rt = Runtime::new().unwrap();
    let a = context(&rt);
    let b = context(&rt);
    let check =
        |ctx: &Context, src: &str| ctx.with(|c| assert!(c.eval::<bool, _>(src).unwrap(), "{src}"));
    check(&a, "call(0,[7])[1]===1 && call(1,[1])[1]===7");
    check(
        &b,
        "call(1,[1])[0]===2 && call(0,['7'])[0]===2 && call(0,[])[0]===2",
    );
    check(&a, "call(2,[1])[0]===0 && call(2,[1])[0]===2");
    check(
        &a,
        r#"
        const registry = new FinalizationRegistry(id => call(2,[id]));
        (() => {
            const owner = {};
            owner.cycle = owner;
            registry.register(owner, call(0,[8])[1]);
        })();
        call(1,[2])[1] === 8
    "#,
    );
    rt.run_gc();
    while rt.execute_pending_job().unwrap() {}
    check(&a, "call(1,[2])[0]===2");
    check(&a,"const src=new Uint8Array([7]);const dst=new Uint8Array(call(3,[null],src.buffer)[1]);src[0]=2;dst[0]===7");
    check(&a, "call(3,[null],new ArrayBuffer(0))[1].byteLength===0");
    check(&a,"const jobs=Array.from({length:8},()=>call(4,[]));try{call(4,[]);false}catch(e){String(e).includes('queue full')}");
    check(&a, "f('cancel',jobs[0],'',null);true");
    let start = Instant::now();
    loop {
        if a.with(|c| {
            c.eval::<bool, _>("f('poll',jobs[0],'',null)?.[1]?.message==='cancelled'")
                .unwrap()
        }) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(a);
    drop(b);
    rt.run_gc();
    drop(rt);
    while CLOSED.load(Ordering::SeqCst) < 2 {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(CLOSED.load(Ordering::SeqCst), 2);
}
