//! Saves pictures of the window with made-up content: `cargo run --example screenshots -- <folder>`

use rustclip::{
    app::{App, now},
    clip::{NewClip, RawClip},
    store::Store,
};
use slint::ComponentHandle;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

fn main() -> anyhow::Result<()> {
    let folder = PathBuf::from(std::env::args().nth(1).unwrap_or("artifacts/screenshots".into()));
    std::fs::create_dir_all(&folder)?;

    let gradient = image::RgbaImage::from_fn(640, 360, |x, y| {
        image::Rgba([(x * 255 / 640) as u8, (y * 255 / 360) as u8, 170, 255])
    });
    let mut png = Vec::new();
    gradient.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;

    let text = |s: &str| RawClip::Text { text: s.into(), html: None, rtf: None };
    let clips = [
        (90000, text("support@example.com")),
        (7300, text("SELECT name, total FROM orders WHERE total > 100 ORDER BY total DESC;")),
        (4000, RawClip::Files(vec!["C:\\Reports\\Budget 2027.xlsx".into(), "C:\\Reports\\Notes.docx".into()])),
        (1500, text("https://github.com/CSharpForge/RustClip")),
        (600, text("مرحبا، هذا نص عربي للتجربة")),
        (200, RawClip::Png(png)),
        (20, text("Thanks for the quick reply! I'll send the final version of the report tomorrow morning, before the meeting.")),
    ];
    let mut store = Store::in_memory()?;
    for (age, raw) in clips {
        store.add(&NewClip::from_raw(raw)?.unwrap(), now() - age)?;
    }
    store.toggle_pin(1)?;

    let app = App::new(Arc::new(Mutex::new(store)), Arc::new(AtomicBool::new(false)))?;
    app.popup.show()?;
    app.popup.invoke_prepare();
    app.select_newest();

    let mut step = 0;
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(400), move || {
        let save = |name: &str| {
            let picture = app.popup.window().take_snapshot().unwrap();
            image::save_buffer(
                folder.join(name),
                picture.as_bytes(),
                picture.width(),
                picture.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        };
        match step {
            0 => {
                save("1-history.png");
                app.popup.set_search("report".into());
                app.popup.invoke_search_changed("report".into());
            }
            1 => {
                save("2-search.png");
                app.popup.set_startup_available(true);
                app.popup.set_settings_open(true);
            }
            2 => {
                save("3-settings.png");
                slint::quit_event_loop().unwrap();
            }
            _ => {}
        }
        step += 1;
    });
    slint::run_event_loop()?;
    Ok(())
}
