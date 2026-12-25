//! RustClip is a Windows app. This stand-in lets the shared code and the UI build, run and be
//! tested on other systems, without touching their clipboard.

use super::Event;
use crate::clip::Content;
use anyhow::Result;

pub struct Listener;

impl Listener {
    pub fn set_hotkey(&self, _index: usize) -> bool {
        true
    }
}

pub fn start(_hotkey: usize, _on_event: impl Fn(Event) + Send + 'static) -> Result<Option<(Listener, bool)>> {
    Ok(Some((Listener, true)))
}

pub fn write_clipboard(_content: &Content, _plain: bool) -> Result<()> {
    Ok(())
}

pub fn paste_target() -> isize {
    0
}

pub fn paste_into(_target: isize) {}

pub fn we_are_in_front() -> bool {
    true
}

pub fn popup_position(_width: u32, _height: u32) -> Option<(i32, i32)> {
    None
}

pub fn bring_to_front(_window: &slint::Window) -> bool {
    true
}

pub fn starts_with_windows() -> Option<bool> {
    None
}

pub fn set_starts_with_windows(_on: bool) -> Option<bool> {
    None
}

pub fn show_error(message: &str) {
    eprintln!("{message}");
}
