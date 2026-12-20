//! Text first. Pixel observations contain only an explicitly selected window.
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod win;
#[cfg(target_os = "linux")]
pub use linux::{frontmost, observe, permissions};
#[cfg(target_os = "macos")]
pub use macos::{
    ax_attr, ax_bounds, ax_label, ax_secure, ax_text, ax_window, background, frontmost, observe,
    permissions, prepare,
};
#[cfg(windows)]
pub use win::{Automation, frontmost, observe, permissions, uia_label, uia_role, uia_safe};

/// Minimizing Skyhand already activates the next window on these systems.
#[cfg(not(target_os = "macos"))]
pub fn prepare(_: bool) -> Result<bool> {
    Ok(true)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn observe(_: bool, _: &skyhand_core::Policy) -> anyhow::Result<skyhand_core::Observation> {
    anyhow::bail!("Unsupported desktop platform")
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn permissions() -> (bool, bool) {
    (false, false)
}

use anyhow::{Result, ensure};
use skyhand_core::Observation;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Include the tree so e.g. a changed switch value registers without pixels.
/// Sample the downscaled RGB plane before drawing badges, suppressing low-bit noise.
pub fn fingerprint(obs: &Observation, rgba: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    (&obs.app, &obs.title, obs.width, obs.height, obs.secure).hash(&mut h);
    for e in &obs.elements {
        (&e.role, &e.label, e.x, e.y, e.w, e.h, e.focused, e.secure).hash(&mut h);
    }
    for px in rgba.as_chunks::<4>().0.iter().step_by(11) {
        h.write(&[px[0] >> 3, px[1] >> 3, px[2] >> 3]);
    }
    h.finish()
}

pub fn compact_size(w: u32, h: u32) -> (usize, usize) {
    let scale = (1152.0 / f64::from(w.max(h))).min(1.0);
    (
        ((w as f64 * scale).round() as usize).max(1),
        ((h as f64 * scale).round() as usize).max(1),
    )
}

/// Place a single RGBA window on a blank display so absolute accessibility
/// coordinates line up with the marks. Clip any offscreen portion.
#[cfg(any(windows, target_os = "linux", test))]
fn place_window(
    (w, h): (u32, u32),
    (left, top): (i32, i32),
    (sw, sh): (u32, u32),
    pitch: u32,
    src: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        sw > 0
            && sh > 0
            && w > 0
            && h > 0
            && u64::from(pitch) >= u64::from(sw) * 4
            && u64::from(pitch) * u64::from(sh) <= src.len() as u64,
        "Invalid window image"
    );
    let (cw, ch) = compact_size(w, h);
    let mut rgba = vec![0; cw * ch * 4];
    for y in 0..ch {
        let sy = (y as i64 * i64::from(h) / ch as i64) - i64::from(top);
        if !(0..i64::from(sh)).contains(&sy) {
            continue;
        }
        for x in 0..cw {
            let sx = (x as i64 * i64::from(w) / cw as i64) - i64::from(left);
            if !(0..i64::from(sw)).contains(&sx) {
                continue;
            }
            let offset = sy as usize * pitch as usize + sx as usize * 4;
            let index = (y * cw + x) * 4;
            rgba[index..index + 4].copy_from_slice(&src[offset..offset + 4]);
        }
    }
    Ok(rgba)
}

/// Bitmap digits keep the same high-contrast IDs on systems with different fonts.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

pub fn mark_png(
    obs: &Observation,
    rgba: &mut [u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>> {
    ensure!(
        (1..=4096).contains(&width)
            && (1..=4096).contains(&height)
            && rgba.len() == width * height * 4
            && obs.width > 0
            && obs.height > 0,
        "Invalid capture dimensions"
    );
    let mut occupied = Vec::new();
    for el in obs
        .elements
        .iter()
        .filter(|e| !e.secure && !matches!(e.role.as_str(), "AXWindow" | "AXGroup"))
    {
        let (cx, cy) = el.center();
        if cx < 0 || cy < 0 || cx as u32 >= obs.width || cy as u32 >= obs.height {
            continue;
        }
        let id = el.id.to_string();
        let bw = 4 + 8 * id.len();
        if width < bw || height < 14 {
            continue;
        }
        let x = ((el.x.max(0) as usize * width / obs.width as usize).saturating_sub(bw / 2))
            .min(width - bw);
        let y = ((el.y.max(0) as usize * height / obs.height as usize).saturating_sub(10))
            .min(height - 14);
        if occupied
            .iter()
            .any(|&(right, left, top): &(usize, usize, usize)| {
                x < right && x + bw > left && y.abs_diff(top) < 14
            })
        {
            continue;
        }
        occupied.push((x + bw, x, y));
        let mut paint = |dx: usize, dy: usize, color: [u8; 4]| {
            let i = ((y + dy) * width + x + dx) * 4;
            rgba[i..i + 4].copy_from_slice(&color);
        };
        for dy in 0..14 {
            for dx in 0..bw {
                paint(dx, dy, [186, 255, 67, 255]);
            }
        }
        for (offset, d) in id.bytes().enumerate() {
            for (line, bits) in DIGITS[(d - b'0') as usize].iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        for a in 0..2 {
                            for b in 0..2 {
                                paint(
                                    3 + 8 * offset + col * 2 + a,
                                    2 + line * 2 + b,
                                    [7, 20, 41, 255],
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    let mut png = Vec::new();
    let mut enc = png::Encoder::new(&mut png, width as u32, height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::Element;
    #[test]
    fn window_image_respects_stride_and_clips_offscreen_regions() {
        let source = [
            1, 2, 3, 4, 5, 6, 7, 8, 99, 99, 99, 99, 10, 20, 30, 40, 50, 60, 70, 80, 99, 99, 99, 99,
        ];
        let rgba = place_window((2, 3), (-1, 1), (2, 2), 12, &source).unwrap();
        assert_eq!(
            rgba,
            [
                0, 0, 0, 0, 0, 0, 0, 0, 5, 6, 7, 8, 0, 0, 0, 0, 50, 60, 70, 80, 0, 0, 0, 0
            ]
        );
        assert!(place_window((2, 3), (-1, 1), (2, 2), 6, &source).is_err());
        assert!(place_window((2, 3), (-1, 1), (2, 2), 12, &source[..12]).is_err());
    }
    #[test]
    fn changes_include_values_and_pixels() {
        let mut obs = Observation::default();
        let plain = fingerprint(&obs, &[]);
        obs.elements.push(Element::default());
        assert_ne!(plain, fingerprint(&obs, &[]));
        let before = fingerprint(&obs, &[0; 44]);
        obs.elements[0].label = "Dark [1]".into();
        assert_ne!(before, fingerprint(&obs, &[0; 44]));
        assert_ne!(fingerprint(&obs, &[0; 44]), fingerprint(&obs, &[100; 44]));
        assert_eq!(fingerprint(&obs, &[0; 44]), fingerprint(&obs, &[1; 44]));
    }

    #[test]
    fn compact_markers_skip_secrets_and_clip_edges() {
        assert_eq!(compact_size(3840, 2160), (1152, 648));
        assert_eq!(compact_size(500, 600), (500, 600));
        let mut obs = Observation {
            width: 128,
            height: 128,
            ..Default::default()
        };
        obs.elements.push(Element {
            id: 123,
            x: 127,
            y: 127,
            secure: true,
            ..Default::default()
        });
        let mut rgba = vec![0; 64 * 64 * 4];
        mark_png(&obs, &mut rgba, 64, 64).unwrap();
        assert!(rgba.iter().all(|b| *b == 0));
        obs.elements[0].secure = false;
        let png = mark_png(&obs, &mut rgba, 64, 64).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert!(rgba.ends_with(&[186, 255, 67, 255]));
        assert!(mark_png(&obs, &mut rgba, 64, 54).is_err());
    }
}
