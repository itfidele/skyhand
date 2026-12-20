//! One pointer sample per observation, in the controls' coordinate system.
//! Native backends also check which window actually owns this point. Motion
//! must not invalidate an approval or count as a change in the UI.
use skyhand_core::{Observation, Pointer};

pub(super) fn locate(obs: &Observation, x: i32, y: i32) -> Option<Pointer> {
    let frame = obs.frame?;
    let inside = |left: i32, top: i32, w: u32, h: u32| {
        x >= left && y >= top && x.abs_diff(left) < w && y.abs_diff(top) < h
    };
    if obs.secure
        || obs.window == 0
        || !inside(0, 0, obs.width, obs.height)
        || !inside(frame.x, frame.y, frame.w, frame.h)
        || obs
            .region
            .is_some_and(|r| !inside(r.x as i32, r.y as i32, r.width, r.height))
    {
        return None;
    }
    let hits = obs.elements.iter().filter(|e| inside(e.x, e.y, e.w, e.h));
    if hits.clone().any(|e| e.secure) {
        return None;
    }
    // Text labels can sit inside a field or button. Ignore static children
    // and containers, and leave the ID unset if controls overlap.
    let mut controls = hits.filter(|e| {
        e.id != 0
            && obs.region.is_none_or(|r| r.contains(e))
            && matches!(
                e.role.as_str(),
                "AXTextField"
                    | "AXTextArea"
                    | "AXComboBox"
                    | "AXSearchField"
                    | "AXButton"
                    | "AXPopUpButton"
                    | "AXMenuButton"
                    | "AXLink"
                    | "AXCheckBox"
                    | "AXRadioButton"
                    | "AXSwitch"
                    | "AXMenuItem"
                    | "button"
                    | "push button"
                    | "toggle button"
                    | "link"
                    | "hyperlink"
                    | "check box"
                    | "radio button"
                    | "switch"
                    | "menu item"
            )
    });
    let target = controls
        .next()
        .filter(|_| controls.next().is_none())
        .map(|e| e.id);
    Some(Pointer { x, y, target })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Element, Region, WindowFrame};

    fn screen() -> Observation {
        let element = |id, role: &str, x, focused| Element {
            id,
            x,
            y: 30,
            w: 100,
            h: 24,
            role: role.into(),
            focused,
            ..Default::default()
        };
        Observation {
            window: 1,
            width: 600,
            height: 400,
            frame: Some(WindowFrame {
                x: 40,
                y: 20,
                w: 400,
                h: 300,
                display: 1,
            }),
            elements: vec![
                element(1, "AXTextField", 50, true),
                element(2, "AXSearchField", 180, false),
                element(3, "AXStaticText", 180, false),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn pointing_is_context_only_and_does_not_move_focus_or_change_the_fingerprint() {
        let mut obs = screen();
        let fingerprint = crate::fingerprint(&obs, &[]);
        obs.pointer = locate(&obs, 180, 30);
        assert_eq!(obs.pointer.unwrap().target, Some(2));
        assert_eq!(obs.focused_element().unwrap().id, 1);
        assert_eq!(crate::fingerprint(&obs, &[]), fingerprint);
        assert_eq!(locate(&obs, 280, 30).unwrap().target, None);
        assert_eq!(locate(&obs, 180, 54).unwrap().target, None);
        obs.elements[2].role = "AXButton".into();
        assert_eq!(locate(&obs, 180, 30).unwrap().target, None);
        obs.elements[2].focused = true;
        assert!(obs.focused_element().is_none());
    }

    #[test]
    fn never_report_protected_or_out_of_scope_pointer_data() {
        let mut obs = screen();
        assert!(locate(&obs, 39, 30).is_none());
        assert!(locate(&obs, 440, 30).is_none());
        assert!(locate(&obs, 50, 320).is_none());
        let r = Region::window(&obs).unwrap();
        obs.region = Some(r.select(180, 30, 100, 24).unwrap());
        assert!(locate(&obs, 50, 30).is_none());
        assert!(obs.focused_element().is_none());
        assert_eq!(locate(&obs, 190, 30).unwrap().target, Some(2));
        obs.region = Some(r.select(185, 30, 95, 24).unwrap());
        assert_eq!(locate(&obs, 190, 30).unwrap().target, None);
        obs.region = None;
        obs.elements[2].secure = true;
        assert!(locate(&obs, 190, 30).is_none());
        obs.secure = true;
        assert!(locate(&obs, 50, 30).is_none());
        assert!(obs.focused_element().is_none());
    }
}
