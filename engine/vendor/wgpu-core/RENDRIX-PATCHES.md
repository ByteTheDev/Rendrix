# Rendrix patches to wgpu-core 25.0.2

Unmodified crates.io source except for one change, marked `RENDRIX PATCH`.

* `src/device/resource.rs`, `Device::lose`: no longer calls `release_gpu_resources`. The driver reports a loss
  from inside `poll`, `submit` or `present`, whose callers hold the snatch lock for reading, while destroying a
  buffer or texture takes it for writing. Debug builds panicked ("attempted to acquire a snatch lock
  recursively") and release builds hung forever, so an application could not move to a new device. Resources
  of a lost device are freed when the application drops them, which Rendrix does during recovery.

Drop this copy when wgpu is upgraded to a release that handles loss without that lock.
