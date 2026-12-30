//! Makes freed memory go back to the system.

/// Blocks from this size on are returned as soon as they are freed.
#[cfg(target_env = "gnu")]
const RETURN_FROM_BYTES: std::ffi::c_int = 128 * 1024;

/// glibc returns large blocks at once, but raises its limit for that, up to
/// 32 MB, whenever one is freed. Decoding covers frees many, after which it
/// keeps over 100 MB. Setting the limit makes it stay.
///
/// Call it before other threads start.
pub fn return_large_blocks() {
    #[cfg(target_env = "gnu")]
    {
        const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
        unsafe extern "C" {
            safe fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
        }
        mallopt(M_MMAP_THRESHOLD, RETURN_FROM_BYTES);
    }
}
