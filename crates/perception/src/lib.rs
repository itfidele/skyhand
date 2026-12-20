//! Text first. Pixel observations contain only explicitly selected windows.
mod pointer;
mod region;
pub use region::observe_region;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod win;
#[cfg(target_os = "linux")]
pub use linux::{front_frame, front_window, frontmost, observe, permissions, prepare};
#[cfg(target_os = "macos")]
pub use macos::{
    Desktop, PermissionTarget, accessibility_permission, activate_existing, ax_attr, ax_bounds,
    ax_input_key, ax_label, ax_secure, ax_text, ax_text_role, ax_window, ax_window_key, background,
    front_frame, front_window, frontmost, observe, permission_target, permissions, prepare,
    settings_close_point, verify_settings_window,
};
#[cfg(windows)]
pub use win::{
    Automation, front_frame, front_window, frontmost, observe, permissions, prepare, uia_label,
    uia_role, uia_safe,
};

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn prepare(_: bool) -> Result<bool> {
    anyhow::bail!("Unsupported desktop platform")
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn front_window() -> Result<u64> {
    anyhow::bail!("Unsupported desktop platform")
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn front_frame() -> Result<(u64, Option<skyhand_core::WindowFrame>)> {
    anyhow::bail!("Unsupported desktop platform")
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn observe(_: bool, _: &skyhand_core::Policy) -> anyhow::Result<skyhand_core::Observation> {
    anyhow::bail!("Unsupported desktop platform")
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn permissions() -> (bool, bool) {
    (false, false)
}

use anyhow::{Context, Result, ensure};
use skyhand_core::{Element, Observation};
use std::hash::{DefaultHasher, Hash, Hasher};

/// A window can change its title or contents during a session. Include the
/// owner so a handle reused by another process cannot inherit its identity.
fn window_key(pid: u32, native: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    (pid, native).hash(&mut hash);
    hash.finish().max(1)
}

/// Check the complete value of the exact input that received a single line.
/// This never grants permission to submit or sends the value to a provider.
/// A mismatch returns false. Missing evidence or a changed target is an error.
pub fn focused_value_matches(obs: &Observation, text: &str) -> Result<bool> {
    let field = value_target(obs, text)?;
    std::cfg_select! {
        target_os = "macos" => macos::focused_value_matches(obs, field, text),
        target_os = "linux" => linux::focused_value_matches(obs, field, text),
        windows => win::focused_value_matches(obs, field, text),
        _ => {
            let _ = field;
            anyhow::bail!("Cannot verify the focused field on this desktop")
        }
    }
}

fn value_target<'a>(obs: &'a Observation, text: &str) -> Result<&'a Element> {
    let field = obs.focused_element().context("No verified input")?;
    ensure!(
        obs.window != 0
            && obs.frame.is_some()
            && obs.region.is_none()
            && obs.safety_tree.is_none()
            && field.id != 0
            && field.w > 0
            && field.h > 0
            && matches!(
                field.role.as_str(),
                "AXTextField" | "AXSearchField" | "AXTextArea" | "AXComboBox"
            )
            && !text.trim().is_empty()
            && text.len() <= 4096
            && !text.chars().any(char::is_control),
        "Cannot verify this field"
    );
    Ok(field)
}

/// Run before asking the OS for pixels. A truncated tree might have hidden
/// password fields, including ones away from the current keyboard focus.
fn allow_capture(obs: &Observation) -> Result<()> {
    ensure!(obs.window != 0, "No verified window to capture");
    ensure!(
        !obs.partial,
        "Could not inspect all controls. Capture denied."
    );
    ensure!(
        !obs.secure && !obs.elements.iter().any(|e| e.secure),
        "Secure field in this window. Capture denied."
    );
    Ok(())
}

/// A login prompt can open inside the same window while the OS is capturing
/// it. Recheck the policy and the entire accessibility tree before releasing
/// the frame. This second pass never requests pixels.
fn recheck_capture(before: &Observation, policy: &skyhand_core::Policy) -> Result<()> {
    verify_capture(before, front_window()?, || {
        #[cfg(target_os = "macos")]
        {
            macos::recheck(policy)
        }
        #[cfg(not(target_os = "macos"))]
        {
            observe(false, policy)
        }
    })
}

fn verify_capture(
    before: &Observation,
    active: u64,
    inspect: impl FnOnce() -> Result<Observation>,
) -> Result<()> {
    ensure!(active == before.window, "Focus changed during capture");
    let after = inspect()?;
    allow_capture(&after)?;
    ensure!(
        after.window == before.window
            && after.frame == before.frame
            && after.app == before.app
            && after.title == before.title
            && after.width == before.width
            && after.height == before.height,
        "Window changed during capture"
    );
    Ok(())
}

/// Include the tree so e.g. a changed switch value registers without pixels.
/// Sample the downscaled RGB plane before drawing badges, suppressing low-bit noise.
pub fn fingerprint(obs: &Observation, rgba: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    (
        obs.window,
        &obs.app,
        &obs.title,
        obs.width,
        obs.height,
        obs.secure,
        obs.partial,
    )
        .hash(&mut h);
    if let Some(control) = obs.focused_control {
        control.hash(&mut h);
    }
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
        .filter(|e| obs.region.is_none_or(|region| region.contains(e)))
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
    // Clip both pixels and number badges before anything is encoded.
    if let Some(region) = obs.region {
        region.verify(obs)?;
        region::mask(&region, rgba, width, height)?;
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
    fn value_checks_require_one_safe_unframed_input_before_native_access() {
        let field = Element {
            id: 1,
            focused: true,
            role: "AXSearchField".into(),
            label: "Search".into(),
            w: 30,
            h: 12,
            ..Default::default()
        };
        let mut obs = Observation {
            window: 12,
            app: "Browser".into(),
            width: 400,
            height: 300,
            frame: Some(skyhand_core::WindowFrame {
                x: 0,
                y: 0,
                w: 400,
                h: 300,
                display: 1,
            }),
            elements: vec![field.clone()],
            ..Default::default()
        };
        let query = "Google News";
        assert_eq!(value_target(&obs, query).unwrap(), &field);
        for bad in ["", "   ", "line\nbreak"] {
            assert!(value_target(&obs, bad).is_err());
        }
        obs.region = Some(skyhand_core::Region::window(&obs).unwrap());
        assert!(value_target(&obs, query).is_err());
        obs.region = None;
        obs.elements.push(field.clone());
        assert!(value_target(&obs, query).is_err());
        obs.elements.pop();
        obs.elements[0].secure = true;
        assert!(value_target(&obs, query).is_err());
        obs.elements[0].secure = false;
        obs.elements[0].role = "AXButton".into();
        assert!(value_target(&obs, query).is_err());
        obs.elements[0] = field;
        obs.window = 0;
        assert!(value_target(&obs, query).is_err());
    }

    #[test]
    fn window_identity_binds_observations_to_one_owner_and_window() {
        let mut obs = Observation {
            window: window_key(17, 9_u64),
            ..Default::default()
        };
        let before = fingerprint(&obs, &[]);
        obs.title = "Another title".into();
        assert_eq!(obs.window, window_key(17, 9_u64));
        assert_ne!(before, fingerprint(&obs, &[]));
        obs.title.clear();
        obs.window = window_key(17, 10_u64);
        assert_ne!(before, fingerprint(&obs, &[]));
        obs.window = window_key(18, 9_u64);
        assert_ne!(before, fingerprint(&obs, &[]));
    }

    #[test]
    fn pixels_require_a_verified_complete_window_without_secure_fields() {
        let mut obs = Observation::default();
        assert!(allow_capture(&obs).is_err());
        obs.window = 1;
        assert!(allow_capture(&obs).is_ok());
        obs.partial = true;
        assert!(allow_capture(&obs).is_err());
        obs.partial = false;
        obs.secure = true;
        assert!(allow_capture(&obs).is_err());
        obs.secure = false;
        obs.elements.push(Element {
            secure: true,
            focused: false,
            ..Default::default()
        });
        assert!(allow_capture(&obs).is_err());
    }

    #[test]
    fn post_capture_check_rejects_ineligible_frames_even_without_a_window_switch() {
        let before = Observation {
            window: 13,
            app: "Editor".into(),
            title: "Notes".into(),
            width: 800,
            height: 600,
            ..Default::default()
        };
        allow_capture(&before).unwrap();
        assert!(verify_capture(&before, 14, || panic!("Do not read the other window")).is_err());
        assert!(verify_capture(&before, 13, || anyhow::bail!("Permission lost")).is_err());
        let mut after = before.clone();
        after.elements.push(Element {
            id: 1,
            label: "New text".into(),
            ..Default::default()
        });
        // Live updates within an eligible window are expected.
        verify_capture(&before, 13, || Ok(after.clone())).unwrap();
        let mut changed = vec![after; 7];
        changed[0].elements[0].secure = true; // newly added, unfocused field
        changed[1].secure = true;
        changed[2].partial = true;
        changed[3].window += 1;
        changed[4].title = "Sign in".into();
        changed[5].app = "Other".into();
        changed[6].height += 1;
        for invalid in changed {
            assert!(verify_capture(&before, 13, || Ok(invalid)).is_err());
        }
    }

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
