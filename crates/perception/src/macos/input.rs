//! AXFocusedUIElement is the app's first responder. Some applications omit
//! AXFocused on that control or expose it outside a truncated children list.
use super::{
    attribute, ax_bounds, ax_secure, ax_text, ax_window, ax_window_key, checked_name, frontmost,
    is_secure, label, owned_by, window_frame,
};
use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_application_services::AXUIElement;
use objc2_core_foundation::{CFBoolean, CFString, CGRect};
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
    if !owned_by(field, pid) {
        return None;
    }
    let role = ax_text(field, "AXRole");
    if !ax_text_role(&role) || is_secure(field, &role) {
        return None;
    }
    input_bounds(win, field)?;
    Some(crate::window_key(pid as u32, field))
}

/// Called only after checking the role and security of the responder.
fn input_bounds(win: &AXUIElement, field: &AXUIElement) -> Option<CGRect> {
    let owner = match attribute(field, "AXWindow").ok()? {
        Some(win) => win,
        None => attribute(field, "AXTopLevelUIElement").ok()??,
    };
    let bounds = ax_bounds(field)?;
    if owner.downcast_ref::<AXUIElement>()? != win || !CGRectIntersectsRect(ax_bounds(win)?, bounds)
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
    Some(bounds)
}

/// Compare UTF-16 units directly. The regular AX label is trimmed, combines
/// several attributes and stops at 180 characters, so it cannot prove a match.
fn exact_value(value: &CFString, text: &str) -> bool {
    let length = value.length();
    length as usize == text.encode_utf16().count()
        && (0..length)
            // SAFETY: every index is within the immutable CFString.
            .map(|i| unsafe { value.character_at_index(i) })
            .eq(text.encode_utf16())
}

pub(crate) fn focused_value_matches(
    obs: &Observation,
    expected: &Element,
    text: &str,
) -> Result<bool> {
    const CHANGED: &str = "The focused field changed before submission";
    let key = obs.focused_control.context("Missing input identity")?;
    autoreleasepool(|_| {
        let (pid, app) = frontmost()?;
        ensure!(app == obs.app, CHANGED);
        // SAFETY: this is the frontmost app's PID and a bounded timeout
        // on a newly created handle owned here.
        let ax = unsafe { AXUIElement::new_application(pid) };
        unsafe { ax.set_messaging_timeout(0.2) };
        let win = ax_window(&ax).context(CHANGED)?;
        ensure!(ax_window_key(pid, &win) == obs.window, CHANGED);
        let current = || -> Result<_> {
            ensure!(
                frontmost()?.0 == pid
                    && ax_window(&ax).as_deref() == Some(&*win)
                    && window_frame(&win) == obs.frame
                    && ax_text(&win, "AXTitle") == obs.title,
                CHANGED
            );
            let field = attribute(&ax, "AXFocusedUIElement")?
                .and_then(|v| v.downcast::<AXUIElement>().ok())
                .context(CHANGED)?;
            ensure!(
                owned_by(&field, pid)
                    && crate::window_key(pid as u32, &*field) == key
                    && ax_text(&field, "AXRole") == expected.role
                    && !is_secure(&field, &expected.role),
                CHANGED
            );
            let rect = input_bounds(&win, &field).context(CHANGED)?;
            ensure!(
                (
                    rect.origin.x.round() as i32,
                    rect.origin.y.round() as i32,
                    rect.size.width.round() as u32,
                    rect.size.height.round() as u32
                ) == (expected.x, expected.y, expected.w, expected.h),
                CHANGED
            );
            Ok(field)
        };
        let field = current()?;
        let matches = exact_value(
            attribute(&field, "AXValue")?
                .as_deref()
                .and_then(|value| value.downcast_ref::<CFString>())
                .context("The focused field does not expose its text")?,
            text,
        );
        ensure!(current()? == field, CHANGED);
        Ok(matches)
    })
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
    let role = ax_text(field, "AXRole");
    let Some(name) = checked_name(field, &role) else {
        obs.secure = true;
        return Ok(());
    };
    if before.is_some_and(|old| old != field) {
        return Ok(());
    }
    if !ax_text_role(&role) || !owned_by(field, pid) {
        return Ok(());
    }
    let Some(rect) = input_bounds(win, field) else {
        return Ok(());
    };
    let key = crate::window_key(pid as u32, field);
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
    let responder = Element {
        id: 0,
        label: label(field, &role, name),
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

    #[test]
    fn search_submission_requires_the_exact_unicode_value() {
        let text = format!("{} Café 🗞️", "x".repeat(190));
        assert!(exact_value(&CFString::from_str(&text), &text));
        for different in [
            text[..180].to_string(),
            format!("{text} "),
            format!(" {text}"),
            text.to_lowercase(),
            text.replace('é', "e\u{301}"),
            format!("{text} [extra]"),
        ] {
            assert!(!exact_value(&CFString::from_str(&different), &text));
        }
    }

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
