use rendrix_native::prelude::*;
#[rendrix_export]
fn create(task: Task<'_>, value: f64) -> Result<u32, NativeError> {
    task.insert(value)
}
#[rendrix_export]
fn increment(task: Task<'_>, id: u32, delta: f64) -> Result<f64, NativeError> {
    task.with(id, |v: &mut f64| {
        *v += delta;
        *v
    })
}
#[rendrix_export]
fn value(task: Task<'_>, id: u32) -> Result<f64, NativeError> {
    task.with(id, |v: &mut f64| *v)
}
#[rendrix_export]
fn dispose(task: Task<'_>, id: u32) -> Result<(), NativeError> {
    task.dispose(id)
}
#[rendrix_module]
fn initialize(m: &mut Module) {
    m.export(create);
    m.export(increment);
    m.export(value);
    m.export(dispose);
    m.metadata(rendrix_native::serde_json::json!({"classes":{"Counter":{"constructor":"create","methods":["increment"],"properties":["value"],"dispose":"dispose"}}}));
}
