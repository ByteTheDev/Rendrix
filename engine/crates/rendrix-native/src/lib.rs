pub use pollster;
pub use rendrix_native_abi as abi;
pub use rendrix_native_macros::*;
pub use serde_json;
pub mod prelude {
    pub use crate::{
        rendrix_export, rendrix_module, Module, NativeBuffer, NativeError, NativeRecord, Task, Wire,
    };
}
use abi::*;
use serde_json::{json, Value};
use std::{any::Any, collections::HashMap, sync::Mutex};

#[derive(Debug, serde::Serialize)]
pub struct NativeError {
    pub code: String,
    pub message: String,
}
impl From<&str> for NativeError {
    fn from(message: &str) -> Self {
        Self {
            code: "NativeError".into(),
            message: message.into(),
        }
    }
}
pub struct NativeBuffer(pub Vec<u8>);
pub enum Reply {
    Json(Value),
    Bytes(Vec<u8>),
}
pub trait Wire: Sized {
    fn ts() -> String;
    fn decode(value: Option<&Value>, bytes: &mut Option<&[u8]>) -> Result<Self, NativeError>;
    fn reply(self) -> Result<Reply, NativeError>;
}
#[macro_export]
macro_rules! native_type {
    ($t:ty,$ts:expr) => {
        impl $crate::Wire for $t {
            fn ts() -> String {
                $ts.into()
            }
            fn decode(
                value: Option<&$crate::serde_json::Value>,
                _: &mut Option<&[u8]>,
            ) -> Result<Self, $crate::NativeError> {
                $crate::serde_json::from_value(value.ok_or("missing argument")?.clone())
                    .map_err(|e| $crate::NativeError::from(e.to_string().as_str()))
            }
            fn reply(self) -> Result<$crate::Reply, $crate::NativeError> {
                $crate::serde_json::to_value(self)
                    .map($crate::Reply::Json)
                    .map_err(|e| $crate::NativeError::from(e.to_string().as_str()))
            }
        }
    };
}
native_type!(f64, "number");
native_type!(u32, "number");
native_type!(i32, "number");
native_type!(bool, "boolean");
native_type!(String, "string");
native_type!((), "void");
native_type!(Value, "unknown");
native_type!(Vec<f64>, "number[]");
impl<T: Wire> Wire for Option<T> {
    fn ts() -> String {
        format!("{} | null | undefined", T::ts())
    }
    fn decode(v: Option<&Value>, b: &mut Option<&[u8]>) -> Result<Self, NativeError> {
        if v.is_none_or(Value::is_null) {
            Ok(None)
        } else {
            T::decode(v, b).map(Some)
        }
    }
    fn reply(self) -> Result<Reply, NativeError> {
        match self {
            Some(t) => t.reply(),
            None => Ok(Reply::Json(Value::Null)),
        }
    }
}
impl Wire for NativeBuffer {
    fn ts() -> String {
        "Uint8Array".into()
    }
    fn decode(v: Option<&Value>, b: &mut Option<&[u8]>) -> Result<Self, NativeError> {
        if v != Some(&Value::Null) {
            return Err("expected a buffer".into());
        }
        Ok(Self(b.take().ok_or("missing binary data")?.to_vec()))
    }
    fn reply(self) -> Result<Reply, NativeError> {
        Ok(Reply::Bytes(self.0))
    }
}
pub trait Output {
    fn ts() -> String;
    fn encode(self) -> Result<Reply, NativeError>;
}
impl<T: Wire> Output for T {
    fn ts() -> String {
        T::ts()
    }
    fn encode(self) -> Result<Reply, NativeError> {
        self.reply()
    }
}
impl<T: Wire> Output for Result<T, NativeError> {
    fn ts() -> String {
        T::ts()
    }
    fn encode(self) -> Result<Reply, NativeError> {
        self?.reply()
    }
}
type Handler = fn(Task, &[Value], Option<&[u8]>) -> Result<Reply, NativeError>;
pub struct Export {
    schema: Value,
    handler: Handler,
}
impl Export {
    pub fn new(
        name: &str,
        args: Vec<(&str, String)>,
        result: String,
        background: bool,
        handler: Handler,
    ) -> Self {
        Self {
            schema: json!({"name":name,"args":args,"result":result,"async":background}),
            handler,
        }
    }
}
#[derive(Default)]
struct Resources {
    next: u32,
    items: HashMap<u32, Box<dyn Any + Send>>,
}
#[derive(Clone, Copy)]
pub struct Task<'a> {
    req: &'a Request,
    module: &'a Module,
}
impl Task<'_> {
    pub fn capabilities(&self) -> u64 {
        self.req.capabilities
    }
    pub fn cancelled(&self) -> bool {
        unsafe { (self.req.cancelled)(self.req.user) != 0 }
    }
    pub fn progress(&self, value: Value) {
        emit(self.req, EVENT, value.to_string().as_bytes())
    }
    pub fn insert<T: Any + Send>(&self, value: T) -> Result<u32, NativeError> {
        let mut r = self
            .module
            .resources
            .lock()
            .map_err(|_| "resource lock poisoned")?;
        if r.items.len() >= 1024 {
            return Err("resource limit".into());
        }
        r.next = r.next.checked_add(1).ok_or("handle limit")?;
        let id = r.next;
        r.items.insert(id, Box::new(value));
        emit(self.req, HANDLE_OPEN, &[]);
        Ok(id)
    }
    pub fn with<T: Any + Send, R>(
        &self,
        id: u32,
        f: impl FnOnce(&mut T) -> R,
    ) -> Result<R, NativeError> {
        let mut r = self
            .module
            .resources
            .lock()
            .map_err(|_| "resource lock poisoned")?;
        Ok(f(r
            .items
            .get_mut(&id)
            .and_then(|v| v.downcast_mut())
            .ok_or("invalid resource")?))
    }
    pub fn dispose(&self, id: u32) -> Result<(), NativeError> {
        let item = self
            .module
            .resources
            .lock()
            .map_err(|_| "resource lock poisoned")?
            .items
            .remove(&id)
            .ok_or("invalid resource")?;
        drop(item);
        emit(self.req, HANDLE_CLOSE, &[]);
        Ok(())
    }
}
#[derive(Default)]
pub struct Module {
    exports: Vec<Export>,
    resources: Mutex<Resources>,
    metadata: Value,
    open: Option<fn() -> Result<(), NativeError>>,
    close: Option<fn()>,
}
impl Module {
    pub fn export(&mut self, f: fn() -> Export) {
        self.exports.push(f())
    }
    pub fn metadata(&mut self, value: Value) {
        self.metadata = value
    }
    pub fn lifecycle(&mut self, open: fn() -> Result<(), NativeError>, close: fn()) {
        self.open = Some(open);
        self.close = Some(close)
    }
}
fn emit(req: &Request, kind: u32, data: &[u8]) {
    unsafe { (req.emit)(req.user, kind, Slice::of(data)) }
}
/// # Safety
/// The host must uphold the request, instance and callback contract in rendrix.h.
pub unsafe fn dispatch(ptr: *mut Request, init: fn(&mut Module)) -> i32 {
    if ptr.is_null() || (*ptr).abi != ABI || ((*ptr).size as usize) < std::mem::size_of::<Request>()
    {
        return -1;
    }
    let req = &mut *ptr;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<(), NativeError> {
            match req.op {
                DESCRIBE | OPEN => {
                    let mut m = Module::default();
                    init(&mut m);
                    if req.op == OPEN {
                        if let Some(open) = m.open {
                            open()?
                        }
                        req.instance = Box::into_raw(Box::new(m)).cast();
                    } else {
                        let exports: Vec<_> = m.exports.iter().map(|e| &e.schema).collect();
                        emit(
                            req,
                            JSON,
                            json!({"abi":ABI,"exports":exports,"metadata":m.metadata})
                                .to_string()
                                .as_bytes(),
                        )
                    }
                }
                CALL => {
                    let m = &*req.instance.cast::<Module>();
                    let f = m.exports.get(req.index as usize).ok_or("unknown export")?;
                    let args: Vec<Value> = serde_json::from_slice(req.args.read())
                        .map_err(|_| "expected argument array")?;
                    let bytes = (!req.bytes.data.is_null()).then(|| req.bytes.read());
                    match (f.handler)(Task { req, module: m }, &args, bytes)? {
                        Reply::Bytes(b) => emit(req, BYTES, &b),
                        Reply::Json(v) => emit(req, JSON, v.to_string().as_bytes()),
                    }
                }
                CLOSE => {
                    let m = Box::from_raw(req.instance.cast::<Module>());
                    if let Some(close) = m.close {
                        close()
                    }
                }
                _ => return Err("unsupported operation".into()),
            }
            Ok(())
        },
    ))
    .unwrap_or_else(|_| Err("native panic".into()));
    match result {
        Ok(()) => 0,
        Err(e) => {
            emit(req, ERROR, json!(e).to_string().as_bytes());
            1
        }
    }
}
