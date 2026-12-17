//! `--screenshot`: draw Skyhand's command bar into a PNG without opening a
//! window (this version is a console program). Layout follows the original's
//! compact bar: 360×62, rounded panel, logo, "Ask Skyhand…", settings and send buttons.

use std::path::Path;

const SCALE: f32 = 2.0;
const W: usize = 360;
const H: usize = 62;

#[derive(Clone, Copy)]
struct Rgba(f32, f32, f32, f32);

fn hex(v: u32, a: f32) -> Rgba {
    Rgba(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, a)
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Canvas {
    fn blend(&mut self, x: usize, y: usize, c: Rgba, cover: f32) {
        if x >= self.w || y >= self.h {
            return;
        }
        let a = (c.3 * cover).clamp(0.0, 1.0);
        let p = &mut self.px[y * self.w + x];
        p[0] = p[0] * (1.0 - a) + c.0 * a;
        p[1] = p[1] * (1.0 - a) + c.1 * a;
        p[2] = p[2] * (1.0 - a) + c.2 * a;
    }

    /// Fill by a signed distance (in logical px); `paint` gives the colour at a point.
    fn shape(&mut self, sdf: impl Fn(f32, f32) -> f32, paint: impl Fn(f32, f32) -> Rgba) {
        for y in 0..self.h {
            for x in 0..self.w {
                let (lx, ly) = ((x as f32 + 0.5) / SCALE, (y as f32 + 0.5) / SCALE);
                let d = sdf(lx, ly) * SCALE;
                let cover = (0.5 - d).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.blend(x, y, paint(lx, ly), cover);
                }
            }
        }
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
    move |px, py| {
        let cx = (px - (x + w / 2.0)).abs() - (w / 2.0 - r);
        let cy = (py - (y + h / 2.0)).abs() - (h / 2.0 - r);
        let outside = (cx.max(0.0).powi(2) + cy.max(0.0).powi(2)).sqrt();
        outside + cx.max(cy).min(0.0) - r
    }
}

fn circle(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

fn segment(ax: f32, ay: f32, bx: f32, by: f32, width: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((x - ax - t * dx).powi(2) + (y - ay - t * dy).powi(2)).sqrt() - width / 2.0
    }
}

fn ring(cx: f32, cy: f32, r: f32, width: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r).abs() - width / 2.0
}

/// Signed distance to a closed polygon (negative inside).
fn polygon(points: Vec<(f32, f32)>) -> impl Fn(f32, f32) -> f32 {
    move |x, y| {
        let n = points.len();
        let mut d = f32::MAX;
        let mut inside = false;
        for i in 0..n {
            let (ax, ay) = points[i];
            let (bx, by) = points[(i + 1) % n];
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            d = d.min(((x - ax - t * dx).powi(2) + (y - ay - t * dy).powi(2)).sqrt());
            if (ay > y) != (by > y) && x < ax + (y - ay) * dx / dy {
                inside = !inside;
            }
        }
        if inside { -d } else { d }
    }
}

fn mix(p: Rgba, q: Rgba, s: f32) -> Rgba {
    Rgba(p.0 + (q.0 - p.0) * s, p.1 + (q.1 - p.1) * s, p.2 + (q.2 - p.2) * s, p.3 + (q.3 - p.3) * s)
}

/// The Rust edition's own logo, drawn on a 128-unit grid: a night-to-day sky
/// tile, an orbit ring, a white pointer arrow and a small star.
/// app/assets/logo.svg holds the same drawing as a vector file.
fn logo(c: &mut Canvas, x: f32, y: f32, size: f32) {
    let k = size / 128.0;
    let p = move |u: f32, v: f32| (x + u * k, y + v * k);
    // Tile: deep navy at the bottom left, through royal blue, to cyan at the top right.
    c.shape(rounded(x, y, size, size, 30.0 * k), move |px, py| {
        let (u, v) = ((px - x) / size, (py - y) / size);
        let t = ((1.0 - v) * 0.65 + u * 0.35).clamp(0.0, 1.0);
        let (night, day, dawn) = (hex(0x0b1d4f, 1.0), hex(0x2563eb, 1.0), hex(0x22d3ee, 1.0));
        if t < 0.5 { mix(night, day, t / 0.5) } else { mix(day, dawn, (t - 0.5) / 0.5) }
    });
    // Orbit: a tilted ellipse ring around the pointer.
    let (cx, cy) = p(64.0, 70.0);
    let (rx, ry, angle) = (46.0 * k, 20.0 * k, -0.42f32);
    let (sa, ca) = angle.sin_cos();
    let width = 5.0 * k;
    // `front` keeps only the near half, drawn again over the arrow so it orbits through it.
    let orbit = move |front: bool| {
        move |px: f32, py: f32| {
            let (dx, dy) = (px - cx, py - cy);
            let (u, v) = (dx * ca + dy * sa, -dx * sa + dy * ca);
            let r = ((u / rx).powi(2) + (v / ry).powi(2)).sqrt();
            let grad = (((u / (rx * rx)).powi(2) + (v / (ry * ry)).powi(2)).sqrt() * 2.0).max(1e-3);
            let d = ((r * r - 1.0) / grad).abs() - width / 2.0;
            if front && v < 0.0 { d.max(-v) } else { d }
        }
    };
    c.shape(orbit(false), |_, _| hex(0x9be7ff, 0.85));
    // Pointer arrow, with a soft shadow.
    let arrow = |dx: f32, dy: f32| {
        vec![
            p(50.0 + dx, 30.0 + dy),
            p(92.0 + dx, 72.0 + dy),
            p(72.0 + dx, 74.0 + dy),
            p(84.0 + dx, 98.0 + dy),
            p(74.0 + dx, 103.0 + dy),
            p(62.0 + dx, 79.0 + dy),
            p(48.0 + dx, 92.0 + dy),
        ]
    };
    c.shape(polygon(arrow(2.0, 4.0)), |_, _| hex(0x06123a, 0.35));
    c.shape(polygon(arrow(0.0, 0.0)), |_, _| hex(0xffffff, 1.0));
    c.shape(orbit(true), |_, _| hex(0x9be7ff, 0.95));
    // Four-point star at the top right.
    let (sx, sy) = p(98.0, 30.0);
    let (r1, r2) = (13.0 * k, 3.2 * k);
    let star: Vec<(f32, f32)> = (0..8)
        .map(|i| {
            let a = i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { r1 } else { r2 };
            (sx + r * a.cos(), sy + r * a.sin())
        })
        .collect();
    c.shape(polygon(star), |_, _| hex(0xfff7d6, 1.0));
}

/// Save only the logo, as a square PNG of `size` pixels.
pub fn save_logo(path: &Path, size: usize) -> Result<(), String> {
    let mut c = Canvas { w: size, h: size, px: vec![[0.0; 3]; size * size] };
    // Draw on black and on white to recover transparency around the rounded tile.
    let logical = size as f32 / SCALE;
    logo(&mut c, 0.0, 0.0, logical);
    let black = c.px.clone();
    c.px = vec![[1.0; 3]; size * size];
    logo(&mut c, 0.0, 0.0, logical);
    let mut rgba = Vec::with_capacity(size * size * 4);
    for i in 0..size * size {
        let a = (1.0 - (c.px[i][0] - black[i][0])).clamp(0.0, 1.0);
        for ch in 0..3 {
            let v = if a > 0.0 { (black[i][ch] / a).clamp(0.0, 1.0) } else { 0.0 };
            rgba.push((v * 255.0).round() as u8);
        }
        rgba.push((a * 255.0).round() as u8);
    }
    write_png(path, size, size, &rgba)
}

fn font() -> Option<fontdue::Font> {
    let candidates = [
        ("/System/Library/Fonts/SFNS.ttf", 0),
        ("/System/Library/Fonts/Helvetica.ttc", 0),
        ("/System/Library/Fonts/Geneva.ttf", 0),
        ("/System/Library/Fonts/Supplemental/Arial.ttf", 0),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
        ("C:\\Windows\\Fonts\\segoeui.ttf", 0),
    ];
    candidates.iter().find_map(|(path, index)| {
        let data = std::fs::read(path).ok()?;
        fontdue::Font::from_bytes(data, fontdue::FontSettings { collection_index: *index, ..Default::default() }).ok()
    })
}

fn text(c: &mut Canvas, font: &fontdue::Font, s: &str, x: f32, baseline: f32, size: f32, colour: Rgba) {
    let mut pen = x * SCALE;
    for ch in s.chars() {
        let (m, bitmap) = font.rasterize(ch, size * SCALE);
        let left = (pen + m.xmin as f32).round() as i64;
        let top = (baseline * SCALE - m.height as f32 - m.ymin as f32).round() as i64;
        for row in 0..m.height {
            for col in 0..m.width {
                let cover = bitmap[row * m.width + col] as f32 / 255.0;
                let (px, py) = (left + col as i64, top + row as i64);
                if cover > 0.0 && px >= 0 && py >= 0 {
                    c.blend(px as usize, py as usize, colour, cover);
                }
            }
        }
        pen += m.advance_width;
    }
}

pub fn draw() -> (usize, usize, Vec<u8>) {
    let (w, h) = ((W as f32 * SCALE) as usize, (H as f32 * SCALE) as usize);
    let mut c = Canvas { w, h, px: vec![[0.0; 3]; w * h] };
    // Soft desktop behind the floating bar.
    c.shape(|_, _| -1.0, |_, y| {
        let t = y / H as f32;
        let a = hex(0xdfe7f3, 1.0);
        let b = hex(0xcfd9ea, 1.0);
        Rgba(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t, 1.0)
    });
    let (bx, by, bw, bh, br) = (8.0, 6.0, 344.0, 46.0, 19.0);
    // Shadow, then the panel and its hairline border.
    for (spread, dy, alpha) in [(8.0, 2.0, 0.05), (4.0, 2.0, 0.06), (2.0, 1.0, 0.08)] {
        c.shape(rounded(bx - spread / 2.0, by + dy - spread / 2.0, bw + spread, bh + spread, br + spread / 2.0), |_, _| hex(0x111f39, alpha));
    }
    c.shape(rounded(bx, by, bw, bh, br), |_, _| hex(0x182c49, 0.10));
    c.shape(rounded(bx + 1.0, by + 1.0, bw - 2.0, bh - 2.0, br - 1.0), |_, _| hex(0xfafcff, 1.0));

    let (lx, ly, ls) = (bx + 10.0, by + (bh - 26.0) / 2.0, 26.0);
    logo(&mut c, lx, ly, ls);

    // Settings button: two sliders.
    let muted = hex(0x647186, 1.0);
    let (gx, gy) = (bx + bw - 6.0 - 34.0 - 6.0 - 32.0, by + (bh - 32.0) / 2.0);
    let s = 32.0 / 24.0 * 0.6; // 24-unit icon inside a 32px button with 6px padding
    let o = |u: f32| 6.0 + u * s;
    let stroke = 1.6;
    for (ax, ay, bx2, by2) in [(4.0, 7.0, 11.0, 7.0), (15.0, 7.0, 20.0, 7.0), (4.0, 17.0, 7.0, 17.0), (11.0, 17.0, 20.0, 17.0)] {
        c.shape(segment(gx + o(ax), gy + o(ay), gx + o(bx2), gy + o(by2), stroke), move |_, _| muted);
    }
    c.shape(ring(gx + o(13.0), gy + o(7.0), 2.5 * s, stroke), move |_, _| muted);
    c.shape(ring(gx + o(9.0), gy + o(17.0), 2.5 * s, stroke), move |_, _| muted);

    // Send button: blue gradient circle with an up arrow (typed commands, no voice here).
    let (vx, vy, vs) = (bx + bw - 6.0 - 34.0, by + (bh - 34.0) / 2.0, 34.0);
    c.shape(circle(vx + vs / 2.0, vy + vs / 2.0 + 1.0, vs / 2.0 + 0.5), |_, _| hex(0x144abe, 0.14));
    c.shape(circle(vx + vs / 2.0, vy + vs / 2.0, vs / 2.0), move |x, y| {
        let t = (((x - vx) + (y - vy)) / (2.0 * vs)).clamp(0.0, 1.0);
        mix(hex(0x308cff, 1.0), hex(0x2052e5, 1.0), t)
    });
    let (mx, my) = (vx + vs / 2.0, vy + vs / 2.0);
    let white = hex(0xffffff, 1.0);
    let u = 22.0 / 24.0 * 0.8; // 24-unit icon
    let q = move |a: f32, b: f32| (mx + (a - 12.0) * u, my + (b - 12.0) * u);
    for ((ax, ay), (bx2, by2)) in [(q(12.0, 20.0), q(12.0, 4.0)), (q(5.0, 11.0), q(12.0, 4.0)), (q(19.0, 11.0), q(12.0, 4.0))] {
        c.shape(segment(ax, ay, bx2, by2, 2.0), move |_, _| white);
    }

    if let Some(f) = font() {
        text(&mut c, &f, "Ask Skyhand…", lx + ls + 9.0, by + bh / 2.0 + 5.0, 14.0, muted);
    }

    let mut bytes = Vec::with_capacity(w * h * 4);
    for p in &c.px {
        for v in p {
            bytes.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        bytes.push(255);
    }
    (w, h, bytes)
}

pub fn save(path: &Path) -> Result<(), String> {
    let (w, h, rgba) = draw();
    write_png(path, w, h, &rgba)
}

fn write_png(path: &Path, w: usize, h: usize, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let file = std::fs::File::create(path).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    Ok(())
}
