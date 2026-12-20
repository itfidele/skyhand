//! Local selection metadata follows the task through IPC. Never serialize a
//! screenshot, control label or window title with the selection.
use crate::{Action, Element, Observation, WindowFrame};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub window: u64,
    pub frame: WindowFrame,
    pub display_width: u32,
    pub display_height: u32,
    document: u64,
}

fn document(obs: &Observation) -> u64 {
    let mut hash = DefaultHasher::new();
    (&obs.app, &obs.title).hash(&mut hash);
    hash.finish()
}

impl Region {
    /// Initial extent for a picker. The UI can only narrow this rectangle.
    pub fn window(obs: &Observation) -> Result<Self> {
        let frame = obs.frame.context("Cannot verify this window’s bounds")?;
        ensure!(
            frame.x >= 0 && frame.y >= 0,
            "Keep the whole window on the primary display"
        );
        ensure!(
            !obs.partial,
            "Could not verify all controls. Choose a smaller window."
        );
        ensure!(
            !obs.secure && !obs.elements.iter().any(|e| e.secure),
            "Choose a window without protected fields"
        );
        let region = Self {
            x: frame.x as u32,
            y: frame.y as u32,
            width: frame.w,
            height: frame.h,
            window: obs.window,
            frame,
            display_width: obs.width,
            display_height: obs.height,
            document: document(obs),
        };
        region.verify(obs)?;
        Ok(region)
    }

    pub fn select(self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        self.validate()?;
        let selected = Self {
            x,
            y,
            width,
            height,
            ..self
        };
        selected.validate()?;
        ensure!(
            x >= self.x
                && y >= self.y
                && x + width <= self.x + self.width
                && y + height <= self.y + self.height,
            "Keep the selection inside the window"
        );
        Ok(selected)
    }

    pub fn validate(&self) -> Result<()> {
        let f = self.frame;
        ensure!(
            self.window != 0
                && f.display != 0
                && f.x >= 0
                && f.y >= 0
                && (1..=32767).contains(&self.display_width)
                && (1..=32767).contains(&self.display_height)
                && f.w > 0
                && f.h > 0
                && (f.x as u32)
                    .checked_add(f.w)
                    .is_some_and(|v| v <= self.display_width)
                && (f.y as u32)
                    .checked_add(f.h)
                    .is_some_and(|v| v <= self.display_height),
            "Keep the whole window on a supported display"
        );
        ensure!(
            self.width >= 8
                && self.height >= 8
                && self.x >= f.x as u32
                && self.y >= f.y as u32
                && self
                    .x
                    .checked_add(self.width)
                    .is_some_and(|v| v <= f.x as u32 + f.w)
                && self
                    .y
                    .checked_add(self.height)
                    .is_some_and(|v| v <= f.y as u32 + f.h),
            "Draw a larger frame inside the selected window"
        );
        Ok(())
    }

    fn same_window(&self, obs: &Observation) -> bool {
        obs.window == self.window
            && obs.frame == Some(self.frame)
            && (obs.width, obs.height) == (self.display_width, self.display_height)
            && !obs.secure
            && !obs.partial
            && !obs.elements.iter().any(|e| e.secure)
    }

    /// Compare with the original, unredacted native read before using pixels.
    pub fn verify(&self, obs: &Observation) -> Result<()> {
        self.validate()?;
        ensure!(
            self.same_window(obs) && document(obs) == self.document,
            "The selected window changed or cannot be verified. Draw a new frame."
        );
        Ok(())
    }

    pub fn contains(&self, e: &Element) -> bool {
        !e.secure
            && e.id > 0
            && e.w > 0
            && e.h > 0
            && i64::from(e.x) >= i64::from(self.x)
            && i64::from(e.y) >= i64::from(self.y)
            && i64::from(e.x) + i64::from(e.w) <= i64::from(self.x) + i64::from(self.width)
            && i64::from(e.y) + i64::from(e.h) <= i64::from(self.y) + i64::from(self.height)
    }

    /// This narrows the ordinary policy. It never grants permission by itself.
    pub fn authorize(&self, action: &Action, obs: &Observation) -> Result<()> {
        self.validate()?;
        ensure!(
            obs.region == Some(*self) && self.same_window(obs),
            "Refresh the selected frame before continuing"
        );
        let target = |id| -> Result<()> {
            let e = obs.element(id)?;
            let safety = obs.safety_view();
            let mut native = safety.elements.iter().filter(|e| e.id == id);
            ensure!(
                self.contains(e)
                    && e.role != "OCR"
                    && self.same_window(safety)
                    && safety.fingerprint == obs.fingerprint
                    && native.next() == Some(e)
                    && native.next().is_none()
                    && obs.elements.iter().filter(|e| e.id == id).count() == 1,
                "Choose a verified control fully inside the frame"
            );
            Ok(())
        };
        match action {
            Action::Click { id } | Action::Point { id, .. } | Action::Answer { id, .. } => {
                target(*id)
            }
            Action::Annotate { steps, .. } => steps.iter().try_for_each(|s| target(s.id)),
            Action::WaitForChange {}
            | Action::Screenshot {}
            | Action::Done { .. }
            | Action::Clarify { .. } => Ok(()),
            _ => anyhow::bail!("That action cannot be limited to the selected frame"),
        }
    }
}

impl Observation {
    /// Keep the complete local context for policy checks and native dispatch.
    pub fn safety_view(&self) -> &Self {
        self.safety_tree.as_deref().unwrap_or(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Observation, Region) {
        let mut obs = Observation {
            app: "Editor".into(),
            title: "Draft 456".into(),
            window: 3,
            frame: Some(WindowFrame {
                x: 50,
                y: 100,
                w: 300,
                h: 250,
                display: 2,
            }),
            width: 800,
            height: 600,
            elements: vec![
                Element {
                    id: 4,
                    x: 85,
                    y: 106,
                    w: 40,
                    h: 21,
                    role: "Button".into(),
                    ..Default::default()
                },
                Element {
                    id: 8,
                    x: 295,
                    y: 112,
                    w: 40,
                    h: 20,
                    role: "Button".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let region = Region::window(&obs)
            .unwrap()
            .select(85, 106, 120, 60)
            .unwrap();
        obs.region = Some(region);
        (obs, region)
    }

    #[test]
    fn ipc_round_trip_hides_titles_and_checks_geometry() {
        let (obs, r) = sample();
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("Draft 456"));
        let decoded: Region = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, r);
        decoded.verify(&obs).unwrap();
        let mut malformed = serde_json::to_value(r).unwrap();
        malformed["extra"] = true.into();
        assert!(serde_json::from_value::<Region>(malformed).is_err());
        assert!(Region { x: u32::MAX, ..r }.validate().is_err());
        assert!(
            Region {
                height: u32::MAX,
                ..r
            }
            .validate()
            .is_err()
        );
        assert!(Region { window: 0, ..r }.validate().is_err());
        assert!(r.select(55, 120, 100, 30).is_err());
        assert!(r.select(85, 106, 120, 7).is_err());
        let mut edits = vec![obs; 9];
        edits[0].frame = None;
        edits[1].frame.as_mut().unwrap().x += 1;
        edits[2].frame.as_mut().unwrap().display += 1;
        edits[3].height += 1;
        edits[4].window += 1;
        edits[5].title.clear();
        edits[6].app.clear();
        edits[7].partial = true;
        edits[8].elements[1].secure = true;
        for altered in edits {
            assert!(decoded.verify(&altered).is_err());
        }
    }

    #[test]
    fn only_wholly_contained_controls_can_be_addressed() {
        let (mut obs, region) = sample();
        let click = Action::Click { id: 4 };
        region.authorize(&click, &obs).unwrap();
        let mut duplicate = obs.clone();
        duplicate.elements[1].id = 4;
        obs.safety_tree = Some(Box::new(duplicate));
        assert!(region.authorize(&click, &obs).is_err());
        obs.safety_tree = None;
        region.authorize(&Action::Screenshot {}, &obs).unwrap();
        for action in [
            Action::Click { id: 8 },
            Action::Point {
                id: 8,
                caption: "outside".into(),
            },
            Action::Annotate {
                steps: vec![crate::annotation::Step {
                    id: 8,
                    shape: Default::default(),
                    caption: "outside".into(),
                }],
                style: Default::default(),
            },
            Action::TypeText {
                text: "Text".into(),
            },
            Action::Key {
                key: "enter".into(),
            },
            Action::OpenApp {
                name: "Notes".into(),
            },
            Action::WebSearch {
                query: "query".into(),
            },
            Action::Scroll { dy: 100 },
            Action::UseSkill {
                name: "other".into(),
            },
            Action::ListTools {
                server: "other".into(),
            },
            Action::UseTool {
                server: "other".into(),
                tool: "send".into(),
                input: serde_json::json!({}),
            },
        ] {
            assert!(region.authorize(&action, &obs).is_err(), "{action:?}");
        }
        obs.elements[0].x -= 1;
        assert!(region.authorize(&click, &obs).is_err());
        obs.elements[0].x += 1;
        obs.elements[0].w = u32::MAX;
        assert!(region.authorize(&click, &obs).is_err());
        obs.elements[0].w = 12;
        obs.elements[0].role = "OCR".into();
        assert!(region.authorize(&click, &obs).is_err());
        obs.elements[0].role = "Button".into();
        obs.region = None;
        assert!(region.authorize(&click, &obs).is_err());
    }

    #[test]
    fn ipc_metadata_and_local_policy_context_are_never_in_a_model_observation() {
        let (mut obs, _) = sample();
        obs.safety_tree = Some(Box::new(obs.clone()));
        obs.title.clear();
        obs.elements.clear();
        let text = serde_json::to_string(&obs).unwrap();
        assert!(!text.contains("Draft 456"));
        assert!(!text.contains("safety_tree"));
        assert!(!text.contains("region"));
        assert!(!text.contains("frame"));
        assert!(!text.contains("window"));
    }
}
