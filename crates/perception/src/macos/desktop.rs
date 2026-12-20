//! A live desktop grant binds a fixed set of window-server numbers to their
//! owners and accessibility identities. Titles and frames are checked afresh
//! on every read. The grant itself retains no titles, controls or images.
use super::{
    attribute, ax_bounds, ax_secure, ax_text,
    capture::{self, Window},
    front_window, running, skyhand, tree,
};
use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSApplicationActivationPolicy;
use objc2_application_services::AXUIElement;
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFString, CFType, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGMainDisplayID, CGRectIntersection, CGRectIntersectsRect,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerPID, kCGWindowSharingState,
};
use skyhand_core::{Observation, Policy};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desktop {
    display: u32,
    // CGWindowID -> (PID, accessibility window identity)
    windows: BTreeMap<u32, (i32, u64)>,
}

struct Checked {
    grant: Desktop,
    targets: Vec<Window>,
    active: Observation,
}

impl Desktop {
    /// Select visible, regular windows on this display without acquiring pixels.
    pub fn select(policy: &Policy) -> Result<Self> {
        ensure!(
            objc2::available!(macos = 14.2),
            "Desktop sharing needs macOS 14.2 or later"
        );
        autoreleasepool(|_| Ok(Checked::read(policy, None)?.grant))
    }

    pub fn contains(&self, id: u64) -> bool {
        id != 0 && self.windows.values().any(|&(_, key)| key == id)
    }

    /// Only the current window supplies accessibility data and marker IDs.
    /// Never run OCR on a composite image, where unrelated windows may overlap.
    pub fn observe(&self, policy: &Policy) -> Result<Observation> {
        autoreleasepool(|_| {
            let before = Checked::read(policy, Some(self))?;
            let (w, h) = crate::compact_size(before.active.width, before.active.height);
            let image = capture::selected(self.display, before.targets.clone(), w, h)?;
            let after = Checked::read(policy, Some(self))?;
            ensure!(
                before.targets == after.targets
                    && before.active.window == after.active.window
                    && (before.active.width, before.active.height)
                        == (after.active.width, after.active.height),
                "Desktop changed during capture"
            );
            let mut obs = after.active;
            let mut rgba = capture::rgba(&image, w, h)?;
            obs.fingerprint = crate::fingerprint(&obs, &rgba);
            obs.png = crate::mark_png(&obs, &mut rgba, w, h)?;
            ensure!(
                front_window()? == obs.window,
                "Focus changed during capture"
            );
            Ok(obs)
        })
    }
}

impl Checked {
    fn read(policy: &Policy, previous: Option<&Desktop>) -> Result<Self> {
        let display = CGMainDisplayID();
        let bounds = CGDisplayBounds(display);
        let active = front_window()?;
        if let Some(grant) = previous {
            ensure!(
                display == grant.display && grant.contains(active),
                "Switch to a selected window"
            );
        }
        let windows = visible(bounds)?;
        let checked = windows.into_iter().filter_map(|window| {
            let number = window.number?;
            if let Some(grant) = previous
                && grant.windows.get(&number)?.0 != window.pid
            {
                return None;
            }
            let obs = inspect(&window, bounds, active, policy).ok()?;
            Some((window, obs))
        });
        let result = Self::collect(display, active, policy, previous, checked)?;
        ensure!(
            front_window()? == active && CGMainDisplayID() == display,
            "Focus changed during inspection"
        );
        Ok(result)
    }

    fn collect(
        display: u32,
        active: u64,
        policy: &Policy,
        previous: Option<&Desktop>,
        checked: impl Iterator<Item = (Window, Observation)>,
    ) -> Result<Self> {
        let mut grant = Desktop {
            display,
            windows: BTreeMap::new(),
        };
        let mut targets = vec![];
        let mut focused = None;
        for (window, obs) in checked {
            let Some(id) = window.number else { continue };
            if id == 0
                || window.pid <= 0
                || window.title.is_empty()
                || window.title != obs.title
                || !policy.allows(&obs.app, &obs.title)
                || crate::allow_capture(&obs).is_err()
            {
                continue;
            }
            if let Some(old) = previous
                && !old.windows.contains_key(&id)
            {
                continue;
            }
            ensure!(
                !grant.contains(obs.window) && !grant.windows.contains_key(&id),
                "Ambiguous desktop window"
            );
            grant.windows.insert(id, (window.pid, obs.window));
            targets.push(window);
            if obs.window == active {
                focused = Some(obs);
            }
        }
        ensure!(
            previous.is_none_or(|old| old == &grant),
            "A selected window is no longer safe to share"
        );
        targets.sort_unstable_by_key(|w| w.number);
        Ok(Self {
            grant,
            targets,
            active: focused
                .context("Focus a visible, fully verified window on the main display")?,
        })
    }
}

/// macOS can list a window even when other windows completely cover it.
/// Sweep the left edge and each edge where a covering rectangle ends. At
/// each x, skip the covered vertical spans until an exposed point is found.
fn exposed(frame: CGRect, above: &[CGRect]) -> bool {
    let right = |r: &CGRect| r.origin.x + r.size.width;
    let bottom = |r: &CGRect| r.origin.y + r.size.height;
    std::iter::once(frame.origin.x)
        .chain(above.iter().map(right))
        .filter(|&x| x >= frame.origin.x && x < right(&frame))
        .any(|x| {
            let mut y = frame.origin.y;
            while y < bottom(&frame) {
                let end = above
                    .iter()
                    .filter(|r| x >= r.origin.x && x < right(r) && y >= r.origin.y)
                    .map(bottom)
                    .fold(y, f64::max);
                if end == y {
                    return true;
                }
                y = end;
            }
            false
        })
}

/// The public window-server list contains metadata only, front to back.
fn visible(display: CGRect) -> Result<Vec<Window>> {
    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
    .context("Window list unavailable")?;
    // SAFETY: the system supplies dictionaries keyed by CFString. Values are
    // checked against their type before use, and constants are immutable.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let mut above = Vec::new();
    let windows = list
        .iter()
        .filter_map(|info| {
            let number = |key: &CFString| info.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
            // SAFETY: the frame output is writable for the duration of this call.
            unsafe {
                if number(kCGWindowLayer)? != 0
                    || !info
                        .get(kCGWindowIsOnscreen)?
                        .downcast_ref::<CFBoolean>()?
                        .as_bool()
                    || info
                        .get(kCGWindowAlpha)?
                        .downcast_ref::<CFNumber>()?
                        .as_f64()?
                        <= 0.
                {
                    return None;
                }
                let mut frame = CGRect::default();
                let dict = info.get(kCGWindowBounds)?;
                if !CGRectMakeWithDictionaryRepresentation(
                    Some(dict.downcast_ref::<CFDictionary>()?),
                    &mut frame,
                ) || !CGRectIntersectsRect(display, frame)
                {
                    return None;
                }
                let clipped = CGRectIntersection(display, frame);
                if !exposed(clipped, &above) {
                    return None;
                }
                above.push(clipped);
                if number(kCGWindowSharingState)? == 0 {
                    return None;
                }
                Some(Window {
                    number: Some(number(kCGWindowNumber)?.try_into().ok()?),
                    pid: number(kCGWindowOwnerPID)?,
                    title: info
                        .get(kCGWindowName)?
                        .downcast_ref::<CFString>()?
                        .to_string()
                        .trim()
                        .to_owned(),
                    frame,
                })
            }
        })
        .collect();
    Ok(windows)
}

fn inspect(window: &Window, display: CGRect, active: u64, policy: &Policy) -> Result<Observation> {
    let pid = window.pid;
    let app = running(pid).context("Unknown owner")?;
    ensure!(
        app.activationPolicy() == NSApplicationActivationPolicy::Regular
            && !skyhand(&app)
            && !app.isHidden()
            && !app.isTerminated(),
        "Not a visible application"
    );
    let app = app
        .localizedName()
        .context("Unnamed application")?
        .to_string();
    ensure!(
        !window.title.is_empty() && policy.allows(&app, &window.title),
        "Protected window"
    );
    // SAFETY: a known process with a positive PID and a bounded timeout.
    let ax = unsafe { AXUIElement::new_application(pid) };
    unsafe { ax.set_messaging_timeout(0.2) };
    let windows = attribute(&ax, "AXWindows")?
        .and_then(|v| v.downcast::<CFArray>().ok())
        .context("Cannot inspect windows")?;
    // SAFETY: elements of this CF array are type checked before AX calls.
    let windows = unsafe { windows.cast_unchecked::<CFType>() };
    let mut matched = None;
    for item in windows.iter() {
        let win = item
            .downcast::<AXUIElement>()
            .ok()
            .context("Invalid window")?;
        let bounds = ax_bounds(&win).context("Cannot verify window bounds")?;
        if !capture::same_frame(bounds, window.frame) {
            continue;
        }
        let title = attribute(&win, "AXTitle")?.context("Cannot verify window title")?;
        if title
            .downcast_ref::<CFString>()
            .context("Invalid window title")?
            .to_string()
            .trim()
            == window.title
        {
            ensure!(matched.is_none(), "Ambiguous window");
            matched = Some(win);
        }
    }
    let win = matched.context("No matching accessible window")?;
    ensure!(
        ax_text(&win, "AXRole") == "AXWindow"
            && ax_text(&win, "AXSubrole") == "AXStandardWindow"
            && ax_text(&win, "AXMinimized") == "false",
        "Not a unique standard window"
    );
    let mut obs = Observation {
        window: crate::window_key(pid as u32, &*win),
        frame: super::window_frame(&win),
        app,
        title: window.title.clone(),
        width: display.size.width as u32,
        height: display.size.height as u32,
        ..Default::default()
    };
    if obs.window == active
        && let Some(focus) = attribute(&ax, "AXFocusedUIElement")?
    {
        ensure!(
            focus
                .downcast_ref::<AXUIElement>()
                .is_some_and(|el| !ax_secure(el)),
            "Protected input"
        );
    }
    // Each node, including the window itself, must belong to the vetted owner.
    tree(&win, &mut obs, Some(pid));
    ensure!(
        obs.elements
            .iter()
            .any(|el| !matches!(el.role.as_str(), "AXWindow" | "AXGroup")),
        "No controls to verify"
    );
    Ok(obs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};
    use skyhand_core::Element;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn candidate(id: u32, name: &str) -> (Window, Observation) {
        let window = Window {
            number: Some(id),
            pid: id as i32 + 100,
            title: name.into(),
            frame: rect(0., 0., 100., 100.),
        };
        let obs = Observation {
            app: "Editor".into(),
            title: name.into(),
            window: u64::from(id) + 10,
            ..Default::default()
        };
        (window, obs)
    }

    fn inspect_set(
        active: u64,
        previous: Option<&Desktop>,
        windows: Vec<(Window, Observation)>,
    ) -> Result<Checked> {
        Checked::collect(1, active, &Policy::default(), previous, windows.into_iter())
    }

    #[test]
    fn windows_hidden_by_one_or_more_other_apps_are_excluded() {
        let all = rect(0., 0., 100., 100.);
        assert!(exposed(all, &[]));
        assert!(!exposed(all, &[all]));
        let left = rect(0., 0., 50., 100.);
        let top = rect(50., 0., 50., 50.);
        let bottom = rect(50., 50., 50., 50.);
        assert!(exposed(all, &[left, top]));
        assert!(!exposed(all, &[left, bottom, top]));
        assert!(exposed(all, &[left, top, rect(50., 51., 50., 49.)]));
    }

    #[test]
    fn unsafe_windows_are_excluded_even_when_they_are_in_the_background() {
        let mut partial = candidate(2, "Partial");
        partial.1.partial = true;
        let mut secure = candidate(3, "Sign in");
        secure.1.elements.push(Element {
            secure: true,
            ..Default::default()
        });
        let mut skyhand = candidate(4, "Settings");
        skyhand.1.app = "Skyhand".into();
        let windows = vec![
            candidate(1, "Allowed"),
            partial,
            secure,
            skyhand,
            candidate(5, "Keychain"),
            candidate(6, ""),
        ];
        let checked = inspect_set(11, None, windows.clone()).unwrap();
        assert_eq!(checked.targets, [candidate(1, "Allowed").0]);
        for id in 12..=16 {
            assert!(!checked.grant.contains(id));
            assert!(inspect_set(id, None, windows.clone()).is_err());
        }
    }

    #[test]
    fn focus_can_move_between_pinned_windows_without_adding_new_ones() {
        let grant = inspect_set(11, None, vec![candidate(1, "A"), candidate(2, "B")])
            .unwrap()
            .grant;
        let now = vec![
            candidate(2, "Renamed"),
            candidate(3, "New"),
            candidate(1, "A"),
        ];
        let checked = inspect_set(12, Some(&grant), now.clone()).unwrap();
        assert_eq!(checked.active.title, "Renamed");
        assert_eq!(checked.grant, grant);
        assert_eq!(checked.targets.len(), 2);
        assert!(inspect_set(13, Some(&grant), now).is_err());
    }

    #[test]
    fn revalidation_rejects_loss_replacement_or_newly_protected_content() {
        let a = candidate(1, "A");
        let b = candidate(2, "B");
        let grant = inspect_set(11, None, vec![a.clone(), b.clone()])
            .unwrap()
            .grant;
        assert!(inspect_set(11, Some(&grant), vec![a.clone()]).is_err());
        let mut changes = vec![b.clone(); 5];
        changes[0].0.pid += 1;
        changes[1].1.window += 1;
        changes[2].1.partial = true;
        changes[3].1.secure = true;
        changes[4].1.window = a.1.window;
        changes.push(candidate(2, "Password"));
        for changed in changes {
            assert!(inspect_set(11, Some(&grant), vec![a.clone(), changed]).is_err());
        }
        let blocked = Policy {
            deny: vec!["Editor".into()],
            ..Default::default()
        };
        assert!(Checked::collect(1, 11, &blocked, Some(&grant), [a, b].into_iter()).is_err());
    }
}
