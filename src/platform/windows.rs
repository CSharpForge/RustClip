use super::Event;
use crate::clip::{Content, RawClip, png_to_dib};
use anyhow::{Context, Result, anyhow, bail};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ffi::c_void, sync::mpsc, thread, time::Duration};
use windows::{
    ApplicationModel::{StartupTask, StartupTaskState},
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM,
        },
        Graphics::{
            Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            DataExchange::*,
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT},
            Threading::{CreateMutexW, GetCurrentProcessId},
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook},
            Input::KeyboardAndMouse::*,
            Shell::{DROPFILES, DragQueryFileW, HDROP, ITaskbarList, TaskbarList},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const CLASS: PCWSTR = w!("CSharpForge.RustClip.Listener");
const WM_OPEN: u32 = WM_APP + 1;
const WM_SET_HOTKEY: u32 = WM_APP + 2;
const HOTKEY_ID: i32 = 1;
/// Must match the startup task in store/AppxManifest.template.xml.
const STARTUP_TASK: &str = "RustClipStartup";

type EventHandler = Box<dyn Fn(Event)>;

thread_local! {
    /// Lives on the listener thread, where Windows calls `window_proc` and `foreground_changed`.
    static ON_EVENT: RefCell<Option<EventHandler>> = const { RefCell::new(None) };
}

fn emit(event: Event) {
    ON_EVENT.with_borrow(|on_event| {
        if let Some(on_event) = on_event {
            on_event(event);
        }
    });
}

pub struct Listener {
    window: isize,
}

impl Listener {
    /// Returns false when another app already uses that shortcut.
    pub fn set_hotkey(&self, index: usize) -> bool {
        // Shortcuts belong to the thread that registers them, so the listener does it.
        unsafe { SendMessageW(hwnd(self.window), WM_SET_HOTKEY, Some(WPARAM(index)), None).0 == 1 }
    }
}

fn hwnd(window: isize) -> HWND {
    HWND(window as *mut c_void)
}

/// Starts listening on a thread of its own. Returns `None` when RustClip is already running (that
/// copy is asked to open instead), or the listener and whether the shortcut could be registered.
pub fn start(hotkey: usize, on_event: impl Fn(Event) + Send + 'static) -> Result<Option<(Listener, bool)>> {
    unsafe {
        // Kept open until the app exits; Windows closes it then.
        let _mutex = CreateMutexW(None, false, w!("Local\\CSharpForge.RustClip"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(other) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(other), WM_OPEN, WPARAM(0), LPARAM(0));
            }
            return Ok(None);
        }
    }

    let (ready, started) = mpsc::channel();
    thread::Builder::new().name("clipboard".into()).spawn(move || {
        ON_EVENT.set(Some(Box::new(on_event)));
        match unsafe { create_listener() } {
            Ok(window) => {
                let hotkey_ok = unsafe { register_hotkey(window, hotkey) };
                let _ = ready.send(Ok((window.0 as isize, hotkey_ok)));
                unsafe {
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                        DispatchMessageW(&message);
                    }
                }
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        }
    })?;
    let (window, hotkey_ok) = started.recv().context("the clipboard listener stopped")??;
    Ok(Some((Listener { window }, hotkey_ok)))
}

unsafe fn create_listener() -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            bail!("RegisterClassW: {}", windows::core::Error::from_thread());
        }
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("RustClip"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(module.into()),
            None,
        )?;
        AddClipboardFormatListener(window)?;
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        if hook.is_invalid() {
            bail!("SetWinEventHook failed");
        }
        Ok(window)
    }
}

extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_CLIPBOARDUPDATE => {
            // A copy that can't be read (the other app holds the clipboard) is simply missed.
            if let Ok(Some(clip)) = read_clipboard(window) {
                emit(Event::Copied(clip));
            }
            LRESULT(0)
        }
        WM_HOTKEY | WM_OPEN => {
            emit(Event::Open);
            LRESULT(0)
        }
        WM_SET_HOTKEY => LRESULT(unsafe { register_hotkey(window, wparam.0) } as isize),
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

extern "system" fn foreground_changed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    emit(Event::ForegroundChanged);
}

unsafe fn register_hotkey(window: HWND, index: usize) -> bool {
    let (modifiers, key) = match index {
        1 => (MOD_CONTROL | MOD_SHIFT, VK_V),
        2 => (MOD_CONTROL | MOD_ALT, VK_V),
        3 => (MOD_ALT, VK_V),
        _ => (MOD_CONTROL, VK_OEM_3),
    };
    unsafe {
        let _ = UnregisterHotKey(Some(window), HOTKEY_ID);
        RegisterHotKey(Some(window), HOTKEY_ID, modifiers | MOD_NOREPEAT, u32::from(key.0)).is_ok()
    }
}

/// Holds the clipboard open, and closes it however the function using it ends.
struct Clipboard;

impl Clipboard {
    fn open(owner: Option<HWND>) -> Result<Clipboard> {
        // Another app may have it open for a moment.
        for _ in 0..20 {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Ok(Clipboard);
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(anyhow!("another app is using the clipboard"))
    }

    fn has(&self, format: u32) -> bool {
        unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        if !self.has(format) {
            return None;
        }
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let size = GlobalSize(memory);
            let data = GlobalLock(memory) as *const u8;
            if data.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(data, size).to_vec();
            let _ = GlobalUnlock(memory);
            Some(bytes)
        }
    }

    fn put(&self, format: u32, bytes: &[u8]) -> Result<()> {
        unsafe {
            // Once SetClipboardData succeeds, Windows owns this memory.
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
            let data = GlobalLock(memory) as *mut u8;
            if data.is_null() {
                bail!("GlobalLock failed");
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(format, Some(HANDLE(memory.0)))?;
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

fn format(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

fn utf16_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn read_clipboard(owner: HWND) -> Result<Option<RawClip>> {
    let clipboard = Clipboard::open(Some(owner))?;

    // Password managers mark what they copy with these, so it isn't kept.
    // https://learn.microsoft.com/windows/win32/dataxchg/clipboard-formats#cloud-clipboard-and-clipboard-history-formats
    let history = clipboard.bytes(format(w!("CanIncludeInClipboardHistory")));
    if clipboard.has(format(w!("ExcludeClipboardContentFromMonitorProcessing")))
        || clipboard.has(format(w!("Clipboard Viewer Ignore")))
        || history.is_some_and(|value| value.iter().take(4).all(|byte| *byte == 0))
    {
        return Ok(None);
    }

    if clipboard.has(u32::from(CF_HDROP.0)) {
        let files = unsafe {
            let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0))?.0);
            (0..DragQueryFileW(drop, u32::MAX, None))
                .map(|index| {
                    let mut path = vec![0u16; DragQueryFileW(drop, index, None) as usize + 1];
                    let length = DragQueryFileW(drop, index, Some(&mut path)) as usize;
                    String::from_utf16_lossy(&path[..length])
                })
                .collect()
        };
        return Ok(Some(RawClip::Files(files)));
    }

    if let Some(bytes) = clipboard.bytes(u32::from(CF_UNICODETEXT.0)) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        return Ok(Some(RawClip::Text {
            text: String::from_utf16_lossy(&units),
            html: clipboard.bytes(format(w!("HTML Format"))),
            rtf: clipboard.bytes(format(w!("Rich Text Format"))),
        }));
    }

    // PNG first: it keeps transparency, which a DIB usually loses.
    if let Some(png) = clipboard.bytes(format(w!("PNG"))) {
        return Ok(Some(RawClip::Png(png)));
    }
    Ok(clipboard.bytes(u32::from(CF_DIB.0)).map(RawClip::Dib))
}

pub fn write_clipboard(content: &Content, plain: bool) -> Result<()> {
    // Convert before opening, so the clipboard isn't held longer than needed.
    let dib = match content {
        Content::Image { png, .. } => Some(png_to_dib(png)?),
        _ => None,
    };
    // SetClipboardData fails after EmptyClipboard if the clipboard was opened without a window.
    let owner = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, CLASS, None) }?;
    let clipboard = Clipboard::open(Some(owner))?;
    unsafe { EmptyClipboard() }?;
    match content {
        Content::Text { text, html, rtf } => {
            if !plain {
                if let Some(html) = html {
                    clipboard.put(format(w!("HTML Format")), html)?;
                }
                if let Some(rtf) = rtf {
                    clipboard.put(format(w!("Rich Text Format")), rtf)?;
                }
            }
            clipboard.put(u32::from(CF_UNICODETEXT.0), &utf16_bytes(text))?;
        }
        Content::Files(files) => {
            // A DROPFILES header, then each path ending in a zero, then one more zero.
            let header = DROPFILES {
                pFiles: size_of::<DROPFILES>() as u32,
                fWide: true.into(),
                ..Default::default()
            };
            let mut bytes = unsafe {
                std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>())
            }
            .to_vec();
            for file in files {
                bytes.extend(utf16_bytes(file));
            }
            bytes.extend([0, 0]);
            clipboard.put(u32::from(CF_HDROP.0), &bytes)?;
        }
        Content::Image { png, .. } => {
            clipboard.put(format(w!("PNG")), png)?;
            clipboard.put(u32::from(CF_DIB.0), &dib.unwrap_or_default())?;
        }
    }
    Ok(())
}

/// The window to paste into: the one in front, unless that's RustClip or the taskbar.
pub fn paste_target() -> isize {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || is_ours(window) {
            return 0;
        }
        let mut name = [0u16; 64];
        let length = GetClassNameW(window, &mut name).max(0) as usize;
        match String::from_utf16_lossy(&name[..length]).as_str() {
            "Shell_TrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" => 0,
            _ => window.0 as isize,
        }
    }
}

fn is_ours(window: HWND) -> bool {
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        process == GetCurrentProcessId()
    }
}

pub fn we_are_in_front() -> bool {
    is_ours(unsafe { GetForegroundWindow() })
}

/// Goes back to the window the user came from and presses Ctrl+V there.
pub fn paste_into(target: isize) {
    if target == 0 {
        return;
    }
    let _ = unsafe { SetForegroundWindow(hwnd(target)) };
    thread::spawn(move || unsafe {
        for _ in 0..50 {
            if GetForegroundWindow() == hwnd(target) {
                // Shift may still be down from Shift+Enter, and would change what Ctrl+V does.
                let mut inputs: Vec<INPUT> = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                    .into_iter()
                    .filter(|key| GetAsyncKeyState(i32::from(key.0)) < 0)
                    .map(|key| key_input(key, true))
                    .collect();
                inputs.extend([
                    key_input(VK_CONTROL, false),
                    key_input(VK_V, false),
                    key_input(VK_V, true),
                    key_input(VK_CONTROL, true),
                ]);
                SendInput(&inputs, size_of::<INPUT>() as i32);
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
}

fn key_input(key: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    }
}

/// Next to the mouse pointer, but always fully on that screen.
pub fn popup_position(width: u32, height: u32) -> Option<(i32, i32)> {
    unsafe {
        let mut mouse = POINT::default();
        GetCursorPos(&mut mouse).ok()?;
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return None;
        }
        let area = info.rcWork;
        Some((
            mouse.x.min(area.right - width as i32).max(area.left),
            mouse.y.min(area.bottom - height as i32).max(area.top),
        ))
    }
}

/// Gives the popup the keyboard and keeps it off the taskbar. Returns false while the native window
/// doesn't exist yet.
pub fn bring_to_front(window: &slint::Window) -> bool {
    let handle = window.window_handle();
    let Ok(handle) = handle.window_handle() else { return false };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false };
    let window = hwnd(handle.hwnd.get());
    unsafe {
        let corners = DWMWCP_ROUND;
        // Rounded corners exist from Windows 11 on; Windows 10 refuses, which is fine.
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corners).cast(),
            size_of_val(&corners) as u32,
        );
        if let Ok(taskbar) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            && taskbar.HrInit().is_ok()
        {
            let _ = taskbar.DeleteTab(window);
        }
        let _ = SetForegroundWindow(window);
    }
    true
}

/// `None` when RustClip wasn't installed as a package, because only packages have startup tasks.
pub fn starts_with_windows() -> Option<bool> {
    startup_task(|task| Ok(is_enabled(task.State()?)))
}

/// Returns the state afterwards: Windows keeps it off if the user disabled it in Task Manager.
pub fn set_starts_with_windows(on: bool) -> Option<bool> {
    startup_task(move |task| {
        if on {
            Ok(is_enabled(task.RequestEnableAsync()?.join()?))
        } else {
            task.Disable()?;
            Ok(false)
        }
    })
}

fn is_enabled(state: StartupTaskState) -> bool {
    state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
}

fn startup_task(
    action: impl FnOnce(StartupTask) -> windows::core::Result<bool> + Send + 'static,
) -> Option<bool> {
    // On its own thread, because waiting for these calls would block the UI thread's messages.
    thread::spawn(move || StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK))?.join().and_then(action))
        .join()
        .ok()?
        .ok()
}

pub fn show_error(message: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("RustClip"), MB_OK | MB_ICONERROR) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::NewClip;

    /// One test, because every part of it uses the same system clipboard.
    #[test]
    fn copies_are_noticed_and_private_ones_are_not() {
        let (sender, events) = mpsc::channel();
        let (listener, _) = start(0, move |event| {
            if let Event::Copied(raw) = event {
                let _ = sender.send(raw);
            }
        })
        .unwrap()
        .expect("RustClip is already running");
        let next = || events.recv_timeout(Duration::from_secs(5)).expect("the copy wasn't noticed");

        let image = {
            let mut png = Vec::new();
            image::RgbaImage::from_fn(9, 4, |x, y| image::Rgba([x as u8, y as u8, 9, 255]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            NewClip::from_raw(RawClip::Png(png)).unwrap().unwrap().content
        };
        for content in [
            Content::Text { text: "héllo مرحبا 🎉\r\nline 2".into(), html: None, rtf: None },
            Content::Files(vec!["C:\\Windows\\notepad.exe".into(), "C:\\Windows".into()]),
            image,
        ] {
            write_clipboard(&content, false).unwrap();
            assert_eq!(NewClip::from_raw(next()).unwrap().unwrap().content, content);
        }

        // An image from an app that only offers a bitmap.
        let png = {
            let pixels = image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]));
            let mut png = Vec::new();
            pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            png
        };
        {
            let clipboard = Clipboard::open(Some(hwnd(listener.window))).unwrap();
            unsafe { EmptyClipboard() }.unwrap();
            clipboard.put(u32::from(CF_DIB.0), &png_to_dib(&png).unwrap()).unwrap();
        }
        assert!(matches!(next(), RawClip::Dib(_)));

        // What a password manager does.
        {
            let clipboard = Clipboard::open(Some(hwnd(listener.window))).unwrap();
            unsafe { EmptyClipboard() }.unwrap();
            clipboard.put(u32::from(CF_UNICODETEXT.0), &utf16_bytes("secret")).unwrap();
            clipboard.put(format(w!("ExcludeClipboardContentFromMonitorProcessing")), &[0]).unwrap();
        }
        assert!(events.recv_timeout(Duration::from_secs(1)).is_err());
    }
}
