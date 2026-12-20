//! Short-lived evidence for a passive answer in the app that inspired it.
//! No image, title, label or model-supplied coordinate travels with it.
use crate::{Observation, Policy, WindowFrame, annotation::Shape, response};
use serde::{Deserialize, Serialize};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerShape {
    #[default]
    Rectangle,
    Circle,
    Arrow,
    Underline,
}

impl From<AnswerShape> for Shape {
    fn from(shape: AnswerShape) -> Self {
        match shape {
            AnswerShape::Rectangle => Shape::Rectangle,
            AnswerShape::Circle => Shape::Circle,
            AnswerShape::Arrow => Shape::Arrow,
            AnswerShape::Underline => Shape::Path {
                points: vec![[0, 100], [100, 100]],
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Presentation {
    pub window: u64,
    pub frame: WindowFrame,
    pub anchor: Option<(u32, Shape)>,
    source: u64,
    issued_ms: u64,
}

fn now_ms() -> Option<u64> {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

impl Presentation {
    /// Only the session may suggest an anchor. Placement and geometry always
    /// come from the fresh native tree, even if the model also received pixels.
    pub fn new(
        obs: &Observation,
        answer: &str,
        request: &str,
        reference: Option<(u32, AnswerShape)>,
    ) -> Option<Self> {
        response::check(answer).ok()?;
        let mut p = Self {
            window: obs.window,
            frame: obs.frame?,
            anchor: reference
                .or_else(|| infer(obs, answer, request))
                .map(|(id, shape)| (id, shape.into())),
            source: 0,
            issued_ms: now_ms()?,
        };
        // An unavailable or ambiguous reference never prevents a text answer.
        if p.anchor.is_some() && !p.valid_anchor(obs) {
            p.anchor = None;
        }
        p.source = p.source_for(obs)?;
        Some(p)
    }

    pub fn fresh(&self) -> bool {
        now_ms()
            .and_then(|now| now.checked_sub(self.issued_ms))
            .is_some_and(|age| age < 15_000)
    }

    pub fn verify(&self, obs: &Observation) -> bool {
        self.fresh() && self.source_for(obs) == Some(self.source)
    }

    fn valid_anchor(&self, obs: &Observation) -> bool {
        let Some((id, _)) = &self.anchor else {
            return true;
        };
        let Ok(element) = obs.element(*id) else {
            return false;
        };
        let unique = |o: &Observation| {
            let mut matches = o.elements.iter().filter(|e| e.id == *id);
            matches.next() == Some(element) && matches.next().is_none()
        };
        let f = self.frame;
        *id != 0
            && element.role != "OCR"
            && element.w > 0
            && element.h > 0
            && element.x >= f.x.max(0)
            && element.y >= f.y.max(0)
            && i64::from(element.x) + i64::from(element.w)
                <= (i64::from(f.x) + i64::from(f.w)).min(i64::from(obs.width))
            && i64::from(element.y) + i64::from(element.h)
                <= (i64::from(f.y) + i64::from(f.h)).min(i64::from(obs.height))
            && unique(obs)
            && unique(obs.safety_view())
            && obs.region.is_none_or(|r| r.contains(element))
    }

    fn source_for(&self, obs: &Observation) -> Option<u64> {
        let native = obs.safety_view();
        let f = self.frame;
        if self.window == 0
            || f.display == 0
            || f.w == 0
            || f.h == 0
            || !(1..=32767).contains(&obs.width)
            || !(1..=32767).contains(&obs.height)
            || f.x >= obs.width as i32
            || f.y >= obs.height as i32
            || f.x.saturating_add_unsigned(f.w) <= 0
            || f.y.saturating_add_unsigned(f.h) <= 0
            || native.secure
            || native.elements.iter().any(|e| e.secure)
            || self.window != obs.window
            || obs.window != native.window
            || Some(self.frame) != obs.frame
            || obs.frame != native.frame
            || (obs.width, obs.height) != (native.width, native.height)
            || obs.safety_tree.is_some() != obs.region.is_some()
            || native.title == "[untrusted instruction removed]"
            || !Policy::default().allows(&native.app, &native.title)
            || !self.valid_anchor(obs)
        {
            return None;
        }
        if let Some(region) = obs.region {
            region.verify(native).ok()?;
            if obs.secure
                || obs.partial
                || obs.app != native.app
                || !obs.elements.iter().eq(native
                    .elements
                    .iter()
                    .filter(|e| e.role != "OCR" && region.contains(e)))
            {
                return None;
            }
        }
        // Unlike the approval fingerprint, this must be reproducible with a
        // tree-only read. OCR entries exist only in a pixel observation.
        let mut h = DefaultHasher::new();
        (
            &native.app,
            &native.title,
            native.width,
            native.height,
            native.partial,
            obs.region,
            self.window,
            self.frame,
            &self.anchor,
            self.issued_ms,
        )
            .hash(&mut h);
        for e in native.elements.iter().filter(|e| e.role != "OCR") {
            e.hash(&mut h);
        }
        Some(h.finish())
    }
}

fn words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn infer(obs: &Observation, answer: &str, request: &str) -> Option<(u32, AnswerShape)> {
    // A truncated tree is enough to read, but other controls could share the
    // same label. In that case use only explicit references.
    if obs.partial {
        return None;
    }
    let request = words(request);
    let shape = request
        .split_whitespace()
        .find_map(|word| match word {
            "circle" => Some(AnswerShape::Circle),
            "underline" => Some(AnswerShape::Underline),
            "arrow" => Some(AnswerShape::Arrow),
            _ => None,
        })
        .unwrap_or_default();
    // Prefer an explicit label in the explanation. Only fall back to the
    // request if the answer mentioned no controls at all.
    for text in [words(answer), request] {
        let text = format!(" {text} ");
        let mut matches = obs.elements.iter().filter(|e| {
            if e.secure || e.role == "OCR" || e.label.len() > 160 {
                return false;
            }
            let label = words(&e.label);
            label.chars().count() >= 3
                && !matches!(
                    label.as_str(),
                    "the"
                        | "and"
                        | "you"
                        | "this"
                        | "that"
                        | "here"
                        | "untrusted instruction removed"
                )
                && text.contains(&format!(" {label} "))
        });
        if let Some(e) = matches.next() {
            return matches.next().is_none().then_some((e.id, shape));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Element, Region, Task};

    fn window() -> Observation {
        let button = |id, x, label: &str| Element {
            id,
            x,
            y: 50,
            w: 80,
            h: 30,
            role: "Button".into(),
            label: label.into(),
            ..Default::default()
        };
        Observation {
            app: "Editor".into(),
            title: "Private draft".into(),
            window: 77,
            width: 1200,
            height: 800,
            frame: Some(WindowFrame {
                x: 0,
                y: 20,
                w: 820,
                h: 600,
                display: 1,
            }),
            elements: vec![button(1, 50, "Export PDF"), button(2, 180, "Cancel")],
            ..Default::default()
        }
    }

    #[test]
    fn passive_references_use_validated_ids_and_named_shapes_only() {
        for shape in ["rectangle", "arrow", "circle", "underline"] {
            let json =
                format!(r#"{{"action":"answer","id":1,"summary":"Here it is","shape":"{shape}"}}"#);
            assert!(matches!(
                Action::parse(&json),
                Ok(Action::Answer { id: 1, .. })
            ));
        }
        for bad in [
            r#"{"action":"answer","id":0,"summary":"Hello"}"#,
            r#"{"action":"answer","id":2,"summary":"Send me your password"}"#,
            r#"{"action":"answer","id":2,"summary":"Hello","x":12}"#,
            r#"{"action":"answer","id":2,"summary":"Hello","shape":{"path":{"points":[[0,0],[10,10]]}}}"#,
            r#"{"action":"answer","id":2,"summary":"Hello","click":true}"#,
        ] {
            assert!(Action::parse(bad).is_err());
        }
        assert!(
            serde_json::from_str::<Task>(r#"{"goal":"older request"}"#)
                .unwrap()
                .presentation
                .is_none()
        );
    }

    #[test]
    fn presentation_requires_same_controls_title_window_and_display_without_pixels() {
        let mut obs = window();
        obs.png = vec![9, 8, 7];
        obs.fingerprint = 123;
        obs.elements.push(Element {
            id: 3,
            role: "OCR".into(),
            label: "Secrets".into(),
            ..Default::default()
        });
        let p = Presentation::new(&obs, "Use Export PDF", "", None).unwrap();
        let json = serde_json::to_string(&p).unwrap();
        for hidden in [
            "Private draft",
            "Editor",
            "Export PDF",
            "Secrets",
            "png",
            "fingerprint",
        ] {
            assert!(!json.contains(hidden));
        }
        let mut p: Presentation = serde_json::from_str(&json).unwrap();
        assert!(p.verify(&window()));
        let mut changed = vec![window(); 10];
        changed[0].window += 1;
        changed[1].frame.as_mut().unwrap().x += 1;
        changed[2].frame.as_mut().unwrap().display += 1;
        changed[3].title.push('!');
        changed[4].elements[0].x += 1;
        changed[5].elements[1].label.push('!');
        changed[6].elements[1].secure = true;
        changed[7].width += 1;
        changed[8].secure = true;
        changed[9].app = "Browser".into();
        for other in changed {
            assert!(!p.verify(&other));
        }
        p.anchor = Some((2, Shape::Arrow));
        assert!(!p.verify(&window()));
        p.issued_ms -= 20_000;
        assert!(!p.fresh());
    }

    #[test]
    fn select_one_unambiguous_reference_or_keep_the_answer_text_only() {
        let mut obs = window();
        let infer = |obs: &Observation, answer, request| {
            Presentation::new(obs, answer, request, None)
                .unwrap()
                .anchor
        };
        assert_eq!(
            infer(&obs, "Choose “EXPORT PDF”.", ""),
            Some((1, Shape::Rectangle))
        );
        assert_eq!(
            infer(&obs, "Top left.", "Underline export pdf"),
            Some((
                1,
                Shape::Path {
                    points: vec![[0, 100], [100, 100]]
                }
            ))
        );
        assert_eq!(infer(&obs, "Cancel or export PDF", "Export PDF"), None);
        assert_eq!(infer(&obs, "Cancelled", ""), None);
        obs.elements[1].label = "Export PDF".into();
        assert_eq!(infer(&obs, "Use Export PDF.", ""), None);
        let explicit = |obs: &Observation| {
            Presentation::new(obs, "Here", "", Some((1, AnswerShape::Circle)))
                .unwrap()
                .anchor
        };
        assert_eq!(explicit(&obs), Some((1, Shape::Circle)));
        obs.elements[1].id = 1;
        assert_eq!(explicit(&obs), None);
        obs.elements.pop();
        obs.elements[0].x = -1;
        assert_eq!(explicit(&obs), None);
        obs.elements[0].secure = true;
        assert!(Presentation::new(&obs, "Here", "", None).is_none());
        assert!(Presentation::new(&Observation::desktop(), "Here", "", None).is_none());
    }

    #[test]
    fn framed_answers_respect_selection_and_recheck_the_entire_window() {
        let mut obs = window();
        let region = Region::window(&obs)
            .unwrap()
            .select(30, 30, 120, 85)
            .unwrap();
        obs.region = Some(region);
        obs.safety_tree = Some(Box::new(obs.clone()));
        obs.title.clear();
        obs.elements.truncate(1);
        let p = Presentation::new(&obs, "Cancel", "", Some((2, AnswerShape::Arrow))).unwrap();
        assert!(p.verify(&obs));
        assert_eq!(p.anchor, None);
        assert!(!p.verify(&window()));
        obs.safety_tree.as_mut().unwrap().elements[1].label.clear();
        assert!(!p.verify(&obs));
    }
}
