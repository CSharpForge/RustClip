//! Connects the clipboard, the history and the windows.

use crate::{
    clip::{Kind, NewClip, RawClip, age, preview},
    platform::{self, Event},
    store::{Entry, Store},
    ui::{Popup, Row, Tray},
};
use anyhow::{Context, Result};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, Timer, VecModel};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LIST_LIMIT: usize = 200;
const SIZES: [usize; 4] = [100, 500, 1000, 5000];

type SharedStore = Arc<Mutex<Store>>;

thread_local! {
    /// The app, reachable from work that other threads send to the UI thread.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub struct App {
    pub popup: Popup,
    tray: Tray,
    store: SharedStore,
    listener: RefCell<Option<platform::Listener>>,
    thumbs: RefCell<HashMap<i64, Image>>,
    paused: Arc<AtomicBool>,
    /// The window that gets the paste.
    target: Cell<isize>,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn lock(store: &SharedStore) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn run() -> Result<()> {
    let folder = directories::ProjectDirs::from("", "CSharpForge", "RustClip")
        .context("no folder for app data")?
        .data_local_dir()
        .to_path_buf();
    std::fs::create_dir_all(&folder).with_context(|| format!("can't create {}", folder.display()))?;
    let store = Store::open(&folder.join("history.db")).context("can't open the clipboard history")?;
    let hotkey = saved_hotkey(&store);
    let first_run = store.setting("welcomed").is_none();
    let store = Arc::new(Mutex::new(store));
    let paused = Arc::new(AtomicBool::new(false));

    let copies = start_saving(store.clone());
    let is_paused = paused.clone();
    let Some((listener, hotkey_ok)) = platform::start(hotkey, move |event| match event {
        Event::Copied(_) if is_paused.load(Ordering::Relaxed) => {}
        Event::Copied(clip) => drop(copies.send(clip)),
        Event::Open => on_ui(|app| app.open()),
        Event::ForegroundChanged => on_ui(|app| app.foreground_changed()),
    })?
    else {
        return Ok(()); // Already running, and now showing its window.
    };

    let app = App::new(store, paused)?;
    app.listener.replace(Some(listener));
    app.target.set(platform::paste_target());
    app.tray.show()?;
    APP.set(Some(app.clone()));

    if !hotkey_ok {
        app.open();
        app.popup.set_notice(hotkey_taken(hotkey).into());
    } else if first_run {
        app.open();
        app.popup.set_notice(
            format!("Welcome! Press {} any time to open this list.", platform::HOTKEYS[hotkey]).into(),
        );
    }
    let _ = lock(&app.store).set_setting("welcomed", "1");

    slint::run_event_loop_until_quit()?;
    APP.take();
    Ok(())
}

fn saved_hotkey(store: &Store) -> usize {
    store
        .setting("hotkey")
        .and_then(|value| value.parse().ok())
        .filter(|index| *index < platform::HOTKEYS.len())
        .unwrap_or(0)
}

fn hotkey_taken(index: usize) -> String {
    format!("{} is used by another app. Choose a different shortcut in the settings.", platform::HOTKEYS[index])
}

fn on_ui(action: impl FnOnce(&Rc<App>) + Send + 'static) {
    // Fails only while the app is starting or closing, when there's nothing to update.
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = APP.with_borrow(Clone::clone) {
            action(&app);
        }
    });
}

/// Large images take a moment to compress, so saving has a thread of its own.
fn start_saving(store: SharedStore) -> mpsc::Sender<RawClip> {
    let (sender, copies) = mpsc::channel();
    thread::spawn(move || {
        for raw in copies {
            match NewClip::from_raw(raw) {
                Ok(Some(clip)) => match lock(&store).add(&clip, now()) {
                    Ok(()) => on_ui(|app| app.refresh_if_open()),
                    Err(error) => eprintln!("can't save a copy: {error:#}"),
                },
                Ok(None) => {}
                Err(error) => eprintln!("can't read a copy: {error:#}"),
            }
        }
    });
    sender
}

impl App {
    pub fn new(store: SharedStore, paused: Arc<AtomicBool>) -> Result<Rc<App>> {
        let app = Rc::new(App {
            popup: Popup::new()?,
            tray: Tray::new()?,
            store,
            listener: RefCell::new(None),
            thumbs: RefCell::default(),
            paused,
            target: Cell::new(0),
        });
        app.fill_settings();
        app.connect();
        app.refresh();
        Ok(app)
    }

    fn fill_settings(&self) {
        let strings = |items: Vec<SharedString>| ModelRc::new(VecModel::from(items));
        let store = lock(&self.store);
        let popup = &self.popup;
        popup.set_version(env!("CARGO_PKG_VERSION").into());
        popup.set_hotkeys(strings(platform::HOTKEYS.iter().map(|name| (*name).into()).collect()));
        popup.set_hotkey(saved_hotkey(&store) as i32);
        popup.set_sizes(strings(SIZES.iter().map(|size| format!("{size} items").into()).collect()));
        popup.set_size(SIZES.iter().position(|size| *size == store.max_items()).unwrap_or(1) as i32);
    }

    fn connect(self: &Rc<Self>) {
        // Weak, so the windows and the app don't keep each other alive.
        macro_rules! on {
            ($component:ident . $callback:ident ( $($arg:ident),* ) $body:expr) => {{
                let weak = Rc::downgrade(self);
                self.$component.$callback(move |$($arg),*| {
                    if let Some(app) = weak.upgrade() {
                        let body: fn(&Rc<App>, $(on!(@type $arg)),*) = $body;
                        body(&app, $($arg),*);
                    }
                });
            }};
            (@type id) => { i32 };
            (@type index) => { i32 };
            (@type flag) => { bool };
            (@type text) => { SharedString };
        }

        on!(popup.on_search_changed(text) |app, _| {
            app.popup.set_selected(0);
            app.refresh();
        });
        on!(popup.on_paste(id, flag) |app, id, plain| app.paste(id.into(), plain));
        on!(popup.on_toggle_pin(id) |app, id| {
            app.report(lock(&app.store).toggle_pin(id.into()));
            app.refresh();
        });
        on!(popup.on_delete(id) |app, id| {
            app.report(lock(&app.store).delete(id.into()));
            app.thumbs.borrow_mut().remove(&id.into());
            app.refresh();
        });
        on!(popup.on_dismiss() |app| app.close());
        on!(popup.on_resume() |app| app.set_paused(false));
        on!(popup.on_clear_history() |app| {
            app.report(lock(&app.store).clear());
            app.thumbs.borrow_mut().clear();
            app.refresh();
        });
        on!(popup.on_size_chosen(index) |app, index| {
            app.report(lock(&app.store).set_max_items(SIZES[index as usize]));
            app.refresh();
        });
        on!(popup.on_hotkey_chosen(index) |app, index| app.choose_hotkey(index as usize));
        on!(popup.on_startup_chosen(flag) |app, on| {
            let state = platform::set_starts_with_windows(on);
            if on && state != Some(true) {
                app.popup.set_notice("Windows has this turned off. Turn it on in Settings > Apps > Startup.".into());
            }
            app.popup.set_startup(state == Some(true));
        });

        on!(tray.on_open() |app| app.open());
        on!(tray.on_toggle_pause() |app| app.set_paused(!app.paused.load(Ordering::Relaxed)));
        on!(tray.on_settings() |app| {
            app.open();
            app.popup.set_settings_open(true);
        });
        on!(tray.on_quit() |_app| drop(slint::quit_event_loop()));
    }

    fn report(&self, result: Result<()>) {
        if let Err(error) = result {
            self.popup.set_notice(format!("That didn't work: {error:#}").into());
        }
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        self.popup.set_paused(paused);
        self.tray.set_paused(paused);
    }

    fn choose_hotkey(&self, index: usize) {
        let listener = self.listener.borrow();
        let Some(listener) = listener.as_ref() else { return };
        if listener.set_hotkey(index) {
            self.popup.set_notice("".into());
            self.report(lock(&self.store).set_setting("hotkey", &index.to_string()));
        } else {
            // Go back to the one that worked.
            let previous = saved_hotkey(&lock(&self.store));
            listener.set_hotkey(previous);
            self.popup.set_hotkey(previous as i32);
            self.popup.set_notice(hotkey_taken(index).into());
        }
    }

    pub fn refresh(&self) {
        let search = self.popup.get_search();
        let entries = match lock(&self.store).list(&search, LIST_LIMIT) {
            Ok(entries) => entries,
            Err(error) => return self.report(Err(error)),
        };
        let now = now();
        let rows: Vec<Row> = entries.iter().map(|entry| self.row(entry, now)).collect();
        let last = rows.len().saturating_sub(1) as i32;
        self.popup.set_rows(ModelRc::new(VecModel::from(rows)));
        self.popup.set_selected(self.popup.get_selected().clamp(0, last));
    }

    fn refresh_if_open(&self) {
        if self.popup.window().is_visible() {
            self.refresh();
        }
    }

    fn row(&self, entry: &Entry, now: i64) -> Row {
        let preview = preview(entry.kind, &entry.text, entry.width, entry.height);
        let thumb = (entry.kind == Kind::Image).then(|| self.thumb(entry.id)).flatten();
        Row {
            id: entry.id as i32,
            rtl: starts_right_to_left(&preview),
            preview: preview.into(),
            detail: age(now - entry.used_at).into(),
            pinned: entry.pinned,
            has_thumb: thumb.is_some(),
            thumb: thumb.unwrap_or_default(),
        }
    }

    fn thumb(&self, id: i64) -> Option<Image> {
        if let Some(image) = self.thumbs.borrow().get(&id) {
            return Some(image.clone());
        }
        let png = lock(&self.store).thumb(id).ok()??;
        let pixels = image::load_from_memory(&png).ok()?.into_rgba8();
        let buffer = slint::SharedPixelBuffer::clone_from_slice(pixels.as_raw(), pixels.width(), pixels.height());
        let image = Image::from_rgba8(buffer);
        self.thumbs.borrow_mut().insert(id, image.clone());
        Some(image)
    }

    fn open(self: &Rc<Self>) {
        // From the tray, the taskbar is in front: keep the last real window instead.
        let target = platform::paste_target();
        if target != 0 {
            self.target.set(target);
        }
        if self.popup.window().is_visible() && platform::we_are_in_front() {
            return self.close(); // The shortcut opens and closes.
        }
        self.popup.set_notice("".into());
        self.popup.invoke_prepare();
        self.refresh();
        self.select_newest();
        self.place();
        if let Err(error) = self.popup.show() {
            return eprintln!("can't open the window: {error}");
        }
        self.focus_when_ready(20);
        // Asking Windows takes a moment, and the window shouldn't wait for it.
        thread::spawn(|| {
            let startup = platform::starts_with_windows();
            on_ui(move |app| {
                app.popup.set_startup_available(startup.is_some());
                app.popup.set_startup(startup == Some(true));
            });
        });
    }

    /// Enter should paste the latest copy, even with pinned clips above it.
    pub fn select_newest(&self) {
        let newest = self.popup.get_rows().iter().position(|row| !row.pinned).unwrap_or(0);
        self.popup.set_selected(newest as i32);
        self.popup.invoke_reveal_selected();
    }

    fn place(&self) {
        let window = self.popup.window();
        let scale = window.scale_factor();
        let (width, height) = ((420.0 * scale) as u32, (520.0 * scale) as u32);
        if let Some((x, y)) = platform::popup_position(width, height) {
            window.set_position(slint::PhysicalPosition::new(x, y));
        }
    }

    /// The native window only exists shortly after `show`, so try again until it does.
    fn focus_when_ready(self: &Rc<Self>, tries: u32) {
        let app = self.clone();
        Timer::single_shot(Duration::from_millis(5), move || {
            if platform::bring_to_front(app.popup.window()) {
                app.place(); // The first time, the screen's scale wasn't known before.
            } else if tries > 0 {
                app.focus_when_ready(tries - 1);
            }
        });
    }

    fn close(&self) {
        let _ = self.popup.hide();
    }

    fn foreground_changed(&self) {
        let target = platform::paste_target();
        if target != 0 {
            self.target.set(target);
        }
        if self.popup.window().is_visible() && !platform::we_are_in_front() {
            self.close();
        }
    }

    fn paste(&self, id: i64, plain: bool) {
        let content = lock(&self.store).content(id);
        let written = match content {
            Ok(Some(content)) => platform::write_clipboard(&content, plain),
            Ok(None) => return self.refresh(),
            Err(error) => Err(error),
        };
        match written {
            Ok(()) => {
                // Pasting goes first: only the app in front may choose who comes next.
                platform::paste_into(self.target.get());
                self.close();
            }
            Err(error) => self.report(Err(error)),
        }
    }
}

fn starts_right_to_left(text: &str) -> bool {
    text.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'))
}
