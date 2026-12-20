use anyhow::{Result, ensure};
use skyhand_core::{Observation, Policy, Region};

/// A frame uses the regular, single-window capture path. Bind it to the
/// foreground window before reading, before requesting pixels and at return.
pub fn observe_region(pixels: bool, policy: &Policy, region: &Region) -> Result<Observation> {
    region.validate()?;
    let expected = (region.window, Some(region.frame));
    ensure!(
        crate::front_frame()? == expected,
        "Return to the selected window"
    );
    let obs = std::cfg_select! {
        target_os = "macos" => crate::macos::observe_selected(pixels, policy, Some(*region))?,
        windows => crate::win::observe_selected(pixels, policy, Some(*region))?,
        target_os = "linux" => crate::linux::observe_selected(pixels, policy, Some(*region))?,
        _ => anyhow::bail!("Frame selection unavailable"),
    };
    ensure!(
        crate::front_frame()? == expected,
        "The selected window moved"
    );
    restrict(obs, region)
}

fn restrict(mut obs: Observation, region: &Region) -> Result<Observation> {
    ensure!(obs.region == Some(*region), "Missing selection");
    region.verify(&obs)?;
    // Only policy and native dispatch need the complete tree. Keep the same
    // approval fingerprint and pixels-present flag without copying an image.
    let png = std::mem::take(&mut obs.png);
    obs.sanitize();
    let mut safety = obs.clone();
    if !png.is_empty() {
        safety.png.push(1);
    }
    obs.title.clear();
    obs.elements
        .retain(|e| region.contains(e) && e.role != "OCR");
    obs.png = png;
    obs.safety_tree = Some(Box::new(safety));
    Ok(obs)
}

/// Preserve the coordinate system used by the control IDs. Round inward
/// at every edge and discard the resampling fringe of a reduced screenshot.
pub(super) fn mask(r: &Region, rgba: &mut [u8], w: usize, h: usize) -> Result<()> {
    r.validate()?;
    ensure!(
        w > 0 && h > 0 && w <= 4096 && h <= 4096 && rgba.len() == w * h * 4,
        "Invalid image size"
    );
    let span = |start: u32, count: u32, extent: u32, size: usize| {
        let edge = usize::from(size < extent as usize) * 2;
        let lo = (start as usize * size).div_ceil(extent as usize) + edge;
        let hi = ((start + count) as usize * size / extent as usize).saturating_sub(edge);
        lo..hi
    };
    let x = span(r.x, r.width, r.display_width, w);
    let y = span(r.y, r.height, r.display_height, h);
    ensure!(
        !x.is_empty() && !y.is_empty(),
        "Draw a larger frame for a picture"
    );
    for (i, row) in rgba.chunks_exact_mut(w * 4).enumerate() {
        if !y.contains(&i) {
            row.fill(0);
        } else {
            row[..x.start * 4].fill(0);
            row[x.end * 4..].fill(0);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Action, Element, Mode, WindowFrame};

    fn fixture() -> (Observation, Region) {
        let button = |id, x, label: &str| Element {
            id,
            x,
            y: 38,
            w: 20,
            h: 12,
            role: "Button".into(),
            label: label.into(),
            ..Default::default()
        };
        let mut obs = Observation {
            app: "Editor".into(),
            window: 1,
            title: "Private Notes".into(),
            width: 128,
            height: 96,
            frame: Some(WindowFrame {
                x: 0,
                y: 0,
                w: 128,
                h: 96,
                display: 7,
            }),
            elements: vec![
                button(1, 4, "CAPTCHA"),
                button(2, 27, "straddles"),
                button(3, 52, "Print"),
            ],
            fingerprint: 789,
            ..Default::default()
        };
        let r = Region::window(&obs)
            .unwrap()
            .select(31, 27, 60, 40)
            .unwrap();
        obs.region = Some(r);
        (obs, r)
    }

    #[test]
    fn provider_tree_excludes_private_controls_while_policy_keeps_them() {
        let (mut original, r) = fixture();
        original.png = vec![9, 8, 7];
        let obs = restrict(original, &r).unwrap();
        assert_eq!(obs.elements.len(), 1);
        assert_eq!(obs.elements[0].id, 3);
        assert!(obs.title.is_empty());
        let safety = obs.safety_view();
        assert_eq!(safety.title, "Private Notes");
        assert_eq!(safety.elements.len(), 3);
        assert_eq!(safety.fingerprint, obs.fingerprint);
        assert_eq!(obs.png, [9, 8, 7]);
        assert_eq!(safety.png, [1]);
        let click = Action::Click { id: 3 };
        r.authorize(&click, &obs).unwrap();
        assert!(
            Policy::default()
                .authorize(&click, safety, Mode::Control)
                .is_err()
        );
    }

    #[test]
    fn png_clips_badges_and_erases_rgb_even_under_transparency() {
        let (obs, r) = fixture();
        let mut pixels = vec![125; 128 * 96 * 4];
        let png = crate::mark_png(&obs, &mut pixels, 128, 96).unwrap();
        let mut decoder = png::Decoder::new(&png[..]).read_info().unwrap();
        let mut decoded = vec![0; decoder.output_buffer_size()];
        decoder.next_frame(&mut decoded).unwrap();
        for (i, pixel) in decoded.as_chunks::<4>().0.iter().enumerate() {
            if !(31..91).contains(&(i % 128)) || !(27..67).contains(&(i / 128)) {
                assert_eq!(pixel, &[0; 4]);
            }
        }
        // The partly overlapping control gets no badge inside the frame.
        assert_eq!(decoded[(30 * 128 + 32) * 4], 125);
        let mut reduced = vec![1; 64 * 48 * 4];
        mask(&r, &mut reduced, 64, 48).unwrap();
        assert_eq!(reduced[(19 * 64 + 16) * 4], 0);
        assert_eq!(reduced[(19 * 64 + 19) * 4], 1);
        assert_eq!(reduced[(19 * 64 + 45) * 4], 0);
    }
}
