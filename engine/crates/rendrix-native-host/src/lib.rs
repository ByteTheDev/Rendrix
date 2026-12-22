//! Trusted native modules. Only the embedding executable can supply entry points.
use abi::*;
pub use rendrix_native_abi as abi;
use rquickjs::{Array, ArrayBuffer, Ctx, Exception, Function, IntoJs};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Instant,
};
const LIMIT: usize = 32 << 20;
type Packet = (u32, Vec<u8>);
struct Sink<'a> {
    handles: &'a std::sync::atomic::AtomicIsize,
    result: Option<Packet>,
    events: Option<&'a mpsc::SyncSender<Vec<u8>>>,
    stop: &'a AtomicBool,
}
unsafe extern "C" fn cancelled(user: *mut c_void) -> u32 {
    (*(user as *const Sink)).stop.load(Ordering::Relaxed) as u32
}
unsafe extern "C" fn emit(user: *mut c_void, kind: u32, data: Slice) {
    let sink = &mut *(user as *mut Sink);
    if kind == HANDLE_OPEN || kind == HANDLE_CLOSE {
        sink.handles
            .fetch_add(if kind == HANDLE_OPEN { 1 } else { -1 }, Ordering::Relaxed);
    } else if kind == EVENT {
        if let Some(tx) = sink.events {
            if data.len <= 65536 {
                match tx.try_send(data.read().to_vec()) {
                    Ok(()) | Err(mpsc::TrySendError::Full(_)) => (),
                    Err(mpsc::TrySendError::Disconnected(_)) => {
                        sink.stop.store(true, Ordering::Relaxed)
                    }
                }
            }
        }
    } else if data.len > LIMIT || kind > ERROR || sink.result.is_some() {
        sink.result = Some(failure("invalid or oversized reply"))
    } else {
        sink.result = Some((kind, data.read().to_vec()))
    }
}
fn failure(msg: &str) -> Packet {
    (
        ERROR,
        json!({"code":"NativeError","message":msg})
            .to_string()
            .into_bytes(),
    )
}
#[derive(Clone, Copy)]
pub struct Plugin(Entry);
impl Plugin {
    /// # Safety
    /// Entry must remain loaded for process lifetime and implement the full v1 contract.
    pub unsafe fn linked(entry: Entry) -> Self {
        Self(entry)
    }
    /// # Safety
    /// Only use trusted binaries and dependencies in an administrator/developer controlled directory.
    /// The caller must prevent concurrent replacement and guarantee the ABI contract.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub unsafe fn load(path: &std::path::Path, hash: &str) -> Result<Self, String> {
        use sha2::{Digest, Sha256};
        if !path.is_absolute()
            || path.extension().and_then(|v| v.to_str()) != Some(std::env::consts::DLL_EXTENSION)
        {
            return Err("expected absolute target library path".into());
        }
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if Sha256::digest(std::fs::read(&path).map_err(|e| e.to_string())?)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            != hash
        {
            return Err("native SHA-256 mismatch".into());
        }
        #[cfg(windows)]
        let lib: libloading::Library =
            libloading::os::windows::Library::load_with_flags(&path, 0x100 | 0x800)
                .map_err(|e| e.to_string())?
                .into();
        #[cfg(not(windows))]
        let lib = libloading::Library::new(&path).map_err(|e| e.to_string())?;
        let entry = *lib
            .get::<Entry>(b"rendrix_module_v1\0")
            .map_err(|e| format!("expected rendrix_module_v1: {e}"))?;
        std::mem::forget(lib);
        Ok(Self(entry))
    }
    pub fn describe(self) -> Result<Value, String> {
        let temp = Instance {
            handles: Default::default(),
            plugin: self,
            state: std::ptr::null_mut(),
            caps: 0,
        };
        let (_, packet) = temp.invoke(DESCRIBE, 0, "", None, &AtomicBool::new(false), None);
        if packet.0 != JSON {
            return Err(String::from_utf8_lossy(&packet.1).into_owned());
        }
        let schema: Value = serde_json::from_slice(&packet.1).map_err(|e| e.to_string())?;
        if schema["abi"] != ABI || !schema["exports"].is_array() {
            return Err("expected native ABI 1 and exports array".into());
        }
        Ok(schema)
    }
}
struct Instance {
    handles: std::sync::atomic::AtomicIsize,
    plugin: Plugin,
    state: *mut c_void,
    caps: u64,
}
// Safety: the trusted ABI requires concurrent CALL and permits CLOSE on the last owner thread.
unsafe impl Send for Instance {}
unsafe impl Sync for Instance {}
impl Instance {
    fn invoke(
        &self,
        op: u32,
        index: u32,
        args: &str,
        bytes: Option<&[u8]>,
        stop: &AtomicBool,
        events: Option<&mpsc::SyncSender<Vec<u8>>>,
    ) -> (*mut c_void, Packet) {
        let mut sink = Sink {
            handles: &self.handles,
            result: None,
            events,
            stop,
        };
        let mut req = Request {
            abi: ABI,
            size: std::mem::size_of::<Request>() as u32,
            op,
            index,
            instance: self.state,
            args: Slice::of(args.as_bytes()),
            bytes: bytes.map(Slice::of).unwrap_or(Slice {
                data: std::ptr::null(),
                len: 0,
            }),
            user: (&mut sink as *mut Sink).cast(),
            emit,
            cancelled,
            capabilities: self.caps,
        };
        let status = unsafe { (self.plugin.0)(&mut req) };
        let packet = match sink.result {
            Some(p) if p.0 == ERROR || status == 0 => p,
            None if status == 0 && (op == OPEN || op == CLOSE) => (JSON, vec![]),
            _ => failure(&format!("ABI 1 operation {op} failed (status {status})")),
        };
        (req.instance, packet)
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        if !self.state.is_null() {
            let handles = self.handles.load(Ordering::Relaxed);
            if handles > 0 {
                eprintln!("[native] closing session with {handles} undisposed handles")
            }
            let (_, p) = self.invoke(CLOSE, 0, "", None, &AtomicBool::new(false), None);
            if p.0 == ERROR {
                eprintln!("native close: {}", String::from_utf8_lossy(&p.1))
            }
        }
    }
}
struct Job {
    stop: Arc<AtomicBool>,
    result: mpsc::Receiver<Packet>,
    events: mpsc::Receiver<Vec<u8>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}
#[derive(Default)]
struct Session {
    jobs: HashMap<u32, Job>,
    next: u32,
    calls: u64,
    micros: u128,
    bytes: u64,
}
fn packet<'js>(ctx: &Ctx<'js>, (kind, data): Packet) -> rquickjs::Result<rquickjs::Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    arr.set(0, kind)?;
    if kind == BYTES {
        arr.set(1, ArrayBuffer::new(ctx.clone(), data)?)?
    } else {
        arr.set(1, ctx.json_parse(data)?)?
    }
    Ok(arr.into_value())
}
pub struct Diagnostics {
    session: std::rc::Weak<RefCell<Session>>,
    module: std::sync::Weak<Instance>,
    name: String,
}
impl Diagnostics {
    pub fn snapshot(&self) -> Option<Value> {
        let state = self.session.upgrade()?;
        let s = state.try_borrow().ok()?;
        let m = self.module.upgrade()?;
        Some(
            json!({"name":self.name,"abi":ABI,"capabilities":m.caps,"activeHandles":m.handles.load(Ordering::Relaxed),"pending":s.jobs.len(),"calls":s.calls,"inputBytes":s.bytes,"syncMicros":s.micros}),
        )
    }
}
pub fn install<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    plugin: Plugin,
    caps: u64,
    expected: Value,
) -> Result<Diagnostics, String> {
    let schema = plugin.describe()?;
    if schema != expected {
        return Err(format!(
            "{name}: native interface changed, regenerate types"
        ));
    }
    if schema["exports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| !entry["async"].is_boolean())
    {
        return Err(format!("{name}: export missing an explicit async flag"));
    }
    let flags: Vec<_> = schema["exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["async"] == true)
        .collect();
    let mut module = Instance {
        handles: Default::default(),
        plugin,
        state: std::ptr::null_mut(),
        caps,
    };
    let (state, p) = module.invoke(OPEN, 0, "", None, &AtomicBool::new(false), None);
    if p.0 == ERROR || state.is_null() {
        return Err(format!(
            "{name} initialization failed: {}",
            String::from_utf8_lossy(&p.1)
        ));
    }
    module.state = state;
    let module = Arc::new(module);
    let session = Rc::new(RefCell::new(Session::default()));
    let diagnostics = Diagnostics {
        session: Rc::downgrade(&session),
        module: Arc::downgrade(&module),
        name: name.into(),
    };
    let trace = std::env::var_os("RENDRIX_NATIVE_TRACE").is_some();
    eprintln!("[native] {name} ABI 1 capabilities={caps}");
    let bridge = Bridge {
        session,
        module,
        flags,
        trace,
    };
    let f = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, op: String, id: u32, args: String, input: Option<ArrayBuffer<'js>>| {
            bridge.call(ctx, op, id, args, input)
        },
    )
    .map_err(|e| e.to_string())?;
    ctx.globals()
        .set(format!("__rdx:{name}"), f)
        .map_err(|e| e.to_string())?;
    Ok(diagnostics)
}

pub struct Registration {
    pub name: String,
    pub version: String,
    pub plugin: Plugin,
    pub caps: u64,
    pub schema: Value,
}
impl Registration {
    pub fn install(&self, ctx: &Ctx<'_>) -> Result<Diagnostics, String> {
        eprintln!("[native] initializing {} {}", self.name, self.version);
        install(ctx, &self.name, self.plugin, self.caps, self.schema.clone())
    }
}

// Bound workers across contexts as well as per session. A task ignoring
// cancellation keeps its permit until it returns, even after JS teardown.
struct Permit;
static ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
impl Permit {
    fn acquire() -> Option<Self> {
        ACTIVE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 32).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Bridge {
    session: Rc<RefCell<Session>>,
    module: Arc<Instance>,
    flags: Vec<bool>,
    trace: bool,
}
impl Bridge {
    fn call<'js>(
        &self,
        ctx: Ctx<'js>,
        op: String,
        id: u32,
        args: String,
        input: Option<ArrayBuffer<'js>>,
    ) -> rquickjs::Result<rquickjs::Value<'js>> {
        let err = |s: &str| Exception::throw_message(&ctx, s);
        let Self {
            session,
            module,
            flags,
            trace,
        } = self;
        let trace = *trace;
        let mut s = session
            .try_borrow_mut()
            .map_err(|_| err("native reentry"))?;
        match op.as_str() {
            "cancel" => {
                if let Some(job) = s.jobs.get(&id) {
                    job.stop.store(true, Ordering::Release);
                }
                return ().into_js(&ctx);
            }
            "poll" => {
                let job = s.jobs.get(&id).ok_or_else(|| err("invalid native task"))?;
                let cancelled = job.stop.load(Ordering::Acquire);
                if !cancelled {
                    // A terminal packet can race the last event. Only consume
                    // it once the worker has closed the event stream.
                    match job.events.try_recv() {
                        Ok(data) => return packet(&ctx, (EVENT, data)),
                        Err(mpsc::TryRecvError::Empty) => return ().into_js(&ctx),
                        Err(mpsc::TryRecvError::Disconnected) => {}
                    }
                }
                let result = match job.result.try_recv() {
                    Ok(_) if cancelled => failure("cancelled"),
                    Ok(p) => p,
                    Err(mpsc::TryRecvError::Empty) => return ().into_js(&ctx),
                    Err(mpsc::TryRecvError::Disconnected) => failure("native worker stopped"),
                };
                s.jobs.remove(&id);
                return packet(&ctx, result);
            }
            "call" => (),
            _ => return Err(err("unknown native operation")),
        }
        let background = *flags
            .get(id as usize)
            .ok_or_else(|| err("invalid native export"))?;
        if args.len() > LIMIT || input.as_ref().is_some_and(|b| b.len() > LIMIT) {
            return Err(err("native input limit"));
        }
        if trace {
            s.calls += 1;
            s.bytes += (args.len() + input.as_ref().map_or(0, |b| b.len())) as u64
        }
        // No JS or QuickJS calls between taking this borrow and copying/returning from the ABI.
        let bytes = match input.as_ref() {
            Some(b) => Some(unsafe { b.as_bytes() }.ok_or_else(|| err("detached buffer"))?),
            None => None,
        };
        if !background {
            let start = trace.then(Instant::now);
            let p = module
                .invoke(CALL, id, &args, bytes, &AtomicBool::new(false), None)
                .1;
            if let Some(t) = start {
                s.micros += t.elapsed().as_micros()
            }
            return packet(&ctx, p);
        }
        if s.jobs.len() >= 8 {
            return Err(err("native task queue full"));
        }
        s.next = s.next.checked_add(1).ok_or_else(|| err("task id limit"))?;
        let key = s.next;
        let bytes = bytes.map(<[u8]>::to_vec);
        let (tx, result) = mpsc::sync_channel(1);
        let (events_tx, events) = mpsc::sync_channel(8);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let m = module.clone();
        let permit = Permit::acquire().ok_or_else(|| err("native worker limit"))?;
        std::thread::Builder::new()
            .name("rendrix-native".into())
            .spawn(move || {
                let _permit = permit;
                let p = m
                    .invoke(CALL, id, &args, bytes.as_deref(), &flag, Some(&events_tx))
                    .1;
                drop(events_tx);
                // Disconnection means the owning context has already been dropped.
                drop(tx.send(p));
            })
            .map_err(|e| err(&e.to_string()))?;
        s.jobs.insert(
            key,
            Job {
                stop,
                result,
                events,
            },
        );
        key.into_js(&ctx)
    }
}
