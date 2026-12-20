//! UI Automation and Windows.Graphics.Capture share one foreground HWND.
//! UIA rectangles and input coordinates are physical desktop pixels.
use anyhow::{Context, Result, ensure};
use skyhand_core::{Element, Observation, Policy, WindowFrame};
use std::{collections::VecDeque, path::Path, sync::mpsc, time::Duration};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTogglePattern,
                ToggleState_Off, ToggleState_On, UIA_EditControlTypeId, UIA_TogglePatternId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                GW_HWNDNEXT, GetSystemMetrics, GetWindow, IsIconic, SM_CXSCREEN, SM_CYSCREEN,
                SetForegroundWindow,
            },
        },
    },
    core::{Owned, PWSTR},
};
use windows_capture::{
    capture::{Context as CaptureContext, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};

struct Apartment(DPI_AWARENESS_CONTEXT);
impl Apartment {
    fn enter() -> Result<Self> {
        // SAFETY: the worker must be an MTA. Only successful initializations
        // get an Apartment guard, which also restores the prior DPI setting.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            Ok(Self(old))
        }
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the guard stays on the thread that initialized COM.
        unsafe {
            if !self.0.0.is_null() {
                SetThreadDpiAwarenessContext(self.0);
            }
            CoUninitialize();
        }
    }
}

fn client() -> Result<IUIAutomation> {
    // SAFETY: called after initializing an apartment. No aggregation.
    Ok(unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?)
}

pub fn permissions() -> (bool, bool) {
    let Ok(_guard) = Apartment::enter() else {
        return (false, false);
    };
    (
        GraphicsCaptureApi::is_supported().unwrap_or(false),
        client().is_ok(),
    )
}

fn identity(window: Window) -> Result<(i32, String)> {
    let pid = window.process_id()?;
    ensure!(
        pid != std::process::id() && pid != 0,
        "Focus another application"
    );
    let mut utf16 = vec![0; 32768];
    let mut len = utf16.len() as u32;
    // SAFETY: the process handle is newly owned, limited to metadata access.
    // The length is in UTF-16 code units and fits the writable buffer.
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(utf16.as_mut_ptr()),
            &mut len,
        )?;
    }
    let exe = String::from_utf16(&utf16[..len as usize])?;
    let stem = Path::new(&exe)
        .file_stem()
        .and_then(|v| v.to_str())
        .context("Unknown process")?;
    let app = match stem.to_ascii_lowercase().as_str() {
        "cmd" => "Command Prompt",
        "pwsh" => "PowerShell",
        "code" => "Visual Studio Code",
        _ => stem,
    };
    ensure!(
        !app.to_ascii_lowercase().starts_with("skyhand"),
        "Focus another application"
    );
    Ok((pid.try_into()?, app.to_owned()))
}

pub fn frontmost() -> Result<(i32, String)> {
    identity(Window::foreground()?)
}

/// A visible bar can relinquish keyboard focus without sending any input.
/// Only the foreground owner may request the transfer. The daemon cannot
/// retry a failed hand-off by focusing an unrelated process.
pub fn prepare(switch: bool) -> Result<bool> {
    let current = Window::foreground()?;
    if current.process_id()? != std::process::id() {
        return identity(current).map(|_| true);
    }
    ensure!(switch, "Return to the target window");
    let mut hwnd = HWND(current.as_raw_hwnd());
    for _ in 0..256 {
        // SAFETY: GetWindow and IsIconic accept borrowed desktop handles.
        hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }?;
        let target = Window::from_raw_hwnd(hwnd.0);
        if !target.is_valid()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || target.title()?.trim().is_empty()
        {
            continue;
        }
        let (pid, _) = identity(target)?;
        // SAFETY: a scalar DWM attribute, with an exactly sized writable buffer.
        let mut cloaked = 0u32;
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
                std::ptr::from_mut(&mut cloaked).cast(),
                size_of::<u32>() as u32,
            )?;
        }
        if cloaked != 0 {
            continue;
        }
        ensure!(
            Window::foreground()?.as_raw_hwnd() == current.as_raw_hwnd(),
            "Focus changed"
        );
        // SAFETY: request a normal OS foreground transfer for this visible
        // top-level HWND. Respect a refusal, without synthesizing keystrokes.
        ensure!(
            unsafe { SetForegroundWindow(hwnd) }.as_bool(),
            "Return to the target window"
        );
        let active = Window::foreground()?;
        ensure!(
            active.as_raw_hwnd() == hwnd.0 && active.process_id()? == pid as u32,
            "Focus changed"
        );
        return Ok(true);
    }
    anyhow::bail!("Open the target window first")
}

pub fn front_window() -> Result<u64> {
    foreground().map(|(id, _)| id)
}

pub fn front_frame() -> Result<(u64, Option<WindowFrame>)> {
    let (id, hwnd) = foreground()?;
    Ok((id, window_frame(hwnd)))
}

fn foreground() -> Result<(u64, HWND)> {
    let window = Window::foreground()?;
    let pid = window.process_id()?;
    ensure!(
        pid != 0 && pid != std::process::id(),
        "Focus another application"
    );
    let hwnd = HWND(window.as_raw_hwnd());
    Ok((crate::window_key(pid, hwnd.0 as usize), hwnd))
}

pub struct Automation {
    pub uia: IUIAutomation,
    pub hwnd: HWND,
    pub pid: i32,
    pub app: String,
    pub title: String,
    // Drop COM references before balancing CoInitializeEx.
    _guard: Apartment,
}

impl Automation {
    pub fn new(policy: &Policy) -> Result<Self> {
        let window = Window::foreground()?;
        let (pid, app) = identity(window)?;
        ensure!(policy.allows(&app, ""), "Protected app");
        let title = window.title()?;
        ensure!(policy.allows(&app, &title), "Protected window");
        let guard = Apartment::enter()?;
        let client = Self {
            uia: client()?,
            hwnd: HWND(window.as_raw_hwnd()),
            pid,
            app,
            title,
            _guard: guard,
        };
        client.verify()?;
        Ok(client)
    }
    pub fn verify(&self) -> Result<()> {
        let window = Window::foreground()?;
        ensure!(
            window.as_raw_hwnd() == self.hwnd.0
                && window.process_id()? == self.pid as u32
                && window.title()? == self.title,
            "Foreground window changed"
        );
        Ok(())
    }
    pub fn focused(&self) -> Result<IUIAutomationElement> {
        self.verify()?;
        // SAFETY: the client remains in the COM apartment that created it.
        let el = unsafe { self.uia.GetFocusedElement() }?;
        uia_safe(&el, self.pid)?;
        Ok(el)
    }
}

pub fn uia_safe(el: &IUIAutomationElement, pid: i32) -> Result<()> {
    // SAFETY: current properties are read from a live COM interface. Reject
    // foreign processes or inaccessible fields before reading any text.
    unsafe {
        ensure!(
            el.CurrentProcessId()? == pid && !el.CurrentIsPassword()?.as_bool(),
            "Protected or foreign control"
        );
    }
    Ok(())
}

pub fn uia_label(el: &IUIAutomationElement) -> Result<String> {
    // SAFETY: the caller owns el. Read only its accessible name and toggle
    // state, never user-entered text or a password value.
    unsafe {
        ensure!(!el.CurrentIsPassword()?.as_bool(), "Protected field");
        let mut text: String = el.CurrentName()?.to_string().chars().take(180).collect();
        if let Ok(toggle) =
            el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            let value = toggle.CurrentToggleState()?;
            text.push_str(if value == ToggleState_On {
                " [on]"
            } else if value == ToggleState_Off {
                " [off]"
            } else {
                " [mixed]"
            });
        }
        Ok(text)
    }
}

pub fn uia_role(el: &IUIAutomationElement) -> Result<String> {
    // SAFETY: only metadata from a retained UIA element.
    unsafe {
        if el.CurrentControlType()? == UIA_EditControlTypeId {
            return Ok("AXTextField".into());
        }
        Ok(el.CurrentLocalizedControlType()?.to_string())
    }
}

fn tree(client: &Automation, obs: &mut Observation) -> Result<()> {
    // SAFETY: the walker is scoped to the verified window and the creating
    // COM apartment. UIA may return stale elements, handled as errors.
    unsafe {
        let walker = client.uia.ControlViewWalker()?;
        let root = client.uia.ElementFromHandle(client.hwnd)?;
        uia_safe(&root, client.pid)?;
        let mut queue = VecDeque::from([root]);
        let mut visited = 0;
        while let Some(node) = queue.pop_front() {
            visited += 1;
            if visited > 640 || obs.elements.len() >= 180 {
                obs.partial = true;
                break;
            }
            if node.CurrentProcessId()? != client.pid {
                obs.partial = true;
                continue;
            }
            if node.CurrentIsPassword()?.as_bool() {
                obs.secure = true;
                break;
            }
            if !node.CurrentIsOffscreen()?.as_bool() {
                let b = node.CurrentBoundingRectangle()?;
                if b.right > b.left
                    && b.bottom > b.top
                    && b.left < obs.width as i32
                    && b.top < obs.height as i32
                    && b.right > 0
                    && b.bottom > 0
                {
                    let label = uia_label(&node)?;
                    let focused = node.CurrentHasKeyboardFocus()?.as_bool();
                    let role = uia_role(&node)?;
                    if !label.is_empty() || focused || role == "AXTextField" {
                        obs.elements.push(Element {
                            id: obs.elements.len() as u32 + 1,
                            x: b.left,
                            y: b.top,
                            w: b.right.abs_diff(b.left),
                            h: b.bottom.abs_diff(b.top),
                            focused,
                            role,
                            label,
                            secure: false,
                        });
                    }
                }
            }
            let mut child = walker.GetFirstChildElement(&node);
            loop {
                let item = match child {
                    Ok(item) => item,
                    // A successful UIA call with no more nodes yields a null
                    // interface, which windows-rs reports as Error::empty().
                    Err(error) => {
                        obs.partial |= error.code().is_err();
                        break;
                    }
                };
                if queue.len() + visited >= 640 {
                    obs.partial = true;
                    break;
                }
                child = walker.GetNextSiblingElement(&item);
                queue.push_back(item);
            }
        }
    }
    Ok(())
}

struct Snapshot {
    out: mpsc::Sender<Result<Vec<u8>>>,
    desktop: (u32, u32),
    rect: RECT,
}
impl GraphicsCaptureApiHandler for Snapshot {
    type Flags = Self;
    type Error = windows_capture::frame::Error;

    fn new(ctx: CaptureContext<Self>) -> std::result::Result<Self, Self::Error> {
        Ok(ctx.flags)
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        let mut buffer = frame.buffer()?;
        let size = (buffer.width(), buffer.height());
        let pitch = buffer.row_pitch();
        let rect = self.rect;
        let rendered = if size.0.abs_diff(rect.right.abs_diff(rect.left)) <= 2
            && size.1.abs_diff(rect.bottom.abs_diff(rect.top)) <= 2
        {
            crate::place_window(
                self.desktop,
                (rect.left, rect.top),
                size,
                pitch,
                buffer.as_raw_buffer(),
            )
        } else {
            Err(anyhow::anyhow!("Window resized during capture"))
        };
        let _ = self.out.send(rendered);
        control.stop();
        Ok(())
    }
}

fn bounds(hwnd: HWND) -> Result<RECT> {
    let mut rect = RECT::default();
    // SAFETY: DWM writes a RECT for this attribute. It is stack-allocated for
    // the duration of the synchronous call, with its exact byte size supplied.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            std::ptr::from_mut(&mut rect).cast(),
            size_of::<RECT>() as u32,
        )?;
    }
    ensure!(
        rect.right > rect.left && rect.bottom > rect.top,
        "Invisible active window"
    );
    Ok(rect)
}

fn window_frame(hwnd: HWND) -> Option<WindowFrame> {
    let rect = bounds(hwnd).ok()?;
    // SAFETY: query a borrowed HWND. A missing monitor gives a null handle,
    // which disables translation. The guide also requires full visibility.
    let display = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    Some(WindowFrame {
        x: rect.left,
        y: rect.top,
        w: rect.right.abs_diff(rect.left),
        h: rect.bottom.abs_diff(rect.top),
        display: display.0 as usize as u64,
    })
}

fn capture(client: &Automation, obs: &mut Observation, policy: &Policy) -> Result<()> {
    crate::allow_capture(obs)?;
    let (out, rx) = mpsc::channel();
    let rect = bounds(client.hwnd)?;
    let flags = Snapshot {
        out,
        desktop: (obs.width, obs.height),
        rect,
    };
    // Earlier Windows builds target just one HWND and have no switch to
    // capture additional windows. Disable secondary windows where supported.
    let secondary = if GraphicsCaptureApi::is_secondary_windows_supported()? {
        SecondaryWindowSettings::Exclude
    } else {
        SecondaryWindowSettings::Default
    };
    let settings = Settings::new(
        Window::from_raw_hwnd(client.hwnd.0),
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::Default,
        secondary,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        flags,
    );
    client.focused()?;
    let stream = Snapshot::start_free_threaded(settings)?;
    let data = rx.recv_timeout(Duration::from_millis(1500));
    stream.stop()?;
    let mut rgba = data.context("Window capture timed out")??;
    client.focused()?;
    crate::recheck_capture(obs, policy)?;
    ensure!(bounds(client.hwnd)? == rect, "Window moved during capture");
    let (w, h) = crate::compact_size(obs.width, obs.height);
    obs.fingerprint = crate::fingerprint(obs, &rgba);
    obs.png = crate::mark_png(obs, &mut rgba, w, h)?;
    Ok(())
}

pub fn observe(pixels: bool, policy: &Policy) -> Result<Observation> {
    observe_selected(pixels, policy, None)
}

pub(super) fn observe_selected(
    pixels: bool,
    policy: &Policy,
    region: Option<skyhand_core::Region>,
) -> Result<Observation> {
    let client = Automation::new(policy)?;
    client.focused()?;
    // SAFETY: these read-only screen metrics take constant indexes.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ensure!(width > 0 && height > 0, "Primary display unavailable");
    let mut obs = Observation {
        window: crate::window_key(client.pid as u32, client.hwnd.0 as usize),
        region,
        frame: window_frame(client.hwnd),
        app: client.app.clone(),
        title: client.title.clone(),
        width: width as u32,
        height: height as u32,
        ..Default::default()
    };
    tree(&client, &mut obs)?;
    if let Some(r) = region {
        r.verify(&obs)?;
    }
    ensure!(
        obs.frame == window_frame(client.hwnd),
        "Window moved during inspection"
    );
    ensure!(!obs.secure, "Secure field in the focused window");
    if pixels {
        capture(&client, &mut obs, policy)?;
    } else {
        obs.fingerprint = crate::fingerprint(&obs, &[]);
    }
    client.focused()?;
    Ok(obs)
}
