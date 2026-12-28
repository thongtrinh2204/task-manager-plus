#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod app;
mod gadgets;
mod history;
mod icon;
mod sampler;
#[cfg(debug_assertions)]
mod selftest;
mod settings;
mod theme;
mod ui;
mod win;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    // `--minimized`: start hidden in the notification area (used for autostart).
    let start_hidden = has("--minimized");
    let selftest = cfg!(debug_assertions) && std::env::var_os("TMPLUS_SELFTEST").is_some();

    // One instance at a time: a second launch just brings the first one forward.
    let _instance = if selftest {
        None
    } else {
        match win::tray::acquire_instance(has("--wait-instance")) {
            Some(g) => Some(g),
            None => return Ok(()),
        }
    };

    win::startup::refresh_autostart();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(win::tray::APP_TITLE)
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_visible(!start_hidden)
            // Transparent so the Windows 11 backdrop (Acrylic/Mica) shows through;
            // the GL surface can't be made transparent later.
            .with_transparent(true)
            .with_icon(app_icon()),
        renderer: eframe::Renderer::Glow,
        // CJK, symbols etc. are pulled from Windows fonts only when first needed,
        // instead of loading a 20 MB CJK font up front.
        system_font_fallback: true,
        ..Default::default()
    };
    eframe::run_native(
        win::tray::APP_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start_hidden)))),
    )
}

/// Window/taskbar icon, drawn by the same code as the icon embedded in the .exe.
fn app_icon() -> eframe::egui::IconData {
    const SIZE: u32 = 256;
    eframe::egui::IconData { rgba: icon::render(SIZE), width: SIZE, height: SIZE }
}
