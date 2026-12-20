//! Position answer text in a gap in the foreground window's accessibility
//! tree. The renderer only gets the answer and anonymous display geometry.
use crate::drawing;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    Action, Observation, Policy,
    annotation::{Shape, Step},
    response,
};

const NO_ROOM: &str = "No clear space for the answer in this window";

// Half-open desktop coordinates, always clipped before serializing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
struct Rect(i32, i32, i32, i32);

impl Rect {
    fn bounds(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self(
            x,
            y,
            x.saturating_add_unsigned(w),
            y.saturating_add_unsigned(h),
        )
    }

    fn clip(self, r: Self) -> Option<Self> {
        let Self(x, y, right, bottom) = self;
        let v = Self(x.max(r.0), y.max(r.1), right.min(r.2), bottom.min(r.3));
        (v.0 < v.2 && v.1 < v.3).then_some(v)
    }

    fn pad(self, d: i32) -> Self {
        Self(self.0 - d, self.1 - d, self.2 + d, self.3 + d)
    }

    fn width(self) -> i32 {
        self.2 - self.0
    }
    fn height(self) -> i32 {
        self.3 - self.1
    }

    /// Trace the four arcs clockwise. Join the ends along the straight part
    /// of the top edge so line caps don't make a visible notch at a corner.
    fn rounded(self, radius: i32) -> Vec<[i32; 2]> {
        let r = radius.min(self.width() / 2).min(self.height() / 2);
        // Oversampling a small arc on an integer grid makes visible kinks.
        let steps = (r / 3).clamp(2, 8);
        let start = [(self.0 + self.2) / 2, self.1];
        let mut path = vec![start];
        for (cx, cy, quarter) in [
            (self.2 - r, self.1 + r, -1),
            (self.2 - r, self.3 - r, 0),
            (self.0 + r, self.3 - r, 1),
            (self.0 + r, self.1 + r, 2),
        ] {
            for step in 0..=steps {
                let angle = std::f64::consts::FRAC_PI_2
                    * (f64::from(quarter) + f64::from(step) / f64::from(steps));
                path.push([
                    cx + (f64::from(r) * angle.cos()).round() as i32,
                    cy + (f64::from(r) * angle.sin()).round() as i32,
                ]);
            }
        }
        path.push(start);
        path.dedup();
        path
    }

    /// A short arrow points inward from the side nearest the answer.
    fn arrow(self, label: Self, scale: f64) -> ([i32; 2], [i32; 2]) {
        let x = (self.0 + self.2) / 2;
        let y = (self.1 + self.3) / 2;
        let stem = (43. * scale).round() as i32;
        let gap = (5. * scale).round() as i32;
        let dx = (label.0 - self.2).max(self.0 - label.2);
        let dy = (label.1 - self.3).max(self.1 - label.3);
        if dx >= dy && label.0 >= self.2 {
            ([self.2 + stem, y], [self.2 + gap, y])
        } else if dx >= dy {
            ([self.0 - stem, y], [self.0 - gap, y])
        } else if label.1 >= self.3 {
            ([x, self.3 + stem], [x, self.3 + gap])
        } else {
            ([x, self.1 - stem], [x, self.1 - gap])
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answer {
    display: [i32; 2],
    window: Rect,
    target: Option<(Rect, Shape)>,
    occupied: Vec<Rect>,
    text: String,
}

pub(super) struct Scene {
    pub strokes: Vec<Vec<[i32; 2]>>,
    pub pointer: Option<[i32; 2]>,
    pub label: [i32; 4],
    pub lines: Vec<String>,
    pub font_size: i32,
    pub line_height: i32,
}

/// Include the white outline, stars and shadow of the native arrow. The
/// passthrough surface on X11 must also contain this whole set of pixels.
pub(super) fn pointer_bounds([x, y]: [i32; 2], scale: f64) -> [i32; 4] {
    let px = |n: i32| (f64::from(n) * scale).ceil() as i32;
    [x - px(4), y - px(12), x + px(40), y + px(32)]
}

impl Answer {
    pub fn new(obs: &Observation, anchor: Option<(u32, Shape)>, text: &str) -> Result<Self> {
        let f = obs.frame.context("Missing window bounds")?;
        let tree = obs.safety_view();
        ensure!(
            obs.window != 0
                && f.display != 0
                && obs.region.is_some() == obs.safety_tree.is_some()
                && obs.window == tree.window
                && obs.frame == tree.frame
                && (obs.width, obs.height) == (tree.width, tree.height)
                && !tree.secure
                && !tree.elements.iter().any(|e| e.secure)
                && tree.title != "[untrusted instruction removed]"
                && Policy::default().allows(&tree.app, &tree.title),
            "Cannot verify the answer window"
        );
        // An ordinary window can straddle the screen edge or have a partial
        // tree. A user selection always needs a complete matching observation.
        let display = [i32::try_from(obs.width)?, i32::try_from(obs.height)?];
        let window = Rect::bounds(f.x, f.y, f.w, f.h)
            .clip(Rect(0, 0, display[0], display[1]))
            .context(NO_ROOM)?;
        let target = if let Some((id, shape)) = anchor {
            let e = obs.element(id)?;
            ensure!(
                id != 0
                    && e.role != "OCR"
                    && obs.elements.iter().filter(|v| v.id == id).count() == 1,
                "Choose one verified target"
            );
            if let Some(region) = &obs.region {
                region.authorize(
                    &Action::Point {
                        id,
                        caption: String::new(),
                    },
                    obs,
                )?;
            }
            Some((Rect::bounds(e.x, e.y, e.w, e.h), shape))
        } else {
            None
        };
        let mut occupied = Vec::new();
        for e in &tree.elements {
            let Some(rect) = Rect::bounds(e.x, e.y, e.w, e.h).clip(window) else {
                continue;
            };
            // A root, web area or layout group can enclose all its child
            // controls and all the whitespace between them.
            if matches!(
                e.role.to_ascii_lowercase().as_str(),
                "axwindow"
                    | "window"
                    | "frame"
                    | "axwebarea"
                    | "document web"
                    | "axscrollarea"
                    | "axgroup"
                    | "group"
                    | "panel"
                    | "pane"
                    | "document"
                    | "scroll pane"
            ) {
                continue;
            }
            occupied.push(rect);
        }
        if let Some(r) = obs.region {
            r.verify(tree)?;
            ensure!(
                !obs.secure
                    && !obs.partial
                    && obs.app == tree.app
                    && obs.elements.iter().eq(tree
                        .elements
                        .iter()
                        .filter(|e| e.role != "OCR" && r.contains(e))),
                "Cannot verify the selection"
            );
            occupied.push(Rect::bounds(r.x as i32, r.y as i32, r.width, r.height));
        }
        occupied.sort_unstable_by_key(|r| (r.0, r.1, r.2, r.3));
        occupied.dedup();
        let answer = Self {
            display,
            window,
            target,
            occupied,
            text: text.to_owned(),
        };
        answer.validate()?;
        Ok(answer)
    }

    pub fn validate(&self) -> Result<()> {
        response::check(&self.text)?;
        let [w, h] = self.display;
        ensure!(
            (320..=32767).contains(&w)
                && (240..=32767).contains(&h)
                && self.window.clip(Rect(0, 0, w, h)) == Some(self.window)
                && self.occupied.len() <= 641
                && self
                    .occupied
                    .iter()
                    .all(|&r| r.clip(self.window) == Some(r)),
            "Invalid answer geometry"
        );
        if let Some((rect, shape)) = &self.target {
            ensure!(
                rect.clip(self.window) == Some(*rect),
                "Target outside the visible window"
            );
            Step {
                id: 1,
                caption: "Answer".into(),
                shape: shape.clone(),
            }
            .validate()?;
        }
        Ok(())
    }

    /// The arrow points up and left. Keep its tip on the right or lower
    /// edge of the highlight, never on an unrelated gap in the window.
    fn pointer(&self, label: Rect, badge: Rect, scale: f64) -> Option<[i32; 2]> {
        let (target, shape) = self.target.as_ref()?;
        let &Rect(x, y, r, b) = target;
        let px = |n: i32| (f64::from(n) * scale).round() as i32;
        let arrow = (*shape == Shape::Arrow).then(|| {
            let ([a, b], [c, d]) = target.arrow(label, scale);
            Rect(a.min(c), b.min(d), a.max(c), b.max(d)).pad(px(14))
        });
        let right = r + px(8);
        let below = b + px(16);
        [
            [right, (y + b) / 2],
            [(x + r) / 2, below],
            [right, b],
            [right, y],
            [r, below],
            [x, below],
        ]
        .into_iter()
        .find(|&tip| {
            let [l, t, r, b] = pointer_bounds(tip, scale);
            let sprite = Rect(l, t, r, b);
            sprite.clip(self.window) == Some(sprite)
                && sprite.clip(label.pad(px(4))).is_none()
                && sprite.clip(badge).is_none()
                && arrow.is_none_or(|area| sprite.clip(area).is_none())
                && self
                    .occupied
                    .iter()
                    .all(|rect| sprite.clip(*rect).is_none())
        })
    }

    pub fn layout(&self, width: i32, height: i32, scale: f64) -> Result<Scene> {
        self.validate()?;
        ensure!(
            self.display == [width, height] && (1.0..=4.0).contains(&scale),
            "Answer display changed"
        );
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let area = self.window.pad(-px(20));
        let badge = Rect(width / 2 - px(120), 0, width / 2 + px(120), px(128));
        let mut avoid: Vec<_> = self.occupied.iter().map(|r| r.pad(px(10))).collect();
        avoid.push(badge);
        let mut preferred = area.0 + area.width() * 3 / 5;
        let mut center = area.1 + area.height() * 2 / 5;
        if let Some((r, shape)) = &self.target {
            let gap = if *shape == Shape::Arrow { 54 } else { 24 };
            avoid.push(r.pad(px(gap)));
            preferred = r.2 + px(gap.max(46));
            center = (r.1 + r.3) / 2;
        }
        avoid.sort_unstable_by_key(|r| r.0);

        // Try generously spaced text first. The fallback is the full answer
        // in the bar, never a clipped sentence or an obscured control.
        let mut best = None;
        for (font, leading, max_width) in
            [(20, 31, 550), (20, 31, 408), (18, 28, 330), (18, 28, 240)]
        {
            let font_size = px(font);
            let line_height = px(leading);
            let limit = px(max_width).min(area.width());
            if limit < px(96) {
                continue;
            }
            let Some((lines, w)) = wrap(&self.text, font_size, limit) else {
                continue;
            };
            let h = line_height * lines.len() as i32;
            let desired = preferred.min(area.2 - w);
            let Some((distance, rect)) = nearest(area, &avoid, w, h, desired, center - h / 2)
            else {
                continue;
            };
            let cost = distance + px(52) * lines.len() as i32 + px((20 - font) * 42);
            if best.as_ref().is_none_or(|(previous, _)| cost < *previous) {
                let mut strokes = Vec::new();
                if let Some((target, shape)) = &self.target {
                    let &Rect(x, y, r, b) = target;
                    strokes = if *shape == Shape::Rectangle {
                        let outline = target.pad(px(5)).clip(self.window).context(NO_ROOM)?;
                        vec![outline.rounded(px(12))]
                    } else {
                        drawing::strokes(shape, [x, y, r, b], scale, || target.arrow(rect, scale))
                    };
                    for [x, y] in strokes.iter_mut().flatten() {
                        *x = (*x).clamp(self.window.0, self.window.2 - 1);
                        *y = (*y).clamp(self.window.1, self.window.3 - 1);
                    }
                }
                best = Some((
                    cost,
                    Scene {
                        strokes,
                        pointer: self.pointer(rect, badge, scale),
                        label: [rect.0, rect.1, w, h],
                        lines,
                        font_size,
                        line_height,
                    },
                ));
            }
        }
        best.map(|(_, scene)| scene).context(NO_ROOM)
    }
}

/// For a fixed text size, the best free position is either at the preferred
/// height or flush against the edge of an obstacle. At each such height,
/// merge the occupied horizontal intervals and try the nearest gap.
fn nearest(area: Rect, avoid: &[Rect], w: i32, h: i32, x: i32, y: i32) -> Option<(i32, Rect)> {
    if w > area.width() || h > area.height() {
        return None;
    }
    let mut best = None;
    let mut rows = vec![y.clamp(area.1, area.3 - h)];
    rows.extend(avoid.iter().flat_map(|r| [r.1 - h, r.3]));
    rows.sort_unstable();
    rows.dedup();
    for top in rows {
        if top < area.1 || top + h > area.3 {
            continue;
        }
        let mut gap = |left: i32, right: i32| {
            if right - left >= w {
                let l = x.clamp(left, right - w);
                let cost = (x - l).abs() + (top - y).abs() * 2;
                if best.is_none_or(|(previous, _)| cost < previous) {
                    best = Some((cost, Rect(l, top, l + w, top + h)));
                }
            }
        };
        let mut start = area.0;
        for &Rect(l, t, r, b) in avoid {
            if t >= top + h || b <= top || r <= start {
                continue;
            }
            gap(start, l.min(area.2));
            start = r;
            if start + w > area.2 {
                break;
            }
        }
        gap(start, area.2);
    }
    best
}

// Native renderers use different system fonts. Estimate widths conservatively
// in hundredths of an em and leave a small allowance for font substitution.
fn wrap(text: &str, font: i32, limit: i32) -> Option<(Vec<String>, i32)> {
    let mut lines = Vec::new();
    let mut longest = 0;
    let cap = (limit - font) * 100 / font;
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split_whitespace() {
            let width = |c: char| match c {
                'i' | 'j' | 'l' | 'I' | 't' | 'f' | '.' | ',' | ':' | ';' | '!' | '\'' | '|' => 35,
                'm' | 'w' | 'M' | 'W' | '@' | '%' => 100,
                'A'..='Z' => 78,
                _ if c.is_ascii() => 60,
                _ => 110,
            };
            let n = word.chars().map(width).sum::<i32>();
            if !line.is_empty() && used + 34 + n > cap {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if !line.is_empty() {
                line.push(' ');
                used += 34;
            }
            for c in word.chars() {
                if used + width(c) > cap {
                    if line.is_empty() {
                        return None;
                    }
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push(c);
                used += width(c);
                longest = longest.max(used);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.len() > 8 {
            return None;
        }
    }
    Some((lines, (longest * font + 99) / 100 + font))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Element, Region, WindowFrame};

    fn control(id: u32, role: &str, x: i32, y: i32, w: u32, h: u32) -> Element {
        Element {
            id,
            role: role.into(),
            label: "private label".into(),
            x,
            y,
            w,
            h,
            ..Default::default()
        }
    }

    fn page() -> Observation {
        Observation {
            window: 9,
            app: "private app".into(),
            title: "private title".into(),
            width: 1440,
            height: 900,
            frame: Some(WindowFrame {
                x: 10,
                y: 20,
                w: 1400,
                h: 844,
                display: 1,
            }),
            elements: vec![
                control(1, "AXWindow", 10, 20, 1400, 844),
                control(2, "AXStaticText", 70, 245, 690, 114),
                control(3, "AXList", 68, 420, 710, 400),
            ],
            png: vec![231; 100],
            ..Default::default()
        }
    }

    fn bounds(scene: &Scene) -> Rect {
        let [x, y, w, h] = scene.label;
        Rect(x, y, x + w, y + h)
    }

    #[test]
    fn pointer_stays_beside_the_highlight_and_clear_of_text_at_each_scale() {
        let mut obs = page();
        obs.elements[2].y = 500;
        for scale in [1., 1.25, 2.] {
            for shape in [Shape::Rectangle, Shape::Arrow, Shape::Circle] {
                let answer = Answer::new(&obs, Some((2, shape)), "Here").unwrap();
                let scene = answer.layout(1440, 900, scale).unwrap();
                let tip = scene.pointer.unwrap();
                let [l, t, r, b] = pointer_bounds(tip, scale);
                let sprite = Rect(l, t, r, b);
                let target = answer.target.as_ref().unwrap().0;
                assert!(sprite.clip(target.pad((20. * scale) as i32)).is_some());
                assert_eq!(sprite.clip(answer.window), Some(sprite));
                assert!(sprite.clip(bounds(&scene)).is_none());
                assert!(answer.occupied.iter().all(|r| sprite.clip(*r).is_none()));
            }
        }
    }

    #[test]
    fn crowded_highlight_keeps_its_outline_without_an_unrelated_pointer() {
        let mut obs = page();
        obs.elements.push(control(4, "Button", 760, 200, 120, 230));
        obs.elements.push(control(5, "Button", 10, 359, 750, 61));
        let answer = Answer::new(&obs, Some((2, Shape::Rectangle)), "Here").unwrap();
        let scene = answer.layout(1440, 900, 1.).unwrap();
        assert!(!scene.strokes.is_empty());
        assert!(scene.pointer.is_none());
    }

    #[test]
    fn places_the_whole_answer_beside_the_result_without_sending_page_data() {
        let text = "Google shows the current time in Washington, DC:\n1:44 AM EST, Sunday, December 20, 2026\nRelated time-zone questions appear below";
        let answer = Answer::new(&page(), Some((2, Shape::Rectangle)), text).unwrap();
        let encoded = serde_json::to_string(&answer).unwrap();
        assert!(!encoded.contains("private") && !encoded.contains("231,231"));
        let received: Answer = serde_json::from_str(&encoded).unwrap();
        let scene = received.layout(1440, 900, 1.).unwrap();
        assert_eq!(scene.lines.join("\n"), text);
        assert_eq!((scene.font_size, scene.line_height), (20, 31));
        let rect = bounds(&scene);
        assert!(rect.0 > 760 && rect.1 < 302 && rect.3 > 302);
        assert_eq!(rect.clip(answer.window), Some(rect));
        assert!(received.occupied.iter().all(|r| rect.clip(*r).is_none()));
        let outline = &scene.strokes[0];
        assert_eq!(outline.first(), outline.last());
        assert!(outline.contains(&[77, 240]) && outline.contains(&[65, 252]));
        assert!(!outline.contains(&[65, 240]));
    }

    #[test]
    fn avoids_the_selected_region_and_controls_outside_the_crop() {
        let mut obs = page();
        let choice = Region::window(&obs)
            .unwrap()
            .select(40, 190, 760, 210)
            .unwrap();
        obs.elements.push(control(4, "Button", 810, 190, 600, 650));
        obs.region = Some(choice);
        obs.safety_tree = Some(Box::new(obs.clone()));
        obs.elements.retain(|e| choice.contains(e));
        let answer = Answer::new(&obs, None, "The time is shown here.").unwrap();
        let scene = answer.layout(1440, 900, 1.).unwrap();
        assert!(scene.strokes.is_empty());
        assert!(bounds(&scene).clip(Rect(40, 190, 1410, 400)).is_none());
        assert!(bounds(&scene).clip(Rect(810, 190, 1410, 840)).is_none());
        assert!(bounds(&scene).clip(Rect(600, 0, 840, 128)).is_none());
        obs.partial = true;
        assert!(Answer::new(&obs, None, "Hi").is_err());
        obs.partial = false;
        obs.elements.push(control(4, "Button", 810, 190, 600, 650));
        assert!(Answer::new(&obs, Some((4, Shape::Circle)), "Here").is_err());
    }

    #[test]
    fn scales_type_and_strokes_but_never_rescales_native_bounds() {
        for scale in [1., 1.25, 2.] {
            let scene = Answer::new(&page(), Some((2, Shape::Arrow)), "Here")
                .unwrap()
                .layout(1440, 900, scale)
                .unwrap();
            assert_eq!(scene.font_size, (20. * scale).round() as i32);
            assert_eq!(scene.line_height, (31. * scale).round() as i32);
            assert_eq!(
                scene.strokes[0][1],
                [760 + (5. * scale).round() as i32, 302]
            );
            assert!(scene.strokes[0][0][0] > scene.strokes[0][1][0]);
            assert!(scene.label[0] > scene.strokes[0][0][0]);
            let rectangle = Answer::new(&page(), Some((2, Shape::Rectangle)), "Here")
                .unwrap()
                .layout(1440, 900, scale)
                .unwrap();
            let pad = (5. * scale).round() as i32;
            let radius = (12. * scale).round() as i32;
            let (x, y) = (70 - pad, 245 - pad);
            let outline = &rectangle.strokes[0];
            assert!(outline.contains(&[x + radius, y]) && outline.contains(&[x, y + radius]));
            assert!(!outline.contains(&[x, y]));
        }
        let underline = Shape::Path {
            points: vec![[0, 100], [100, 100]],
        };
        let scene = Answer::new(&page(), Some((2, underline)), "Here")
            .unwrap()
            .layout(1440, 900, 1.)
            .unwrap();
        assert_eq!(scene.strokes[0], [[70, 359], [760, 359]]);
    }

    #[test]
    fn clips_partial_browser_windows_but_requires_the_whole_target() {
        let mut obs = page();
        obs.partial = true;
        obs.frame.as_mut().unwrap().x = -160;
        obs.frame.as_mut().unwrap().y = -24;
        let answer = Answer::new(&obs, Some((2, Shape::Rectangle)), "Here").unwrap();
        assert_eq!(answer.window, Rect(0, 0, 1240, 820));
        let scene = answer.layout(1440, 900, 1.).unwrap();
        assert_eq!(bounds(&scene).clip(answer.window), Some(bounds(&scene)));
        obs.elements[1].x = -1;
        assert!(Answer::new(&obs, Some((2, Shape::Rectangle)), "Here").is_err());
        assert!(Answer::new(&obs, None, "Here").is_ok());
        obs.frame.as_mut().unwrap().x = -1400;
        assert!(Answer::new(&obs, None, "Here").is_err());
        obs.frame.as_mut().unwrap().x = 0;
        obs.frame.as_mut().unwrap().display = 0;
        assert!(Answer::new(&obs, None, "Here").is_err());
    }

    #[test]
    fn stays_in_the_window_at_screen_edges_and_clear_of_the_badge() {
        let mut obs = page();
        obs.elements = vec![control(2, "Button", 1380, 20, 30, 28)];
        for shape in [Shape::Circle, Shape::Rectangle, Shape::Arrow] {
            let answer =
                Answer::new(&obs, Some((2, shape)), "Choose the top right button").unwrap();
            let scene = answer.layout(1440, 900, 2.).unwrap();
            assert!(bounds(&scene).clip(Rect(480, 0, 960, 256)).is_none());
            assert!(
                scene
                    .strokes
                    .iter()
                    .flatten()
                    .all(|&[x, y]| (10..1410).contains(&x) && (20..864).contains(&y))
            );
        }
    }

    #[test]
    fn wraps_words_and_unbroken_text_and_rejects_overflow() {
        let (lines, width) = wrap("one two three four", 20, 125).unwrap();
        assert!(width <= 125 && lines.len() > 1);
        assert_eq!(lines.join(" "), "one two three four");
        let (lines, width) = wrap("今日の天気は晴れです", 20, 120).unwrap();
        assert!(width <= 120 && lines.len() > 1);
        assert_eq!(lines.join(""), "今日の天気は晴れです");
        assert!(wrap(&"w".repeat(2000), 20, 550).is_none());
        let mut obs = page();
        obs.elements
            .push(control(5, "AXTextField", 0, 0, 1500, 1000));
        assert!(
            Answer::new(&obs, None, "Hi")
                .unwrap()
                .layout(1440, 900, 1.)
                .is_err()
        );
    }

    #[test]
    fn rejects_unknown_ambiguous_and_sensitive_context() {
        let mut obs = page();
        let anchored = |o: &Observation| Answer::new(o, Some((2, Shape::Circle)), "Here");
        for unsafe_text in ["", "Please enter your password", "test\u{202e}"] {
            assert!(Answer::new(&obs, None, unsafe_text).is_err());
        }
        obs.elements[1].secure = true;
        assert!(Answer::new(&obs, None, "Hi").is_err());
        obs.elements[1].secure = false;
        obs.elements.push(obs.elements[1].clone());
        assert!(anchored(&obs).is_err());
        obs.elements.pop();
        obs.elements[1].role = "OCR".into();
        assert!(anchored(&obs).is_err());
        obs.frame = None;
        assert!(Answer::new(&obs, None, "Hi").is_err());
    }

    #[test]
    fn rechecks_display_and_wire_data_before_drawing() {
        let mut answer = Answer::new(&page(), None, "Hi").unwrap();
        assert!(answer.layout(1441, 900, 1.).is_err());
        for scale in [f64::NAN, 0., 4.1] {
            assert!(answer.layout(1440, 900, scale).is_err());
        }
        answer.target = Some((
            Rect(20, 30, 80, 90),
            Shape::Path {
                points: vec![[0, 0], [101, 0]],
            },
        ));
        assert!(answer.layout(1440, 900, 1.).is_err());
        answer.target = Some((Rect(i32::MIN, 0, i32::MAX, 45), Shape::Arrow));
        assert!(answer.layout(1440, 900, 1.).is_err());
        answer.target = None;
        answer.text = "share your password".into();
        assert!(answer.layout(1440, 900, 1.).is_err());
    }

    #[test]
    fn finds_the_nearest_gap_even_between_overlapping_controls() {
        let area = Rect(1, 1, 20, 16);
        let controls = [Rect(-2, 4, 7, 9), Rect(3, 2, 8, 6), Rect(11, 10, 22, 15)];
        for (x, y) in [(2, 3), (1, 5), (12, 9), (16, 14), (22, -1)] {
            for (w, h) in [(3, 4), (5, 2), (7, 3), (15, 10)] {
                // A small brute-force reference for the interval sweep.
                let expected = (1..=16 - h)
                    .flat_map(|t| (1..=20 - w).map(move |l| Rect(l, t, l + w, t + h)))
                    .filter(|r| controls.iter().all(|c| r.clip(*c).is_none()))
                    .map(|r| (r.0 - x).abs() + 2 * (r.1 - y).abs())
                    .min();
                assert_eq!(nearest(area, &controls, w, h, x, y).map(|v| v.0), expected);
            }
        }
    }
}
