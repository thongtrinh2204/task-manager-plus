#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod history;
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

/// A small generated window icon: a pulse line on a rounded dark tile.
fn app_icon() -> eframe::egui::IconData {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let pulse = |x: f32| -> f32 {
        // baseline with a heartbeat spike in the middle
        let t = x / N as f32;
        let spike = if (0.38..0.62).contains(&t) {
            let u = (t - 0.38) / 0.24;
            (u * std::f32::consts::TAU).sin() * if u < 0.5 { -0.9 } else { 0.5 }
        } else {
            0.0
        };
        N as f32 * (0.56 + 0.3 * spike)
    };
    for y in 0..N {
        for x in 0..N {
            let i = (y * N + x) * 4;
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // rounded square mask
            let r = 14.0;
            let cx = fx.clamp(r, N as f32 - r);
            let cy = fy.clamp(r, N as f32 - r);
            let inside = (fx - cx).hypot(fy - cy) <= r;
            if !inside {
                continue;
            }
            let d = (fy - pulse(fx)).abs();
            let (cr, cg, cb) = if d < 3.0 { (0x4C, 0x9A, 0xFF) } else { (0x1E, 0x22, 0x2B) };
            rgba[i..i + 4].copy_from_slice(&[cr, cg, cb, 255]);
        }
    }
    eframe::egui::IconData { rgba, width: N as u32, height: N as u32 }
}
