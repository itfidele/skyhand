//! X11 identifies the foreground process. AT-SPI2 supplies its accessible
//! controls, including their screen-relative geometry, without reading values.
mod x11;
pub use x11::{Display, WindowInfo, connect, frontmost};

use anyhow::{Context, Result, ensure};
use skyhand_core::{Element, Observation, Policy, WindowFrame};
use std::{
    collections::{HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};
use zbus::{Connection, OwnedObjectPath, Proxy, connection::Builder, proxy::CacheProperties};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const TIMEOUT: Duration = Duration::from_millis(800);
const MAX_NODES: usize = 640;
/// The half of a fingerprint covering the window and its controls. The rest
/// covers pixels, which a blinking caret or an animation changes by itself.
const TREE: u64 = 0xffff_ffff_0000_0000;
type Object = (String, OwnedObjectPath);

// AT-SPI state numbers are bit indexes in the first word of GetState.
const ACTIVE: u32 = 1 << 1;
const CHECKED: u32 = 1 << 4;
const DEFUNCT: u32 = 1 << 6;
const EDITABLE: u32 = 1 << 7;
const ENABLED: u32 = 1 << 8;
const FOCUSED: u32 = 1 << 12;
const SHOWING: u32 = 1 << 25;
const STALE: u32 = 1 << 27;
const VISIBLE: u32 = 1 << 30;

pub fn run<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    ensure!(
        tokio::runtime::Handle::try_current().is_err(),
        "Run desktop access on a worker thread"
    );
    zbus::block_on(async {
        tokio::time::timeout(Duration::from_secs(5), work)
            .await
            .context("AT-SPI desktop request timed out")?
    })
}

async fn bus() -> Result<Connection> {
    let session = Builder::session().method_timeout(TIMEOUT).build().await?;
    let service = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus").await?;
    let address: String = service.call("GetAddress", &()).await?;
    ensure!(
        address.starts_with("unix:") && !address.contains(';'),
        "Expected a local AT-SPI bus"
    );
    Ok(Builder::address(address.as_str())
        .method_timeout(TIMEOUT)
        .build()
        .await?)
}

pub fn permissions() -> (bool, bool) {
    let Ok(display) = Display::new() else {
        return (false, false);
    };
    let ax = run(async { applications(&bus().await?).await }).is_ok();
    (ax && x11::check_composite(&display.conn).is_ok(), ax)
}

pub fn front_window() -> Result<u64> {
    let window = Display::new()?.active()?;
    Ok(crate::window_key(window.pid, window.xid))
}

pub fn prepare(switch: bool) -> Result<bool> {
    let display = Display::new()?;
    let current = display.focused_client()?;
    if display.process(current)?.0 != std::process::id() {
        return display.active().map(|_| true);
    }
    ensure!(switch, "Return to the target window");
    let (xid, pid) = display.behind()?;
    ensure!(display.focused_client()? == current, "Focus changed");
    display.focus(xid)?;
    for _ in 0..40 {
        if let Ok(client) = display.focused_client()
            && client != current
        {
            let active = display.active()?;
            ensure!((active.xid, active.pid) == (xid, pid), "Focus changed");
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    anyhow::bail!("Return to the target window")
}

pub fn front_frame() -> Result<(u64, Option<WindowFrame>)> {
    let display = Display::new()?;
    let window = display.active()?;
    Ok((
        crate::window_key(window.pid, window.xid),
        Some(display.frame(&window)),
    ))
}

async fn applications(bus: &Connection) -> Result<Vec<Object>> {
    let registry = Proxy::new(bus, REGISTRY, ROOT, ACCESSIBLE).await?;
    Ok(registry.call("GetChildren", &()).await?)
}

async fn proxy<'a>(
    bus: &Connection,
    object: &'a Object,
    interface: &'static str,
) -> Result<Proxy<'a>> {
    // Fetch each property directly. GetAll can expose unused properties
    // and a cache could hide a recent name or focus change.
    Ok(zbus::proxy::Builder::new(bus)
        .destination(object.0.as_str())
        .path(object.1.as_str())
        .interface(interface)
        .cache_properties(CacheProperties::No)
        .build()
        .await?)
}

async fn state(accessible: &Proxy<'_>) -> Result<u32> {
    let words: Vec<u32> = accessible.call("GetState", &()).await?;
    let flags = *words.first().context("Missing AT-SPI state")?;
    ensure!(flags & (DEFUNCT | STALE) == 0, "AT-SPI control changed");
    Ok(flags)
}

async fn window_root(bus: &Connection, win: &WindowInfo) -> Result<Object> {
    let dbus = Proxy::new(
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .await?;
    let mut found = None;
    for app in applications(bus).await? {
        if !app.0.starts_with(':') {
            continue;
        }
        let pid: zbus::Result<u32> = dbus.call("GetConnectionUnixProcessID", &app.0).await;
        if pid.ok() != Some(win.pid) {
            continue;
        }
        let root = proxy(bus, &app, ACCESSIBLE).await?;
        let windows: Vec<Object> = root.call("GetChildren", &()).await?;
        for child in windows {
            ensure!(child.0 == app.0, "Foreign AT-SPI window");
            let node = proxy(bus, &child, ACCESSIBLE).await?;
            if state(&node).await? & ACTIVE != 0
                && node.get_property::<String>("Name").await? == win.title
            {
                ensure!(found.is_none(), "Ambiguous AT-SPI window");
                found = Some(child);
            }
        }
    }
    found.context("No matching accessible window. Enable AT-SPI and focus a supported application.")
}

fn safe_role(role: u32) -> Result<()> {
    // ATSPI_ROLE_PASSWORD_TEXT and ATSPI_ROLE_TERMINAL. Reject before
    // asking for the control's name, descendants or any pixels.
    ensure!(
        !matches!(role, 40 | 60),
        "Protected field or command surface"
    );
    Ok(())
}

/// GTK reports logical pixels on a scaled display, while X11 uses physical ones.
/// Client-side shadows make the sizes differ slightly, so only accept a whole
/// multiple that both sides of a reasonably large window agree on.
fn scale((w, h): (i32, i32), (pw, ph): (u16, u16)) -> i32 {
    if w < 1 || h < 1 || pw < 300 || ph < 300 {
        return 1;
    }
    let ratio = |physical: u16, logical: i32| f64::from(physical) / f64::from(logical);
    let (rw, rh) = (ratio(pw, w), ratio(ph, h));
    let whole = rw.round();
    if (2. ..=4.).contains(&whole) && (rw - whole).abs() < 0.2 && (rh - whole).abs() < 0.2 {
        whole as i32
    } else {
        1
    }
}

async fn extents(bus: &Connection, object: &Object) -> Result<(i32, i32, i32, i32)> {
    const SCREEN: u32 = 0;
    let component = proxy(bus, object, "org.a11y.atspi.Component").await?;
    Ok(component.call("GetExtents", &SCREEN).await?)
}

async fn element(
    bus: &Connection,
    object: &Object,
    node: &Proxy<'_>,
    win: &WindowInfo,
    id: u32,
    scale: i32,
) -> Result<Option<(Element, u32)>> {
    safe_role(node.call("GetRole", &()).await?)?;
    let flags = state(node).await?;
    if flags & (SHOWING | VISIBLE) != SHOWING | VISIBLE {
        return Ok(None);
    }
    let name: String = node.get_property("Name").await?;
    if name.is_empty() && flags & (FOCUSED | EDITABLE) == 0 {
        return Ok(None);
    }
    let (x, y, w, h) = extents(bus, object).await?;
    let [x, y, w, h] = [x, y, w, h].map(|v| v.saturating_mul(scale));
    if !(1..=65535).contains(&w) || !(1..=65535).contains(&h) {
        return Ok(None);
    }
    // The policy knows editable fields by this name on every platform.
    let role = if flags & EDITABLE != 0 {
        "AXTextField".into()
    } else {
        node.call::<_, _, String>("GetRoleName", &()).await?
    };
    let mut label: String = name.chars().take(180).collect();
    if flags & CHECKED != 0 {
        label.push_str(" [checked]");
    }
    let el = Element {
        id,
        label,
        x,
        y,
        w: w as u32,
        h: h as u32,
        role: role.chars().take(60).collect(),
        focused: flags & FOCUSED != 0,
        secure: false,
    };
    Ok(win.contains(el.center()).then_some((el, flags)))
}

struct Snapshot {
    display: Display,
    window: WindowInfo,
    bus: Connection,
    scale: i32,
    controls: Vec<(Object, u32)>,
    obs: Observation,
}

impl Snapshot {
    fn pointer(&self) -> Option<skyhand_core::Pointer> {
        use x11rb::protocol::xproto::ConnectionExt;
        let root = self.display.root().root;
        let reply = self.display.conn.query_pointer(root).ok()?.reply().ok()?;
        if !reply.same_screen {
            return None;
        }
        let (x, y) = (reply.root_x.into(), reply.root_y.into());
        self.display.hit(&self.window, (x, y)).ok()?;
        crate::pointer::locate(&self.obs, x, y)
    }

    async fn refresh(expected: &Observation) -> Result<Self> {
        let snapshot = Self::read(&Policy::default(), false, None).await?;
        ensure!(
            same_tree(&snapshot.obs, expected),
            "Target changed. Refresh the observation."
        );
        Ok(snapshot)
    }

    async fn read(
        policy: &Policy,
        pixels: bool,
        region: Option<skyhand_core::Region>,
    ) -> Result<Self> {
        let display = Display::new()?;
        let window = display.active()?;
        ensure!(
            policy.allows(&window.app, &window.title),
            "Protected application or window"
        );
        let mut obs = Observation {
            window: crate::window_key(window.pid, window.xid),
            region,
            frame: Some(display.frame(&window)),
            app: window.app.clone(),
            title: window.title.clone(),
            width: window.display.0,
            height: window.display.1,
            ..Default::default()
        };
        let bus = bus()
            .await
            .context("AT-SPI accessibility bus unavailable")?;
        let root = window_root(&bus, &window).await?;
        let (_, _, w, h) = extents(&bus, &root).await?;
        let scale = scale((w, h), window.size);
        let mut pending = VecDeque::from([root.clone()]);
        let mut seen = HashSet::new();
        let mut controls = Vec::new();
        while let Some(object) = pending.pop_front() {
            ensure!(
                object.0 == root.0 && seen.insert(object.1.clone()),
                "Foreign or cyclic accessibility tree"
            );
            let node = proxy(&bus, &object, ACCESSIBLE).await?;
            let id = (obs.elements.len() + 1) as u32;
            let info = element(&bus, &object, &node, &window, id, scale).await?;
            // SHOWING covers every ancestor. Nothing below a hidden control,
            // such as a closed menu or another tab, can be on screen.
            if object != root && state(&node).await? & SHOWING == 0 {
                continue;
            }
            let children: Vec<Object> = node.call("GetChildren", &()).await?;
            // Never return a partial tree or capture pixels if secure controls
            // could have been hidden beyond a traversal limit.
            ensure!(
                pending.len() + seen.len() + children.len() <= MAX_NODES,
                "Window has too many controls to verify safely"
            );
            pending.extend(children);
            if object != root
                && let Some((el, flags)) = info
            {
                ensure!(id <= 180, "Too many visible controls");
                obs.elements.push(el);
                controls.push((object, flags));
            }
        }
        ensure!(
            !controls.is_empty(),
            "No visible AT-SPI controls in the active window"
        );
        ensure!(window == display.active()?, "Foreground window changed");
        if let Some(r) = region {
            r.verify(&obs)?;
        }
        let mut rgba = if pixels {
            crate::allow_capture(&obs)?;
            display.capture(&window)?
        } else {
            Vec::new()
        };
        // Bind approvals to the exact process, XID and D-Bus object paths,
        // even if a different window happens to have identical labels.
        let mut hash = DefaultHasher::new();
        (&window, &root, &controls, crate::fingerprint(&obs, &[])).hash(&mut hash);
        obs.fingerprint = hash.finish() & TREE;
        if pixels {
            obs.fingerprint |= crate::fingerprint(&obs, &rgba) & !TREE;
        }
        if pixels {
            let (w, h) = crate::compact_size(obs.width, obs.height);
            obs.png = crate::mark_png(&obs, &mut rgba, w, h)?;
            ensure!(window == display.active()?, "Window changed during capture");
        }
        Ok(Self {
            display,
            window,
            bus,
            scale,
            controls,
            obs,
        })
    }
}

fn same_tree(current: &Observation, expected: &Observation) -> bool {
    current.app == expected.app
        && current.title == expected.title
        && (current.fingerprint ^ expected.fingerprint) & TREE == 0
        && current.elements == expected.elements
}

pub fn observe(pixels: bool, policy: &Policy) -> Result<Observation> {
    observe_selected(pixels, policy, None)
}

pub(super) fn focused_value_matches(
    obs: &Observation,
    expected: &Element,
    text: &str,
) -> Result<bool> {
    const TEXT: &str = "org.a11y.atspi.Text";
    run(async {
        // Resolve the exact XID, process and AT-SPI object from the verified
        // tree. A role, accessibility name or matching rectangle alone is not
        // enough to read an input.
        let target = Target::resolve(obs, expected.id).await?;
        ensure!(
            target.snapshot.obs.window == obs.window
                && target.snapshot.obs.frame == obs.frame
                && target.editable()
                && target.supports(TEXT).await?,
            "No readable field"
        );
        let field = target.interface(TEXT).await?;
        target.verify(true).await?;
        let count: i32 = field.get_property("CharacterCount").await?;
        if count != text.chars().count() as i32 {
            return Ok(false);
        }
        let matched = field
            .call::<_, _, String>("GetText", &(0i32, count))
            .await?
            == text;
        target.verify(true).await?;
        Ok(matched && field.get_property::<i32>("CharacterCount").await? == count)
    })
}

pub(super) fn observe_selected(
    pixels: bool,
    policy: &Policy,
    region: Option<skyhand_core::Region>,
) -> Result<Observation> {
    let mut snapshot = run(Snapshot::read(policy, pixels, region))?;
    snapshot.obs.pointer = snapshot.pointer();
    let obs = snapshot.obs;
    if pixels {
        // Finish the first AT-SPI runtime before starting a fresh inspection.
        crate::recheck_capture(&obs, policy)?;
    }
    Ok(obs)
}

/// Scrolling has no mark ID. Check the same process, window and visible
/// controls as for a marked action, including any new protected fields.
pub fn verified_window(obs: &Observation) -> Result<WindowInfo> {
    Ok(run(Snapshot::refresh(obs))?.window)
}

/// Retain the same D-Bus connection and unique destination all the way
/// through dispatch. Reconstruct the target from a fresh tree, never paths
/// or screen coordinates supplied by a model.
pub struct Target {
    snapshot: Snapshot,
    index: usize,
}

impl Target {
    pub async fn resolve(obs: &Observation, id: u32) -> Result<Self> {
        obs.element(id)?;
        let snapshot = Snapshot::refresh(obs).await?;
        Ok(Self {
            snapshot,
            index: (id - 1) as usize,
        })
    }

    /// Check this first. Some toolkits log errors or misbehave when asked for
    /// an interface that the control does not have.
    pub async fn supports(&self, name: &str) -> Result<bool> {
        let node = self.interface(ACCESSIBLE).await?;
        let names: Vec<String> = node.call("GetInterfaces", &()).await?;
        Ok(names.iter().any(|n| n == name))
    }

    pub fn editable(&self) -> bool {
        self.snapshot.controls[self.index].1 & EDITABLE != 0
    }

    /// The target's center, once nothing else would receive a click there.
    pub fn point(&self) -> Result<(i32, i32)> {
        let s = &self.snapshot;
        let point = s.obs.elements[self.index].center();
        s.display.hit(&s.window, point)?;
        Ok(point)
    }

    pub async fn interface(&self, name: &'static str) -> Result<Proxy<'_>> {
        proxy(
            &self.snapshot.bus,
            &self.snapshot.controls[self.index].0,
            name,
        )
        .await
    }

    pub async fn verify(&self, editable: bool) -> Result<()> {
        let s = &self.snapshot;
        let (object, flags) = &s.controls[self.index];
        let expected = &s.obs.elements[self.index];
        let node = self.interface(ACCESSIBLE).await?;
        let (live, state) = element(&s.bus, object, &node, &s.window, expected.id, s.scale)
            .await?
            .context("Hidden target")?;
        ensure!(
            live == *expected && state == *flags && state & ENABLED != 0,
            "Control changed or disabled"
        );
        ensure!(
            !editable || (live.focused && state & EDITABLE != 0),
            "Input is no longer focused and editable"
        );
        ensure!(s.window == s.display.active()?, "Foreground window changed");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_scales_shared_by_both_sides() {
        assert_eq!(scale((800, 600), (1600, 1200)), 2);
        assert_eq!(scale((800, 600), (852, 652)), 1);
        assert_eq!(scale((800, 600), (1600, 600)), 1);
        assert_eq!(scale((100, 40), (152, 92)), 1);
        assert_eq!(scale((0, 0), (800, 600)), 1);
    }

    #[test]
    fn password_and_terminal_roles_are_rejected() {
        assert!(safe_role(40).is_err());
        assert!(safe_role(60).is_err());
        assert!(safe_role(79).is_ok());
    }

    #[test]
    fn matching_window_titles_are_insufficient_for_dispatch() {
        let expected = Observation {
            app: "Editor".into(),
            title: "New".into(),
            fingerprint: 0xabcdef01_12345678,
            elements: vec![Element {
                id: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut current = expected.clone();
        current.fingerprint ^= 0xffff_ffff; // Pixels may change independently.
        assert!(same_tree(&current, &expected));
        current.fingerprint ^= 1 << 32; // Another window, same app and title.
        assert!(!same_tree(&current, &expected));
        current.fingerprint = expected.fingerprint;
        current.elements[0].focused = true;
        assert!(!same_tree(&current, &expected));
    }

    #[test]
    fn invalid_target_never_opens_a_display() {
        let result = run(Target::resolve(&Observation::default(), 99));
        assert!(matches!(result, Err(e) if e.to_string().contains("Unknown or protected target")));
    }
}
