//! QuickJS backend for [`JsEngine`]. This is the only file that names `rquickjs`.

use crate::engine_trait::{Host, JsEngine, JsError, Val};
pub use crate::engine_trait::resolve_module;
use rquickjs::function::{Args, Rest};
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{Array, Ctx, Error, Exception, Function, Module, Result as QResult, Runtime, Type, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub type ModuleMap = Rc<RefCell<HashMap<String, String>>>;

struct MapResolver(ModuleMap);
struct MapLoader(ModuleMap);

impl Resolver for MapResolver {
    fn resolve<'js>(&mut self, _ctx: &Ctx<'js>, base: &str, name: &str, _attrs: Option<ImportAttributes<'js>>) -> QResult<String> {
        resolve_module(&self.0.borrow(), base, name).ok_or_else(|| Error::new_resolving(base, name))
    }
}

impl Loader for MapLoader {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, _attrs: Option<ImportAttributes<'js>>) -> QResult<Module<'js, Declared>> {
        let src = self.0.borrow().get(name).cloned().ok_or_else(|| Error::new_loading(name))?;
        Module::declare(ctx.clone(), name, src)
    }
}

pub struct QuickJsEngine {
    #[cfg(feature = "native-modules")]
    native: RefCell<Vec<(String, rendrix_native_host::Diagnostics)>>,
    rt: Runtime,
    ctx: rquickjs::Context,
    modules: ModuleMap,
    rejections: Rc<RefCell<Vec<String>>>,
    /// Wall-clock deadline armed around task execution (`None` = no deadline). Checked by the
    /// interrupt handler QuickJS polls from its opcode loop, so tight loops are preempted too.
    deadline: Rc<RefCell<Option<Instant>>>,
    /// Set by the interrupt handler when it fires; used to recognise the resulting error.
    interrupted: Rc<RefCell<bool>>,
}

fn to_val(v: &Value<'_>) -> Val {
    match v.type_of() {
        Type::Undefined | Type::Uninitialized => Val::Undefined,
        Type::Null => Val::Null,
        Type::Bool => Val::Bool(v.as_bool().unwrap_or(false)),
        Type::Int => Val::Num(v.as_int().unwrap_or(0) as f64),
        Type::Float => Val::Num(v.as_float().unwrap_or(0.0)),
        Type::String => Val::Str(v.as_string().and_then(|s| s.to_string().ok()).unwrap_or_default()),
        Type::Array => match v.as_array() {
            Some(a) => Val::List((0..a.len()).map(|i| a.get::<Value>(i).map(|x| to_val(&x)).unwrap_or(Val::Undefined)).collect()),
            None => Val::Undefined,
        },
        _ => bytes_of(v).map_or(Val::Undefined, Val::Bytes),
    }
}

/// Contents of an `ArrayBuffer` or `Uint8Array`; detached ones read as empty.
fn bytes_of(v: &Value<'_>) -> Option<Vec<u8>> {
    let o = v.as_object()?;
    let raw = match o.as_typed_array::<u8>() {
        Some(a) => a.as_raw(),
        None => o.as_array_buffer()?.as_raw(),
    };
    // SAFETY: the pointer covers the live view, and no script runs while it is copied.
    Some(raw.map_or(Vec::new(), |p| unsafe { p.as_ref() }.to_vec()))
}

fn from_val<'js>(ctx: &Ctx<'js>, v: &Val) -> QResult<Value<'js>> {
    Ok(match v {
        Val::Undefined => Value::new_undefined(ctx.clone()),
        Val::Null => Value::new_null(ctx.clone()),
        Val::Bool(b) => Value::new_bool(ctx.clone(), *b),
        Val::Num(n) => Value::new_number(ctx.clone(), *n),
        Val::Str(s) => rquickjs::String::from_str(ctx.clone(), s)?.into_value(),
        Val::List(items) => {
            let arr = Array::new(ctx.clone())?;
            for (i, x) in items.iter().enumerate() {
                arr.set(i, from_val(ctx, x)?)?;
            }
            arr.into_value()
        }
        Val::Bytes(b) => rquickjs::ArrayBuffer::new_copy(ctx.clone(), b)?.into_value(),
    })
}

fn describe_exception<'js>(ctx: &Ctx<'js>, err: Error) -> JsError {
    match err {
        Error::Exception => {
            let v = ctx.catch();
            if let Some(ex) = v.as_exception() {
                JsError { message: ex.message().unwrap_or_else(|| "Error".into()), stack: ex.stack() }
            } else if let Some(s) = v.as_string() {
                JsError { message: s.to_string().unwrap_or_default(), stack: None }
            } else {
                JsError { message: format!("uncaught exception: {:?}", v.type_of()), stack: None }
            }
        }
        other => JsError { message: other.to_string(), stack: None },
    }
}

fn install_native<'js>(ctx: &Ctx<'js>, host: Rc<RefCell<dyn Host>>) -> QResult<()> {
    let f = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> QResult<Value<'js>> {
        let mut it = args.0.iter();
        let op = it.next().and_then(|v| v.as_string()).and_then(|s| s.to_string().ok()).unwrap_or_default();
        let vals: Vec<Val> = it.map(to_val).collect();
        let result = host.borrow_mut().call(&op, &vals);
        match result {
            Ok(v) => from_val(&ctx, &v),
            Err(msg) => Err(Exception::throw_message(&ctx, &msg)),
        }
    })?;
    ctx.globals().set("__native", f)?;
    Ok(())
}

impl QuickJsEngine {
    #[cfg(feature = "native-modules")]
    pub fn install_module(&self, module: &rendrix_native_host::Registration) -> Result<(), JsError> {
        let diagnostics = self.ctx.with(|ctx| module.install(&ctx)).map_err(|message| JsError { message, stack: None })?;
        self.native.borrow_mut().push((module.version.clone(), diagnostics));
        Ok(())
    }

    pub fn new(host: Rc<RefCell<dyn Host>>) -> Result<QuickJsEngine, JsError> {
        Self::with_cancellation(host, None)
    }

    pub(crate) fn with_cancellation(
        host: Rc<RefCell<dyn Host>>,
        cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<QuickJsEngine, JsError> {
        let rt = Runtime::new().map_err(|e| JsError { message: e.to_string(), stack: None })?;
        rt.set_memory_limit(1024 * 1024 * 1024);
        rt.set_max_stack_size(2 * 1024 * 1024);
        let modules: ModuleMap = Rc::new(RefCell::new(HashMap::new()));
        rt.set_loader(MapResolver(modules.clone()), MapLoader(modules.clone()));
        let deadline: Rc<RefCell<Option<Instant>>> = Rc::new(RefCell::new(None));
        let interrupted: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
        {
            let deadline = deadline.clone();
            let interrupted = interrupted.clone();
            rt.set_interrupt_handler(Some(Box::new(move || {
                if cancel.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                    return true;
                }
                let expired = match *deadline.borrow() {
                    Some(t) => Instant::now() >= t,
                    None => false,
                };
                if expired {
                    *interrupted.borrow_mut() = true;
                }
                expired
            })));
        }
        let rejections: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let r = rejections.clone();
            rt.set_host_promise_rejection_tracker(Some(Box::new(move |ctx, _promise, reason, handled| {
                if handled {
                    return;
                }
                let text = if let Some(ex) = reason.as_exception() {
                    format!("{}\n{}", ex.message().unwrap_or_default(), ex.stack().unwrap_or_default())
                } else if let Some(s) = reason.as_string() {
                    s.to_string().unwrap_or_default()
                } else {
                    let _ = ctx;
                    format!("{:?}", reason.type_of())
                };
                r.borrow_mut().push(text);
            })));
        }
        let ctx = rquickjs::Context::full(&rt).map_err(|e| JsError { message: e.to_string(), stack: None })?;
        ctx.with(|ctx| install_native(&ctx, host).map_err(|e| describe_exception(&ctx, e)))?;
        Ok(QuickJsEngine {
            #[cfg(feature = "native-modules")]
            native: RefCell::default(),
            rt, ctx, modules, rejections, deadline, interrupted })
    }

    /// If the interrupt handler fired while this error was produced, the script was preempted by
    /// an armed execution deadline: rewrite the engine-internal message into a runaway-script
    /// timeout. Always clears the flag so one interrupt cannot taint later errors.
    fn timeout_if_interrupted(&self, err: JsError) -> JsError {
        if std::mem::replace(&mut *self.interrupted.borrow_mut(), false) {
            JsError { message: format!("runaway script interrupted (execution budget exceeded): {}", err.message), stack: None }
        } else {
            err
        }
    }

}

impl JsEngine for QuickJsEngine {
    fn name(&self) -> &'static str {
        "quickjs"
    }

    fn add_module(&mut self, name: &str, source: String) {
        self.modules.borrow_mut().insert(name.to_string(), source);
    }

    fn eval_script(&mut self, name: &str, source: &str) -> Result<(), JsError> {
        self.ctx.with(|ctx| {
            let mut opts = rquickjs::context::EvalOptions::default();
            opts.global = true;
            opts.strict = false;
            ctx.eval_with_options::<(), _>(source.as_bytes().to_vec(), opts).map_err(|e| {
                let mut err = describe_exception(&ctx, e);
                err.message = format!("{name}: {}", err.message);
                self.timeout_if_interrupted(err)
            })
        })
    }

    fn eval_module(&mut self, name: &str) -> Result<(), JsError> {
        let src = self.modules.borrow().get(name).cloned().ok_or_else(|| JsError { message: format!("module '{name}' not found"), stack: None })?;
        self.ctx.with(|ctx| {
            let promise = Module::evaluate(ctx.clone(), name, src).map_err(|e| self.timeout_if_interrupted(describe_exception(&ctx, e)))?;
            match promise.finish::<()>() {
                Ok(()) => Ok(()),
                // Top-level await on something that needs the event loop: not an error.
                Err(Error::WouldBlock) => Ok(()),
                Err(e) => Err(self.timeout_if_interrupted(describe_exception(&ctx, e))),
            }
        })
    }

    fn call_global(&mut self, func: &str, args: Vec<Val>) -> Result<Val, JsError> {
        self.ctx.with(|ctx| {
            let f: Function = ctx.globals().get(func).map_err(|e| describe_exception(&ctx, e))?;
            let mut a = Args::new(ctx.clone(), args.len());
            for v in &args {
                let jv = from_val(&ctx, v).map_err(|e| describe_exception(&ctx, e))?;
                a.push_arg(jv).map_err(|e| describe_exception(&ctx, e))?;
            }
            let out: Value = f.call_arg(a).map_err(|e| self.timeout_if_interrupted(describe_exception(&ctx, e)))?;
            Ok(to_val(&out))
        })
    }

    fn run_jobs(&mut self) -> Result<(), JsError> {
        loop {
            match self.rt.execute_pending_job() {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(_) => {
                    return self.ctx.with(|ctx| Err(self.timeout_if_interrupted(describe_exception(&ctx, Error::Exception))));
                }
            }
        }
    }

    #[cfg(feature = "native-modules")]
    fn native_diagnostics(&self) -> Vec<serde_json::Value> {
        self.native.borrow().iter().filter_map(|(version, trace)| {
            let mut data = trace.snapshot()?;
            data["version"] = version.clone().into();
            Some(data)
        }).collect()
    }

    fn memory_usage(&self) -> usize {
        self.rt.memory_usage().memory_used_size as usize
    }

    fn memory_stats_json(&self) -> String {
        let m = self.rt.memory_usage();
        serde_json::json!({
            "mallocSize": m.malloc_size,
            "mallocLimit": m.malloc_limit,
            "memoryUsedSize": m.memory_used_size,
            "mallocCount": m.malloc_count,
            "memoryUsedCount": m.memory_used_count,
            "atomCount": m.atom_count,
            "atomSize": m.atom_size,
            "strCount": m.str_count,
            "strSize": m.str_size,
            "objCount": m.obj_count,
            "objSize": m.obj_size,
            "propCount": m.prop_count,
            "propSize": m.prop_size,
            "shapeCount": m.shape_count,
            "shapeSize": m.shape_size,
            "jsFuncCount": m.js_func_count,
            "jsFuncSize": m.js_func_size,
            "cFuncCount": m.c_func_count,
            "arrayCount": m.array_count,
            "binaryObjectCount": m.binary_object_count,
            "binaryObjectSize": m.binary_object_size,
        })
        .to_string()
    }

    fn set_memory_limit(&mut self, bytes: usize) {
        self.rt.set_memory_limit(bytes);
    }

    fn set_gc_threshold(&mut self, bytes: usize) {
        self.rt.set_gc_threshold(bytes);
    }

    fn collect_garbage(&mut self) {
        self.rt.run_gc();
    }

    fn take_rejections(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.rejections.borrow_mut())
    }

    fn set_execution_deadline(&mut self, after: Option<Duration>) {
        *self.interrupted.borrow_mut() = false;
        *self.deadline.borrow_mut() = after.map(|d| Instant::now() + d);
    }

    fn clear_execution_deadline(&mut self) {
        *self.interrupted.borrow_mut() = false;
        *self.deadline.borrow_mut() = None;
    }
}
