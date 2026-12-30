//! Keeps OpenGL from being loaded unless it is needed.
//!
//! GPUI draws with Vulkan but always loads OpenGL as well, as a fallback. That
//! costs memory for nothing, and there is no setting for it. So the app starts
//! with OpenGL hidden. If that does not work out, it starts once more without
//! hiding it.

use std::os::unix::process::CommandExt;
use std::process::Command;

/// Lists the OpenGL drivers to use, for the system's EGL library.
const DRIVERS: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
/// Set for the second start.
const FALLBACK: &str = "CUSTOM_MUSIC_PLAYER_OPENGL";
const NONE: &str = "/dev/null";

/// # Safety
/// Must run before there are other threads, as it changes the environment.
pub unsafe fn hide_opengl() {
    let set = |name| std::env::var_os(name).is_some();
    if !set(FALLBACK) && !set(DRIVERS) {
        unsafe { std::env::set_var(DRIVERS, NONE) };
    }
}

/// Starts the app again with OpenGL, in place of this process. Returns if it
/// was not hidden or that fails.
pub fn restart_with_opengl(reason: &str) {
    if std::env::var_os(DRIVERS).is_none_or(|drivers| drivers != NONE) {
        return;
    }
    eprintln!("{reason}; starting again with OpenGL");
    let error = match std::env::current_exe() {
        Ok(app) => Command::new(app)
            .args(std::env::args_os().skip(1))
            .env_remove(DRIVERS)
            .env(FALLBACK, "1")
            .exec(),
        Err(err) => err,
    };
    eprintln!("could not start again: {error}");
}
