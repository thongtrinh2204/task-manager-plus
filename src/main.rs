#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod history;
mod icon;
mod sampler;
#[cfg(debug_assertions)]
mod selftest;
mod theme;
mod ui;
mod win;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Task Manager+")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(app_icon()),
        renderer: eframe::Renderer::Glow,
        // CJK, symbols etc. are pulled from Windows fonts only when first needed,
        // instead of loading a 20 MB CJK font up front.
        system_font_fallback: true,
        ..Default::default()
    };
    eframe::run_native("Task Manager+", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// Window/taskbar icon, drawn by the same code as the icon embedded in the .exe.
fn app_icon() -> eframe::egui::IconData {
    const SIZE: u32 = 256;
    eframe::egui::IconData { rgba: icon::render(SIZE), width: SIZE, height: SIZE }
}
