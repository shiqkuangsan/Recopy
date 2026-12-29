//! What the operating system knows about files: their type, how they look, and which
//! program opens them.
//!
//! - `system_kind(extension)`: None when the system has no opinion.
//! - `system_thumbnail(path, edge, icon)`: PNG no larger than `edge` on either side, of the
//!   file's content or, with `icon`, of its icon. Blocks for up to a few seconds.
//! - `open(path)` / `reveal(path)`: in the default program / in the file manager.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use self::windows::*;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod other;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use other::*;
