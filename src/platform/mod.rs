//! Everything that talks to the operating system.

use crate::clip::RawClip;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use self::stub::*;

pub enum Event {
    /// Something was copied.
    Copied(RawClip),
    /// The shortcut was pressed, or the app was started a second time.
    Open,
    /// The user switched to a window of another app.
    ForegroundChanged,
}

/// The shortcuts offered in the settings. The position in this list is what gets saved,
/// so only add to the end.
pub const HOTKEYS: [&str; 4] = ["Ctrl + `", "Ctrl + Shift + V", "Ctrl + Alt + V", "Alt + V"];
