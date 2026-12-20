//! Colors, sizes and controls that follow the conventions of each desktop.
//! Buttons keep the arrow cursor and leave keyboard focus in the text field
//! when clicked. Every control can be reached with Tab and names itself to
//! screen readers.
use gpui::{
    App, BoxShadow, ClickEvent, Context, Div, ElementId, FontWeight, Global, MouseButton, Rgba,
    Role, SharedString, Stateful, Svg, Toggled, Window, WindowAppearance, div, point, prelude::*,
    px, rgb, rgba, svg,
};

/// A shortcut with the system's main modifier: Command on the Mac, else Control.
macro_rules! chord {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}
/// The same with the modifier that moves by whole words.
macro_rules! word {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("alt-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}
pub(crate) use {chord, word};

pub struct Metrics {
    pub text: f32,
    pub small: f32,
    pub title: f32,
    pub nav: f32,
    pub button: f32,
    pub radius: f32,
    pub group: f32,
    pub bar: f32,
    pub sidebar: f32,
}

std::cfg_select! {
    target_os = "macos" => {
        pub const M: Metrics = Metrics {
            text: 13., small: 11., title: 15., nav: 28., button: 24.,
            radius: 6., group: 10., bar: 52., sidebar: 200.,
        };
    }
    windows => {
        pub const M: Metrics = Metrics {
            text: 14., small: 12., title: 18., nav: 36., button: 32.,
            radius: 4., group: 7., bar: 52., sidebar: 220.,
        };
    }
    _ => {
        pub const M: Metrics = Metrics {
            text: 14., small: 12., title: 15., nav: 34., button: 30.,
            radius: 6., group: 10., bar: 46., sidebar: 210.,
        };
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub dark: bool,
    /// The window has keyboard focus. Selections turn gray when it does not.
    pub active: bool,
    pub window: Rgba,
    pub sidebar: Rgba,
    pub group: Rgba,
    pub field: Rgba,
    pub control: Rgba,
    pub pressed: Rgba,
    pub edge: Rgba,
    pub line: Rgba,
    pub ink: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    /// The accent for symbols and markers, lighter on a dark background.
    pub tint: Rgba,
    pub on_accent: Rgba,
    pub fill: Rgba,
    pub good: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
}

impl Global for Theme {}

fn brightness(c: Rgba) -> f32 {
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b
}

impl Theme {
    pub fn new(appearance: WindowAppearance, accent: Option<u32>, active: bool) -> Self {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let pick = |light: u32, night: u32| rgba(if dark { night } else { light });
        // The sidebar is translucent only on macOS, where the window blurs
        // whatever is behind it.
        let (window, sidebar, group) = std::cfg_select! {
            target_os = "macos" => {(
                pick(0xffffffff, 0x1e1e1eff),
                pick(0xf2f2f5b8, 0x2a2a2db0),
                pick(0x00000008, 0xffffff0b),
            )}
            windows => {(
                pick(0xf9f9f9ff, 0x272727ff),
                pick(0xf3f3f3ff, 0x202020ff),
                pick(0xffffffff, 0x323232ff),
            )}
            _ => {(
                pick(0xfafafaff, 0x222226ff),
                pick(0xebebedff, 0x2e2e32ff),
                pick(0xffffffff, 0x343437ff),
            )}
        };
        let accent = accent.map(rgb).unwrap_or(if cfg!(target_os = "linux") {
            rgb(0x3584e4)
        } else {
            rgb(0x0a6cdb)
        });
        Self {
            dark,
            active,
            window,
            sidebar,
            group,
            // Opaque, because the focus ring is drawn underneath.
            field: pick(0xffffffff, 0x2c2c2eff),
            control: pick(0xffffffff, 0x3f3f42ff),
            pressed: pick(0xe4e4e6ff, 0x59595dff),
            edge: pick(0x00000026, 0xffffff1c),
            line: pick(0x00000017, 0xffffff17),
            ink: pick(0x1d1d1fff, 0xf2f2f3ff),
            muted: pick(0x68686dff, 0xa5a5aaff),
            accent,
            tint: if dark {
                accent.blend(rgba(0xffffff48))
            } else {
                accent
            },
            on_accent: rgb(if brightness(accent) > 0.65 {
                0x1d1d1f
            } else {
                0xffffff
            }),
            fill: pick(0x00000012, 0xffffff16),
            good: pick(0x1f8a3bff, 0x3fcf63ff),
            warn: pick(0xb35c00ff, 0xffa93aff),
            bad: pick(0xc9302cff, 0xff6b62ff),
        }
    }

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>()
            .copied()
            .unwrap_or_else(|| Self::new(cx.window_appearance(), None, true))
    }

    /// Follow the system's light or dark setting, accent color and window focus.
    pub fn sync(window: &Window, cx: &mut App) {
        let theme = Self::new(
            window.appearance(),
            crate::native::accent(),
            window.is_window_active(),
        );
        if cx.try_global::<Self>() != Some(&theme) {
            cx.set_global(theme);
            cx.refresh_windows();
        }
    }

    pub fn small(&self, s: impl Into<SharedString>) -> Div {
        div()
            .text_color(self.muted)
            .text_size(px(M.small))
            .line_height(px(M.small + 4.))
            .child(s.into())
    }

    /// A titled box of rows, as in the system's own settings.
    pub fn group(
        &self,
        title: &'static str,
        rows: impl IntoIterator<Item = impl IntoElement>,
    ) -> Div {
        let mut list = col()
            .rounded(px(M.group))
            .bg(self.group)
            .border_1()
            .border_color(self.line)
            .overflow_hidden();
        for (i, row) in rows.into_iter().enumerate() {
            list = list.child(
                div()
                    .when(i > 0, |d| d.border_t_1().border_color(self.line))
                    .child(row),
            );
        }
        col()
            .gap(px(6.))
            .mb(px(18.))
            .when(!title.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(2.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
            })
            .child(list)
    }

    pub fn setting(&self, name: impl Into<SharedString>, hint: impl Into<SharedString>) -> Div {
        let hint = hint.into();
        line().child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(div().child(name.into()))
                .when(!hint.is_empty(), |d| d.child(self.small(hint))),
        )
    }

    fn ring(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.accent.opacity(0.45).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(3.),
            inset: false,
        }]
    }

    pub(super) fn base(
        &self,
        id: impl Into<ElementId>,
        name: &SharedString,
        role: Role,
    ) -> Stateful<Div> {
        let (ring, accent) = (self.ring(), self.accent);
        let selector = name.to_string();
        div()
            .id(id)
            .debug_selector(move || selector)
            .role(role)
            .aria_label(name.clone())
            .tab_index(0)
            .focusable()
            .focus_visible(move |s| s.border_color(accent).shadow(ring))
            // Clicking must not take focus from the task being written, nor
            // start dragging the window from a toolbar.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .cursor_default()
    }

    pub fn button(&self, id: impl Into<ElementId>, name: impl Into<SharedString>) -> Stateful<Div> {
        let name = name.into();
        let (hover, pressed) = (self.pressed.opacity(0.6), self.pressed);
        self.base(id, &name, Role::Button)
            .h(px(M.button))
            .px(px(M.button / 2.))
            .gap(px(5.))
            .rounded(px(M.radius))
            .border_1()
            .border_color(self.edge)
            .bg(self.control)
            .when(!cfg!(target_os = "macos"), |d| {
                d.hover(move |s| s.bg(hover))
            })
            .active(move |s| s.bg(pressed))
            .child(name)
    }

    /// The default button of a page.
    pub fn primary(
        &self,
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
    ) -> Stateful<Div> {
        let name = name.into();
        // The Mac grays the default button while another window is in use.
        if !self.active && cfg!(target_os = "macos") {
            return self.button(id, name);
        }
        let accent = self.accent;
        self.base(id, &name, Role::Button)
            .h(px(M.button))
            .px(px(M.button / 2. + 2.))
            .rounded(px(M.radius))
            .border_1()
            .border_color(self.edge)
            .bg(accent)
            .text_color(self.on_accent)
            .when(!cfg!(target_os = "macos"), |d| {
                d.hover(move |s| s.bg(accent.opacity(0.9)))
            })
            .active(move |s| s.bg(accent.opacity(0.75)))
            .child(name)
    }

    /// A borderless toolbar button with a symbol. The name is its tooltip.
    pub fn tool(
        &self,
        id: impl Into<ElementId>,
        name: &'static str,
        symbol: &'static str,
        on: bool,
    ) -> Stateful<Div> {
        let (fill, pressed) = (self.fill, self.pressed);
        self.base(id, &name.into(), Role::Button)
            .h(px(M.button + 4.))
            .w(px(M.button + 8.))
            .rounded(px(M.radius))
            .border_1()
            .border_color(rgba(0))
            .hover(move |s| s.bg(fill))
            .active(move |s| s.bg(pressed))
            .tooltip(move |_, cx| cx.new(|_| Hint(name)).into())
            .child(glyph(symbol, if on { self.bad } else { self.muted }, 16.))
    }

    pub fn switch(
        &self,
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        on: bool,
    ) -> Stateful<Div> {
        self.base(id, &name.into(), Role::Switch)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .justify_start()
            .w(px(36.))
            .h(px(20.))
            .p(px(1.))
            .rounded_full()
            .border_1()
            .border_color(if on { self.accent } else { self.edge })
            .bg(if on { self.accent } else { self.fill })
            .when(on, |d| d.justify_end())
            .child(
                div()
                    .size(px(16.))
                    .rounded_full()
                    .bg(rgb(0xffffff))
                    .shadow(vec![BoxShadow {
                        color: rgba(0x00000040).into(),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }]),
            )
    }

    /// One choice out of a few, shown side by side.
    pub fn segments<V: 'static>(
        &self,
        id: &'static str,
        cx: &mut Context<V>,
        options: impl IntoIterator<Item = (SharedString, bool)>,
        choose: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    ) -> Div {
        let mut bar = div()
            .flex()
            .flex_shrink_0()
            .h(px(M.button))
            .p(px(1.))
            .rounded(px(M.radius))
            .bg(self.fill);
        for (i, (name, on)) in options.into_iter().enumerate() {
            let choose = choose.clone();
            let raised = if self.dark {
                rgba(0xffffff3d)
            } else {
                rgba(0xffffffff)
            };
            bar = bar.child(
                self.base((id, i), &name, Role::RadioButton)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .h_full()
                    .min_w(px(44.))
                    .px(px(10.))
                    .rounded(px(M.radius - 1.))
                    .border_1()
                    .border_color(if on { self.edge } else { rgba(0) })
                    .when(on, |d| d.bg(raised))
                    .child(name)
                    .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| choose(v, i, w, cx))),
            );
        }
        bar
    }

    /// A text field's frame. `focused` draws the ring used by native fields.
    pub fn frame(&self, focused: bool) -> Div {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .px(px(7.))
            .rounded(px(M.radius))
            .border_1()
            .border_color(if focused { self.accent } else { self.edge })
            .bg(self.field)
            .when(focused && self.active, |d| d.shadow(self.ring()))
    }
}

pub struct Hint(pub(super) &'static str);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .px(px(7.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(t.edge)
            .bg(rgb(if t.dark { 0x3a3a3c } else { 0xf6f6f6 }))
            .text_color(t.ink)
            .font_family(".SystemUIFont")
            .text_size(px(M.small))
            .child(self.0)
    }
}

pub fn glyph(name: &'static str, color: Rgba, n: f32) -> Svg {
    svg()
        .path(name)
        .size(px(n))
        .flex_shrink_0()
        .text_color(color)
}
pub fn row() -> Div {
    div().flex().flex_row().items_center().gap(px(8.))
}
pub fn col() -> Div {
    div().flex().flex_col()
}
/// A row inside a group.
pub fn line() -> Div {
    row()
        .w_full()
        .min_h(px(M.nav + 8.))
        .px(px(11.))
        .py(px(6.))
        .gap(px(10.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let level = |c: Rgba| {
            let part = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
        };
        let (a, b) = (level(a), level(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_stays_readable_in_light_and_dark() {
        for look in [WindowAppearance::Light, WindowAppearance::Dark] {
            let t = Theme::new(look, None, true);
            let group = t.window.blend(t.group);
            for (name, color, least) in [
                ("ink", t.ink, 7.),
                ("muted", t.muted, 4.5),
                ("good", t.good, 3.),
                ("warn", t.warn, 3.),
                ("bad", t.bad, 3.),
                ("tint", t.tint, 3.),
            ] {
                for back in [t.window, group] {
                    let found = contrast(color, back);
                    assert!(found >= least, "{look:?} {name}: {found:.2}");
                }
            }
            assert!(contrast(t.on_accent, t.accent) >= 3.);
        }
        let yellow = Theme::new(WindowAppearance::Light, Some(0xffcc00), true);
        assert!(contrast(yellow.on_accent, yellow.accent) >= 4.5);
    }
}
