//! See include/rendrix.h for the lifetime and concurrency contract.
use std::ffi::c_void;
pub const ABI: u32 = 1;
pub const DESCRIBE: u32 = 0;
pub const OPEN: u32 = 1;
pub const CALL: u32 = 2;
pub const CLOSE: u32 = 3;
pub const JSON: u32 = 0;
pub const BYTES: u32 = 1;
pub const ERROR: u32 = 2;
pub const EVENT: u32 = 3;
pub const HANDLE_OPEN: u32 = 4;
pub const HANDLE_CLOSE: u32 = 5;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Slice {
    pub data: *const u8,
    pub len: usize,
}
impl Slice {
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
    /// # Safety
    /// Nonempty input must remain readable and immutable throughout the returned borrow.
    pub unsafe fn read(&self) -> &[u8] {
        if self.len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(self.data, self.len)
        }
    }
}
#[repr(C)]
pub struct Request {
    pub abi: u32,
    pub size: u32,
    pub op: u32,
    pub index: u32,
    pub instance: *mut c_void,
    pub args: Slice,
    pub bytes: Slice,
    pub user: *mut c_void,
    pub emit: unsafe extern "C" fn(*mut c_void, u32, Slice),
    pub cancelled: unsafe extern "C" fn(*mut c_void) -> u32,
    pub capabilities: u64,
}
pub type Entry = unsafe extern "C" fn(*mut Request) -> i32;
