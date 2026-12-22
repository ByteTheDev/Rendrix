use rendrix_native::prelude::*;
#[rendrix_export]
async fn ticks(task: Task<'_>, count: u32) -> Result<u32, NativeError> {
    for n in 0..count {
        if task.cancelled() {
            return Err("cancelled".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        task.progress(n.into());
    }
    Ok(count)
}
#[rendrix_module]
fn initialize(m: &mut Module) {
    m.export(ticks)
}
