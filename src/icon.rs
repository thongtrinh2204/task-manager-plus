//! The app icon, drawn in code so the window icon and the icon embedded in
//! the .exe (see build.rs) always match. A dark rounded tile with a glowing
//! pulse line, anti-aliased with signed distances.

/// Pulse line, in units of the icon size.
const PULSE: [(f32, f32); 7] = [
    (0.15, 0.56),
    (0.35, 0.56),
    (0.44, 0.27),
    (0.55, 0.78),
    (0.63, 0.45),
    (0.69, 0.56),
    (0.85, 0.56),
];

const TOP: [f32; 3] = [0x2A as f32, 0x30 as f32, 0x3C as f32];
const BOTTOM: [f32; 3] = [0x14 as f32, 0x17 as f32, 0x1D as f32];
const LINE: [f32; 3] = [0x4C as f32, 0x9A as f32, 0xFF as f32];
const BORDER: [f32; 3] = [0x3A as f32, 0x41 as f32, 0x4F as f32];

/// Straight (non-premultiplied) RGBA pixels, `size` × `size`.
pub fn render(size: u32) -> Vec<u8> {
    let s = size as f32;
    // Small icons use the full canvas; large ones get breathing room like system icons.
    let margin = if size <= 24 { 0.0 } else { s * 0.04 };
    let half = s / 2.0 - margin;
    let radius = s * 0.22;
    let line_w = (s * 0.075).max(1.5);
    let pts: Vec<(f32, f32)> = PULSE.iter().map(|&(x, y)| (x * s, y * s)).collect();

    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);

            // Rounded-square tile.
            let d_tile = rounded_box(px - s / 2.0, py - s / 2.0, half, radius);
            let tile = coverage(d_tile);
            if tile <= 0.0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let t = (py / s).clamp(0.0, 1.0);
            let mut c = mix(TOP, BOTTOM, t);

            // Hairline border just inside the edge (skipped on tiny sizes).
            if size >= 32 {
                let border = coverage(d_tile.abs() - 0.5) * 0.8;
                c = mix(c, BORDER, border);
            }

            // Pulse: soft glow, then the crisp stroke.
            let d_line = polyline_distance(px, py, &pts);
            let glow = (-(d_line / (line_w * 1.6)).powi(2)).exp() * 0.45;
            c = mix(c, LINE, glow);
            let stroke = coverage(d_line - line_w / 2.0);
            c = mix(c, LINE, stroke);

            out.extend_from_slice(&[c[0].round() as u8, c[1].round() as u8, c[2].round() as u8, (tile * 255.0).round() as u8]);
        }
    }
    out
}

/// Pixel coverage from a signed distance (negative = inside).
fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn rounded_box(x: f32, y: f32, half: f32, r: f32) -> f32 {
    let qx = x.abs() - (half - r);
    let qy = y.abs() - (half - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

fn polyline_distance(px: f32, py: f32, pts: &[(f32, f32)]) -> f32 {
    pts.windows(2)
        .map(|w| {
            let ((ax, ay), (bx, by)) = (w[0], w[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
        })
        .fold(f32::MAX, f32::min)
}
