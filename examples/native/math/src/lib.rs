use rendrix_native::prelude::*;
#[rendrix_export]
fn add(a: f64, b: f64) -> f64 {
    a + b
}
#[rendrix_export]
fn sum(values: Vec<f64>, initial: Option<f64>) -> f64 {
    values.into_iter().sum::<f64>() + initial.unwrap_or_default()
}
#[derive(serde::Serialize, serde::Deserialize, NativeRecord)]
struct Point {
    x: f64,
    y: f64,
}
#[rendrix_export]
fn translate(point: Point, offset: Point) -> Point {
    Point {
        x: point.x + offset.x,
        y: point.y + offset.y,
    }
}
#[rendrix_export]
fn byte_sum(data: &[u8]) -> f64 {
    data.iter().map(|n| *n as f64).sum()
}
#[rendrix_export]
fn copy(data: NativeBuffer) -> NativeBuffer {
    data
}
#[rendrix_module]
fn initialize(m: &mut Module) {
    m.export(add);
    m.export(sum);
    m.export(translate);
    m.export(byte_sum);
    m.export(copy);
    m.metadata(rendrix_native::serde_json::json!({"constants":{"PI":std::f64::consts::PI},"enums":{"Sign":{"Negative":-1,"Positive":1}}}));
}
