//! Rendrix JavaScript runtime: an engine-neutral host interface, a QuickJS backend, the DOM and
//! Web API prelude, and the event-loop glue the platform layer drives.

pub mod desktop;
pub mod engine_trait;
pub mod host;
#[cfg(not(target_arch = "wasm32"))]
mod lifetime;
pub mod media;
pub mod video_pipeline;
#[cfg(not(target_arch = "wasm32"))]
pub mod quickjs;
#[cfg(not(target_arch = "wasm32"))]
mod socket;
pub mod runtime;
pub mod scene3d;
pub mod sourcemap;
#[cfg(not(target_arch = "wasm32"))]
pub mod store;
pub mod canvas_ops;
#[cfg(not(target_arch = "wasm32"))]
pub mod webgpu;

pub use engine_trait::{Host, JsEngine, JsError, Val};
pub use host::{DomHost, Permissions, SocketBackend, StorageBackend, WindowCommand, WindowOpenRequest};
pub use media::{MediaClock, MediaOutput};
pub use runtime::{JsRuntime, TickInfo, WorkerEvent, WorkerRegistry, WORKER_MAX_PER_TICK};

#[cfg(test)]
mod tests;
