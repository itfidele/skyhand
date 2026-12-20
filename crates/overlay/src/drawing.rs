//! Shared, display-relative geometry. Only the final stroke and text rendering
//! depends on AppKit, GDI or X11.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    Element,
    annotation::{Shape, Step, Style, color},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Drawing {
    target: [i32; 4],
    step: Step,
    number: usize,
    total: usize,
    style: Style,
}

pub(super) struct Scene {
    pub strokes: Vec<Vec<[i32; 2]>>,
    pub label: [i32; 4],
    pub lines: Vec<String>,
    pub text: [u8; 3],
    pub background: [u8; 3],
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut line = String::new();
    let mut lines = Vec::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let size = |c: char| if u32::from(c) > 0x2ff { 2 } else { 1 };
        let n = word.chars().map(size).sum::<usize>();
        if used > 0 && used + n + 1 > width {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        if used > 0 {
            line.push(' ');
            used += 1;
        }
        for c in word.chars() {
            if used + size(c) > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(c);
            used += size(c);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Shared by guides and answers. The caller places its own caption, so
/// it determines which way a horizontal or vertical arrow should point.
pub(super) fn strokes(
    shape: &Shape,
    [x, y, r, b]: [i32; 4],
    scale: f64,
    arrow: impl FnOnce() -> ([i32; 2], [i32; 2]),
) -> Vec<Vec<[i32; 2]>> {
    let px = |v: i32| (f64::from(v) * scale).round() as i32;
    let (cx, cy) = ((x + r) / 2, (y + b) / 2);
    match shape {
        Shape::Circle => {
            let rx = f64::from(r - x) / 2. + f64::from(px(7));
            let ry = f64::from(b - y) / 2. + f64::from(px(7));
            vec![
                (0..=96)
                    .map(|i| {
                        let t = std::f64::consts::TAU * f64::from(i) / 96.;
                        [
                            cx + (rx * t.cos()).round() as i32,
                            cy + (ry * t.sin()).round() as i32,
                        ]
                    })
                    .collect(),
            ]
        }
        Shape::Rectangle => {
            let (x, y, r, b) = (x - px(5), y - px(5), r + px(5), b + px(5));
            vec![vec![[x, y], [r, y], [r, b], [x, b], [x, y]]]
        }
        Shape::Arrow => {
            let (tail, tip) = arrow();
            let head = |axis: usize, n: i32| {
                let sign = (tip[axis] - tail[axis]).signum();
                if sign == 0 {
                    tip[axis] + n * px(10)
                } else {
                    tip[axis] - sign * px(13)
                }
            };
            vec![
                vec![tail, tip],
                vec![[head(0, -1), head(1, -1)], tip, [head(0, 1), head(1, 1)]],
            ]
        }
        Shape::Path { points } => vec![
            points
                .iter()
                .map(|[u, v]| {
                    [
                        x + i32::from(*u) * (r - x) / 100,
                        y + i32::from(*v) * (b - y) / 100,
                    ]
                })
                .collect(),
        ],
    }
}

impl Drawing {
    pub fn new(el: &Element, step: &Step, index: usize, total: usize, style: &Style) -> Self {
        Self {
            target: [
                el.x,
                el.y,
                el.x.saturating_add_unsigned(el.w),
                el.y.saturating_add_unsigned(el.h),
            ],
            step: step.clone(),
            number: index + 1,
            total,
            style: style.clone(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.step.validate()?;
        skyhand_core::response::check(&self.step.caption)?;
        self.style.validate()?;
        ensure!(
            (1..=12).contains(&self.total) && (1..=self.total).contains(&self.number),
            "Invalid tutorial step"
        );
        Ok(())
    }

    pub fn layout(&self, width: i32, height: i32, scale: f64) -> Result<Scene> {
        self.validate()?;
        ensure!(
            (320..=32767).contains(&width)
                && (240..=32767).contains(&height)
                && (1.0..=4.0).contains(&scale),
            "Unsupported display"
        );
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let [x, y, r, b] = self.target;
        let (x, y, r, b) = (x.max(0), y.max(0), r.min(width), b.min(height));
        ensure!(x < r && y < b, "Tutorial target outside display");
        let (cx, cy) = ((x + r) / 2, (y + b) / 2);
        let caption = format!("{} / {}   {}", self.number, self.total, self.step.caption);
        let limit = (px(484)).min(width - px(24));
        let columns = ((limit - px(32)) / px(9)).max(4);
        let lines = wrap(&caption, columns as usize);
        let length = lines
            .iter()
            .map(|s| {
                s.chars()
                    .map(|c| if c.is_ascii() { 1 } else { 2 })
                    .sum::<i32>()
            })
            .max()
            .unwrap_or(0);
        let w = (length * px(9) + px(32)).min(limit);
        let h = px(20) * lines.len() as i32 + px(16);
        ensure!(h <= height - px(16), "Caption too tall for the display");
        let left = (cx - w / 2).clamp(px(8), width - w - px(8));
        let gap = if self.step.shape == Shape::Arrow {
            px(62)
        } else {
            px(17)
        };
        let above = y >= gap + h + px(8) || (b + gap + h > height - px(8) && cy > height / 2);
        let top = if above { y - gap - h } else { b + gap };
        let top = top.clamp(px(8), height - h - px(8));
        let strokes = strokes(&self.step.shape, [x, y, r, b], scale, || {
            let tail = if above { top + h + px(5) } else { top - px(5) };
            let tip = if above {
                (y - px(4)).max(tail + px(26))
            } else {
                (b + px(4)).min(tail - px(26))
            };
            ([cx, tail], [cx, tip])
        });
        let ink = self.style.text.as_deref().and_then(color);
        let bright = |[red, green, blue]: [u8; 3]| {
            299 * i32::from(red) + 587 * i32::from(green) + 114 * i32::from(blue) > 147_000
        };
        let background = self
            .style
            .background
            .as_deref()
            .and_then(color)
            .unwrap_or_else(|| {
                if ink.is_some_and(|rgb| !bright(rgb)) {
                    [255; 3]
                } else {
                    [6, 16, 37]
                }
            });
        let text = ink.unwrap_or_else(|| if bright(background) { [0; 3] } else { [255; 3] });
        Ok(Scene {
            strokes,
            label: [left, top, w, h],
            lines,
            text,
            background,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_stay_on_screen_and_paths_remain_relative() {
        for shape in [
            Shape::Circle,
            Shape::Rectangle,
            Shape::Arrow,
            Shape::Path {
                points: vec![[0, 0], [100, 100]],
            },
        ] {
            for (x, y) in [(0, 0), (1250, 690), (600, 4), (235, 612)] {
                let el = Element {
                    id: 1,
                    x,
                    y,
                    w: 30,
                    h: 30,
                    ..Default::default()
                };
                let step = Step {
                    id: 1,
                    caption: "Find the settings button at the edge of the screen".into(),
                    shape: shape.clone(),
                };
                let d = Drawing::new(
                    &el,
                    &step,
                    1,
                    4,
                    &Style {
                        background: Some("white".into()),
                        text: None,
                    },
                );
                let scene = d.layout(1280, 720, 1.).unwrap();
                let [l, t, w, h] = scene.label;
                assert!(l > 0 && t > 0 && l + w < 1280 && t + h < 720);
                assert!(scene.lines[0].starts_with("2 / 4"));
                assert_eq!(scene.text, [0; 3]);
                if matches!(shape, Shape::Path { .. }) {
                    assert_eq!(scene.strokes[0], vec![[x, y], [x + 30, y + 30]]);
                }
            }
        }
    }
}
