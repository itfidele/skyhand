//! AXFocusedUIElement is the app's first responder. Some applications omit
//! AXFocused on that control or expose it outside a truncated children list.
use super::{attribute, ax_bounds, ax_secure, ax_text, label, owned_by};
use anyhow::{Result, ensure};
use objc2_application_services::AXUIElement;
use objc2_core_foundation::CFBoolean;
use objc2_core_graphics::CGRectIntersectsRect;
use skyhand_core::{Element, Observation};

pub fn ax_text_role(role: &str) -> bool {
    matches!(
        role,
        "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
    )
}

/// Verify ownership even for a field that was reached directly, outside the
/// tree. An explicit read-only or disabled response overrides the role.
pub fn ax_input_key(pid: i32, win: &AXUIElement, field: &AXUIElement) -> Option<u64> {
    if !owned_by(field, pid) || !ax_text_role(&ax_text(field, "AXRole")) || ax_secure(field) {
        return None;
    }
    let owner = match attribute(field, "AXWindow").ok()? {
        Some(win) => win,
        None => attribute(field, "AXTopLevelUIElement").ok()??,
    };
    if owner.downcast_ref::<AXUIElement>()? != win
        || !CGRectIntersectsRect(ax_bounds(win)?, ax_bounds(field)?)
    {
        return None;
    }
    for name in ["AXEnabled", "AXEditable"] {
        if let Some(value) = attribute(field, name).ok()?
            && !value.downcast_ref::<CFBoolean>()?.as_bool()
        {
            return None;
        }
    }
    Some(crate::window_key(pid as u32, field))
}

pub(super) fn confirm(
    obs: &mut Observation,
    pid: i32,
    app: &AXUIElement,
    win: &AXUIElement,
    before: Option<&AXUIElement>,
) -> Result<()> {
    let after = attribute(app, "AXFocusedUIElement")?;
    let Some(value) = after.as_deref() else {
        return Ok(());
    };
    let Some(field) = value.downcast_ref::<AXUIElement>() else {
        obs.secure = true;
        return Ok(());
    };
    if ax_secure(field) {
        obs.secure = true;
        return Ok(());
    }
    if before.is_some_and(|old| old != field) {
        return Ok(());
    }
    let Some(key) = ax_input_key(pid, win, field) else {
        return Ok(());
    };
    if before.is_none() {
        // During activation the window can arrive before its responder.
        // Require a second matching read before accepting late focus.
        std::thread::sleep(std::time::Duration::from_millis(25));
        let again = attribute(app, "AXFocusedUIElement")?;
        ensure!(
            again
                .as_deref()
                .and_then(|el| el.downcast_ref::<AXUIElement>())
                == Some(field)
                && !ax_secure(field),
            "Input changed during inspection"
        );
    }
    let Some(rect) = ax_bounds(field) else {
        return Ok(());
    };
    let role = ax_text(field, "AXRole");
    let responder = Element {
        id: 0,
        label: label(field, &role),
        role,
        x: rect.origin.x.round() as i32,
        y: rect.origin.y.round() as i32,
        w: rect.size.width.round() as u32,
        h: rect.size.height.round() as u32,
        focused: true,
        secure: false,
    };
    reconcile(obs, key, responder);
    Ok(())
}

fn reconcile(obs: &mut Observation, key: u64, mut responder: Element) {
    if obs.secure
        || responder.secure
        || !ax_text_role(&responder.role)
        || responder.w == 0
        || responder.h == 0
    {
        return;
    }
    // The window's own AXFocused flag describes activation. Its verified
    // first responder is the keyboard target. Any other focused control is
    // conflicting evidence, even if it is not an editable field.
    let root_active = obs
        .elements
        .first()
        .is_some_and(|el| el.id == 1 && el.role == "AXWindow" && el.focused && !el.secure);
    let mut found = None;
    for (idx, el) in obs.elements.iter().enumerate() {
        if (el.x, el.y, el.w, el.h) == (responder.x, responder.y, responder.w, responder.h)
            && ax_text_role(&el.role)
        {
            if found.is_some()
                || el.secure
                || el.label != responder.label
                || el.role != responder.role
            {
                return;
            }
            found = Some(idx);
        } else if el.focused && !(idx == 0 && root_active) {
            return;
        }
    }
    if root_active {
        obs.elements[0].focused = false;
    }
    if let Some(idx) = found {
        obs.elements[idx].focused = true;
    } else {
        responder.id = obs.elements.len() as u32 + 1;
        obs.elements.push(responder);
    }
    obs.focused_control = Some(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search() -> Element {
        Element {
            role: "AXSearchField".into(),
            label: "Search".into(),
            x: 10,
            y: 20,
            w: 90,
            h: 30,
            focused: true,
            ..Default::default()
        }
    }

    #[test]
    fn first_responder_fills_in_a_missing_focus_flag_without_changing_ids() {
        let mut obs = Observation {
            elements: vec![Element {
                id: 7,
                focused: false,
                ..search()
            }],
            ..Default::default()
        };
        reconcile(&mut obs, 41, search());
        assert_eq!(obs.elements.len(), 1);
        assert!(obs.element(7).unwrap().focused);
        assert_eq!(obs.focused_control, Some(41));
        let fingerprint = crate::fingerprint(&obs, &[]);
        obs.focused_control = Some(42);
        assert_ne!(fingerprint, crate::fingerprint(&obs, &[]));
    }

    #[test]
    fn direct_responder_can_complete_a_partial_tree_without_enabling_capture() {
        let mut obs = Observation {
            window: 5,
            partial: true,
            ..Default::default()
        };
        reconcile(&mut obs, 72, search());
        assert!(obs.element(1).unwrap().focused);
        assert_eq!(obs.focused_control, Some(72));
        assert!(crate::allow_capture(&obs).is_err());
    }

    #[test]
    fn active_window_and_keyboard_responder_are_not_two_input_targets() {
        let mut obs = Observation {
            elements: vec![Element {
                id: 1,
                role: "AXWindow".into(),
                focused: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        reconcile(&mut obs, 31, search());
        assert!(!obs.element(1).unwrap().focused);
        assert!(obs.element(2).unwrap().focused);
        assert_eq!(obs.focused_control, Some(31));
    }

    #[test]
    fn ambiguous_secure_or_changed_controls_cannot_become_verified() {
        for elements in [
            vec![search(), search()],
            vec![Element {
                id: 1,
                role: "AXButton".into(),
                ..search()
            }],
            vec![Element { x: 200, ..search() }],
            vec![Element {
                label: "Another field".into(),
                ..search()
            }],
            vec![Element {
                secure: true,
                ..search()
            }],
        ] {
            let mut obs = Observation {
                elements,
                ..Default::default()
            };
            reconcile(&mut obs, 20, search());
            assert_eq!(obs.focused_control, None);
        }
        for field in [
            Element {
                secure: true,
                ..search()
            },
            Element {
                role: "AXButton".into(),
                ..search()
            },
            Element { w: 0, ..search() },
        ] {
            let mut obs = Observation::default();
            reconcile(&mut obs, 20, field);
            assert!(obs.elements.is_empty() && obs.focused_control.is_none());
        }
    }
}
