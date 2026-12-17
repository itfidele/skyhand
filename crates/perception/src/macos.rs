mod capture;
mod vision;
use std::ptr::NonNull;

use anyhow::{Context, Result, ensure};
use objc2_app_kit::NSWorkspace;
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, Type,
};
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID, CGPreflightScreenCaptureAccess};
use skyhand_core::{Element, Observation, Policy};

pub fn permissions() -> (bool, bool) {
    // SAFETY: AXIsProcessTrusted has no preconditions and does not prompt.
    (CGPreflightScreenCaptureAccess(), unsafe {
        AXIsProcessTrusted()
    })
}

pub fn frontmost() -> Result<(i32, String)> {
    let front = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .context("No active app")?;
    let name = front.localizedName().context("Unknown app")?.to_string();
    let pid = front.processIdentifier();
    let bundle = front
        .bundleIdentifier()
        .map(|v| v.to_string())
        .unwrap_or_default();
    ensure!(
        pid > 0
            && pid as u32 != std::process::id()
            && !name.to_ascii_lowercase().starts_with("skyhand")
            && !bundle.to_ascii_lowercase().contains("skyhand"),
        "Focus the application you want to control"
    );
    Ok((pid, name))
}

pub fn ax_attr(el: &AXUIElement, key: &str) -> Option<CFRetained<CFType>> {
    let mut value = std::ptr::null();
    // SAFETY: the output slot is valid until this synchronous call returns.
    let status =
        unsafe { el.copy_attribute_value(&CFString::from_str(key), NonNull::from(&mut value)) };
    if status != AXError::Success {
        return None;
    }
    // SAFETY: the AX Copy rule transfers a +1 reference for non-null results.
    Some(unsafe { CFRetained::from_raw(NonNull::new(value.cast_mut())?) })
}

pub fn ax_text(el: &AXUIElement, key: &str) -> String {
    let Some(v) = ax_attr(el, key) else {
        return String::new();
    };
    if let Some(s) = v.downcast_ref::<CFString>() {
        s.to_string().trim().chars().take(180).collect()
    } else if let Some(b) = v.downcast_ref::<CFBoolean>() {
        b.as_bool().to_string()
    } else if let Some(n) = v.downcast_ref::<CFNumber>().and_then(|n| n.as_f64()) {
        n.to_string()
    } else {
        String::new()
    }
}

pub fn ax_secure(el: &AXUIElement) -> bool {
    let role = ax_text(el, "AXRole");
    role.is_empty() || is_secure(el, &role)
}

fn is_secure(el: &AXUIElement, role: &str) -> bool {
    if role.contains("Secure") || ax_text(el, "AXSubrole").contains("Secure") {
        return true;
    }
    role.contains("Text")
        && [
            "AXTitle",
            "AXDescription",
            "AXPlaceholderValue",
            "AXIdentifier",
        ]
        .into_iter()
        .any(|a| {
            let field = ax_text(el, a).to_lowercase();
            [
                "password",
                "passcode",
                "passphrase",
                "security code",
                "securetext",
            ]
            .iter()
            .any(|s| field.contains(s))
        })
}

pub fn ax_label(el: &AXUIElement) -> String {
    if ax_secure(el) {
        return String::new();
    }
    label(el, &ax_text(el, "AXRole"))
}

fn label(el: &AXUIElement, role: &str) -> String {
    let name = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .into_iter()
        .map(|a| ax_text(el, a))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let value = if matches!(
        role,
        "AXStaticText"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXSwitch"
            | "AXSlider"
            | "AXPopUpButton"
            | "AXTextField"
            | "AXComboBox"
            | "AXTextArea"
            | "AXValueIndicator"
    ) {
        ax_text(el, "AXValue")
    } else {
        String::new()
    };
    if name.is_empty() {
        value
    } else if value.is_empty() || name == value {
        name
    } else {
        format!("{name} [{value}]")
    }
}

pub fn ax_window(app: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    ["AXFocusedWindow", "AXMainWindow"]
        .into_iter()
        .find_map(|key| ax_attr(app, key)?.downcast().ok())
}

fn bounds(el: &AXUIElement) -> Option<CGRect> {
    let pos = ax_attr(el, "AXPosition")?.downcast::<AXValue>().ok()?;
    let size = ax_attr(el, "AXSize")?.downcast::<AXValue>().ok()?;
    let (mut p, mut s) = (CGPoint::default(), CGSize::default());
    // SAFETY: each destination matches the AXValue type supplied to the getter.
    let valid = unsafe {
        pos.value(AXValueType::CGPoint, NonNull::from(&mut p).cast())
            && size.value(AXValueType::CGSize, NonNull::from(&mut s).cast())
    };
    (valid && p.x.is_finite() && p.y.is_finite() && s.width > 0. && s.height > 0.)
        .then_some(CGRect::new(p, s))
}

fn tree(root: &AXUIElement, obs: &mut Observation) {
    let mut queue = std::collections::VecDeque::new();
    let mut current = Some(root.retain());
    let mut visited = 0;
    while let Some(node) = current {
        visited += 1;
        if visited > 640 || obs.elements.len() >= 180 {
            break;
        }
        let role = ax_text(&node, "AXRole");
        if !role.is_empty() {
            let secure = is_secure(&node, &role);
            let focused = ax_text(&node, "AXFocused") == "true";
            if secure && focused {
                obs.secure = true;
            }
            if let Some(rect) = bounds(&node) {
                let label = if secure {
                    String::new()
                } else {
                    label(&node, &role)
                };
                if focused
                    || secure
                    || !label.is_empty()
                    || matches!(
                        role.as_str(),
                        "AXButton" | "AXTextField" | "AXTextArea" | "AXCheckBox" | "AXRadioButton"
                    )
                {
                    obs.elements.push(Element {
                        id: obs.elements.len() as u32 + 1,
                        role,
                        label,
                        x: rect.origin.x.round() as i32,
                        y: rect.origin.y.round() as i32,
                        w: rect.size.width.round() as u32,
                        h: rect.size.height.round() as u32,
                        focused,
                        secure,
                    });
                }
            }
            if !secure
                && let Some(children) =
                    ax_attr(&node, "AXChildren").and_then(|a| a.downcast::<CFArray>().ok())
            {
                // SAFETY: AXChildren is a CF array of CF objects. Each element
                // is type checked before using any AXUIElement methods.
                let children = unsafe { children.cast_unchecked::<CFType>() };
                queue.extend(
                    children
                        .iter()
                        .take(640 - queue.len())
                        .filter_map(|v| v.downcast::<AXUIElement>().ok()),
                );
            }
        }
        current = queue.pop_front();
    }
}

pub fn observe(pixels: bool, policy: &Policy) -> Result<Observation> {
    use objc2::rc::autoreleasepool;
    autoreleasepool(|_| {
        let (pid, app) = frontmost()?;
        ensure!(policy.allows(&app, ""), "This app is protected");
        // SAFETY: the frontmost process has a valid positive PID. A process
        // exiting during observation yields an AX error and no window.
        let ax = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: configure only this handle, with a positive bounded timeout.
        unsafe {
            ax.set_messaging_timeout(0.2);
        }
        let win = ax_window(&ax)
            .context("Cannot read the focused window. Check Accessibility permission.")?;
        let title = ax_text(&win, "AXTitle");
        ensure!(policy.allows(&app, &title), "This window is protected");
        let focus =
            ax_attr(&ax, "AXFocusedUIElement").and_then(|v| v.downcast::<AXUIElement>().ok());
        let secure = focus.as_deref().is_some_and(ax_secure);
        let display = CGDisplayBounds(CGMainDisplayID());
        let mut obs = Observation {
            app,
            title,
            secure,
            width: display.size.width as u32,
            height: display.size.height as u32,
            ..Default::default()
        };
        tree(&win, &mut obs);
        if pixels {
            ensure!(
                !obs.secure && !obs.elements.iter().any(|e| e.secure),
                "Secure field in this window. Capture denied."
            );
            let frame = bounds(&win).context("Window bounds unavailable")?;
            let (w, h) = crate::compact_size(obs.width, obs.height);
            let image = capture::capture(pid, frame, &obs.title, w, h)?;
            if obs.elements.iter().filter(|e| !e.label.is_empty()).count() < 6 {
                let _ = vision::recognize(&image, &mut obs);
            }
            let mut rgba = capture::rgba(&image, w, h)?;
            obs.fingerprint = crate::fingerprint(&obs, &rgba);
            obs.png = crate::mark_png(&obs, &mut rgba, w, h)?;
        } else {
            obs.fingerprint = crate::fingerprint(&obs, &[]);
        }
        ensure!(
            frontmost()?.0 == pid
                && ax_window(&ax).as_deref() == Some(&*win)
                && ax_text(&win, "AXTitle") == obs.title,
            "Focus changed while observing"
        );
        Ok(obs)
    })
}
