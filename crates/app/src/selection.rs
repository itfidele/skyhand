//! A temporary transparent input surface over the active window. The picker
//! never requests an image. Pixel access stays in the task's permission path.
use super::{Panel, Phase};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, Bounds, ClickEvent, Context, CursorStyle, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions,
    div, point, prelude::*, px, rgb, rgba, size,
};
use skyhand_core::{Policy, Region};
use std::time::Duration;

fn active_window(policy: &Policy) -> Result<Region> {
    ensure!(
        skyhand_perception::prepare(true)?,
        "Open the window to select from"
    );
    let obs = skyhand_perception::observe(false, policy)?;
    let region = Region::window(&obs)?;
    ensure!(
        skyhand_perception::front_frame()? == (obs.window, obs.frame),
        "The window moved. Try drawing again."
    );
    Ok(region)
}

impl Panel {
    pub(super) fn cancel_selection(&mut self, cx: &mut Context<Self>) {
        self.chat.selecting = false;
        self.chat.region = None;
        if let Some(handle) = self.chat.selection.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
            });
        }
    }

    fn finish_selection(&mut self, result: Result<Option<Region>>, cx: &mut Context<Self>) {
        if !self.chat.selecting {
            return;
        }
        self.chat.selecting = false;
        self.chat.selection = None;
        self.status = match result {
            Ok(Some(region)) => {
                self.chat.region = Some(region);
                if self.subject().is_some_and(|r| r.state == "question")
                    || !self.chat.draft.is_empty()
                {
                    String::new()
                } else {
                    "Frame selected. Ask about it or name a control inside.".into()
                }
            }
            Ok(None) => "Selection cancelled".into(),
            Err(error) => error.to_string(),
        };
        self.open(cx);
    }

    pub(super) fn select_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.selecting {
            return;
        }
        if self.locked
            || self.pending
            || (self.phase != Phase::Paused && self.jobs.iter().any(|r| r.state == "running"))
            || self.live_status().is_some()
        {
            self.status = "Pause Skyhand and end Live sharing before drawing a frame.".into();
            cx.notify();
            return;
        }
        self.chat.selecting = true;
        let epoch = self.epoch;
        let policy = self.prefs.policy.clone();
        window.minimize_window();
        cx.spawn(async move |this, cx| {
            // Give the desktop a chance to restore focus after minimization.
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            if !this
                .read_with(cx, |s, _| s.chat.selecting && s.epoch == epoch)
                .unwrap_or(false)
            {
                return;
            }
            let target = cx
                .background_executor()
                .scheduler_executor()
                .spawn_dedicated(move |_| async move { active_window(&policy) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !s.chat.selecting || s.epoch != epoch {
                    return;
                }
                let result = target.and_then(|r| s.open_picker(r, cx));
                if let Err(error) = result {
                    s.finish_selection(Err(error), cx);
                }
            });
        })
        .detach();
    }

    fn open_picker(&self, target: Region, cx: &mut Context<Self>) -> Result<()> {
        let display = cx.primary_display().context("No primary display")?;
        let surface = Surface::new(target, display.as_ref())?;
        let owner = cx.weak_entity();
        let epoch = self.epoch;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(display.visible_bounds())),
            display_id: Some(display.id()),
            kind: WindowKind::Floating,
            focus: true,
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            app_owns_titlebar_drag: true,
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let owner_close = owner.clone();
            window.on_window_should_close(cx, move |w, cx| {
                complete(&owner_close, w, cx, Ok(None));
                true
            });
            cx.new(|cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.observe_window_activation(window, |s: &mut Picker, w, cx| {
                    if !w.is_window_active() {
                        s.close(Ok(None), w, cx);
                    }
                })
                .detach();
                Picker {
                    owner,
                    focus,
                    surface,
                    drag: None,
                    keyboard: None,
                    hint: None,
                }
            })
        });
        cx.spawn(async move |this, cx| match opened.await {
            Ok(handle) => {
                let keep = this
                    .update(cx, |s, _| {
                        if !s.chat.selecting || s.epoch != epoch {
                            return false;
                        }
                        s.chat.selection = Some(handle.into());
                        true
                    })
                    .unwrap_or(false);
                let result = handle.update(cx, |picker, w, cx| {
                    if !keep {
                        w.remove_window();
                    } else if let Err(error) = picker.surface.check(w, cx) {
                        picker.close(Err(error), w, cx);
                    } else {
                        cx.activate(true);
                        w.activate_window();
                    }
                });
                if result.is_err() && keep {
                    let _ = this.update(cx, |s, cx| {
                        if s.chat.selection == Some(handle.into()) {
                            s.finish_selection(Ok(None), cx);
                        }
                    });
                }
            }
            Err(error) => {
                let _ = this.update(cx, |s, cx| {
                    if s.epoch == epoch {
                        s.finish_selection(Err(error), cx);
                    }
                });
            }
        })
        .detach();
        Ok(())
    }
}

fn complete(owner: &WeakEntity<Panel>, w: &Window, cx: &mut App, result: Result<Option<Region>>) {
    let _ = owner.update(cx, |s, cx| {
        if s.chat.selection == Some(w.window_handle()) {
            s.finish_selection(result, cx);
        }
    });
}

/// macOS AX positions are in desktop points. Windows UIA and X11 give
/// physical pixels. Never estimate the offset of the menu bar or dock.
#[derive(Clone, Copy)]
struct Surface {
    target: Region,
    display: gpui::DisplayId,
    scale: f32,
}

impl Surface {
    fn new(target: Region, d: &dyn gpui::PlatformDisplay) -> Result<Self> {
        let bounds = d.bounds();
        let scale = if cfg!(target_os = "macos") {
            1.
        } else {
            target.display_width as f32 / bounds.size.width.as_f32()
        };
        ensure!(
            bounds.origin == Point::default()
                && (0.5..=4.).contains(&scale)
                && (bounds.size.width.as_f32() * scale).round() == target.display_width as f32
                && (bounds.size.height.as_f32() * scale).round() == target.display_height as f32
                && (cfg!(target_os = "linux") || u64::from(d.id()) == target.frame.display),
            "Move the window fully onto the primary display and try again"
        );
        Ok(Self {
            target,
            display: d.id(),
            scale,
        })
    }

    fn check(&self, w: &Window, cx: &App) -> Result<()> {
        let display = cx.primary_display().context("No primary display")?;
        let changed = Self::new(self.target, display.as_ref())?;
        ensure!(
            self.display == changed.display
                && self.scale == changed.scale
                && w.display(cx).is_some_and(|d| d.id() == self.display)
                && w.bounds().size == w.viewport_size()
                && (cfg!(target_os = "macos") || (w.scale_factor() - self.scale).abs() < 0.001),
            "Display coordinates changed. Select the frame again."
        );
        Ok(())
    }

    fn extent(&self, origin: Point<Pixels>) -> Bounds<Pixels> {
        let p = |n: u32| px(n as f32 / self.scale);
        let r = self.target;
        Bounds::new(
            point(p(r.x), p(r.y)) - origin,
            size(p(r.width), p(r.height)),
        )
    }

    fn selected(&self, bounds: Bounds<Pixels>, origin: Point<Pixels>) -> Result<Region> {
        let start = bounds.origin + origin;
        let end = bounds.bottom_right() + origin;
        let inward = |p: Pixels| (p.as_f32() * self.scale).ceil() as u32;
        let (x, y) = (inward(start.x), inward(start.y));
        let right = (end.x.as_f32() * self.scale).floor() as u32;
        let bottom = (end.y.as_f32() * self.scale).floor() as u32;
        self.target
            .select(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
    }
}

struct Picker {
    owner: WeakEntity<Panel>,
    focus: FocusHandle,
    surface: Surface,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    keyboard: Option<Bounds<Pixels>>,
    hint: Option<&'static str>,
}

fn rectangle(start: Point<Pixels>, end: Point<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let x = end.x.clamp(area.left(), area.right());
    let y = end.y.clamp(area.top(), area.bottom());
    Bounds::new(
        point(start.x.min(x), start.y.min(y)),
        size((start.x - x).abs(), (start.y - y).abs()),
    )
}

impl Picker {
    fn close(&self, result: Result<Option<Region>>, w: &mut Window, cx: &mut Context<Self>) {
        complete(&self.owner, w, cx, result);
        w.remove_window();
    }

    fn begin(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.keyboard = None;
        w.focus(&self.focus, cx);
        let p = event.position;
        if self.surface.extent(w.bounds().origin).contains(&p) {
            self.drag = Some((p, p));
            self.hint = None;
        } else {
            self.hint = Some("Start inside the outlined window");
        }
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some((start, _)) = self.drag.take() else {
            return;
        };
        let bounds = rectangle(
            start,
            event.position,
            self.surface.extent(w.bounds().origin),
        );
        self.accept(bounds, w, cx);
    }

    fn accept(&mut self, bounds: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.surface.check(w, cx) {
            self.close(Err(error), w, cx);
            return;
        }
        match self.surface.selected(bounds, w.bounds().origin) {
            Ok(region) => self.close(Ok(Some(region)), w, cx),
            Err(_) => {
                self.hint = Some("Drag to draw a larger frame");
                cx.notify();
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "escape" {
            cx.stop_propagation();
            self.close(Ok(None), w, cx);
            return;
        }
        if self.drag.is_some() || !self.focus.is_focused(w) {
            return;
        }
        let step = px(if key.modifiers.alt { 1. } else { 8. });
        let zero = px(0.);
        let (dx, dy) = match key.key.as_str() {
            "enter" => {
                if let Some(b) = self.keyboard {
                    cx.stop_propagation();
                    self.accept(b, w, cx);
                }
                return;
            }
            "left" => (-step, zero),
            "right" => (step, zero),
            "up" => (zero, -step),
            "down" => (zero, step),
            _ => return,
        };
        cx.stop_propagation();
        let area = self.surface.extent(w.bounds().origin);
        let mut b = self.keyboard.unwrap_or_else(|| {
            let offset = point(area.size.width / 4., area.size.height / 4.);
            Bounds::from_corners(area.origin + offset, area.bottom_right() - offset)
        });
        if key.modifiers.shift {
            let min = px(8. / self.surface.scale);
            b.size.width = (b.size.width + dx).max(min).min(area.right() - b.left());
            b.size.height = (b.size.height + dy).max(min).min(area.bottom() - b.top());
        } else {
            b.origin.x = (b.left() + dx)
                .max(area.left())
                .min(area.right() - b.size.width);
            b.origin.y = (b.top() + dy)
                .max(area.top())
                .min(area.bottom() - b.size.height);
        }
        self.keyboard = Some(b);
        self.hint = None;
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let origin = window.bounds().origin;
        let area = self.surface.extent(origin);
        let view = window.viewport_size();
        let frame = self.drag.map_or(self.keyboard.unwrap_or(area), |(p, q)| {
            rectangle(p, q, area)
        });
        let (left, top, right, bottom) = (frame.left(), frame.top(), frame.right(), frame.bottom());
        let accent = rgb(0x8af5d2);
        let ink = rgb(0x102826);
        let shade = |x, y, w: Pixels, h: Pixels| {
            div()
                .absolute()
                .left(x)
                .top(y)
                .w(w.max(px(0.)))
                .h(h.max(px(0.)))
                .bg(rgba(0x06112286))
        };
        let mark = |p: Point<Pixels>| {
            div()
                .absolute()
                .left(p.x - px(4.))
                .top(p.y - px(4.))
                .size(px(8.))
                .rounded(px(2.))
                .bg(accent)
                .border_1()
                .border_color(ink)
        };
        let guide = self.hint.unwrap_or("Drag to select part of this window");
        let selecting = self.drag.is_some() || self.keyboard.is_some();
        let label = if selecting {
            let action = if self.keyboard.is_some() {
                "Enter to select"
            } else {
                "Release to select"
            };
            self.surface.selected(frame, origin).map_or_else(
                |_| "Draw a larger frame".into(),
                |r| format!("{} × {}   ·   {action}", r.width, r.height),
            )
        } else {
            guide.to_owned()
        };
        let cancel = div()
            .id("cancel-frame")
            .role(Role::Button)
            .aria_label("Cancel frame selection")
            .tab_index(0)
            .focusable()
            .cursor_default()
            .bg(rgba(0xffffff18))
            .border_1()
            .border_color(rgba(0xffffff29))
            .rounded(px(8.))
            .px(px(11.))
            .py(px(6.))
            .text_size(px(13.))
            .hover(|d| d.bg(rgba(0xffffff31)))
            .focus_visible(move |d| d.border_color(accent))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|s, _: &ClickEvent, w, cx| s.close(Ok(None), w, cx)))
            .child("Cancel   Esc");
        let controls = div()
            .absolute()
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .when_else(
                selecting && top < px(100.),
                |d| d.bottom(px(18.)),
                |d| d.top(px(18.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .py(px(8.))
                    .rounded(px(15.))
                    .border_1()
                    .border_color(rgba(0xffffff35))
                    .shadow_lg()
                    .bg(rgb(0x101c2b))
                    .text_color(rgb(0xffffff))
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        div()
                            .w(px(17.))
                            .h(px(13.))
                            .rounded(px(3.))
                            .border_2()
                            .border_color(accent),
                    )
                    .child(div().flex().flex_col().gap(px(2.)).child(label).when(
                        self.drag.is_none(),
                        |d| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xb5c9dc))
                                    .child("Arrows move · Shift + arrows resize"),
                            )
                        },
                    ))
                    .child(cancel),
            );

        div()
            .id("frame-picker")
            .role(Role::Dialog)
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .aria_label(
                "Drag to select or use arrow keys to move, Shift and arrows to resize. Press Enter to select or Escape to cancel.",
            )
            .cursor(CursorStyle::Crosshair)
            // Keep a hit surface over the selected area on transparent windows.
            .bg(rgba(0x06112204))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::begin))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if let Some((_, end)) = &mut s.drag {
                    *end = e.position;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(shade(px(0.), px(0.), view.width, top))
            .child(shade(px(0.), bottom, view.width, view.height - bottom))
            .child(shade(px(0.), top, left, frame.size.height))
            .child(shade(right, top, view.width - right, frame.size.height))
            .child(
                div()
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(frame.size.width)
                    .h(frame.size.height)
                    .border_2()
                    .border_color(accent)
                    .child(div().size_full().border_1().border_color(rgba(0x001b1e88))),
            )
            .children(
                [
                    frame.origin,
                    frame.top_right(),
                    frame.bottom_left(),
                    frame.bottom_right(),
                ]
                .map(mark),
            )
            .child(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Observation, WindowFrame};

    fn sample(scale: f32) -> Surface {
        let target = Region::window(&Observation {
            width: 1280,
            height: 800,
            window: 3,
            frame: Some(WindowFrame {
                x: 100,
                y: 100,
                w: 600,
                h: 500,
                display: 1,
            }),
            ..Default::default()
        })
        .unwrap();
        Surface {
            target,
            display: gpui::DisplayId::new(1),
            scale,
        }
    }

    #[test]
    fn reversed_drags_are_clipped_to_the_verified_window() {
        let surface = sample(1.);
        let origin = point(px(0.), px(25.));
        let area = surface.extent(origin);
        let start = point(px(240.), px(160.));
        let rect = rectangle(start, point(px(10.), px(10.)), area);
        let selected = surface.selected(rect, origin).unwrap();
        assert_eq!((selected.x, selected.y), (100, 100));
        assert_eq!((selected.width, selected.height), (140, 85));
        assert!(
            surface
                .selected(rectangle(start, start, area), origin)
                .is_err()
        );
    }

    #[test]
    fn fractional_display_scale_rounds_inward_after_origin_offset() {
        let surface = sample(1.25);
        let origin = point(px(5.), px(22.));
        let bounds = Bounds::new(point(px(100.), px(80.)), size(px(100.), px(70.)));
        let selected = surface.selected(bounds, origin).unwrap();
        assert_eq!((selected.x, selected.y), (132, 128));
        assert_eq!((selected.width, selected.height), (124, 87));
    }

    #[gpui::test]
    fn a_late_result_cannot_restore_a_cancelled_frame(cx: &mut gpui::TestAppContext) {
        let panel = cx.add_window(|w, cx| Panel::init(w.window_handle(), cx));
        panel
            .update(cx, |s, _, cx| {
                s.chat.selecting = true;
                s.cancel_selection(cx);
                s.finish_selection(Ok(Some(sample(1.).target)), cx);
                assert!(!s.chat.selecting && s.chat.region.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn picker_uses_only_synthetic_geometry_for_drag_keyboard_and_escape(
        cx: &mut gpui::TestAppContext,
    ) {
        let panel = cx.add_window(|w, cx| Panel::init(w.window_handle(), cx));
        // GPUI reports the test display and pointer in logical points. AX
        // uses those points directly, while X11 and UIA use device pixels.
        let (display, scale) = panel
            .update(cx, |_, w, cx| {
                let display = cx.primary_display().unwrap();
                let scale = if cfg!(target_os = "macos") {
                    1.
                } else {
                    w.scale_factor()
                };
                (display, scale)
            })
            .unwrap();
        let screen = display.bounds().size;
        let units = |points: u32| (points as f32 * scale).round() as u32;
        let target = Region::window(&Observation {
            width: (screen.width.as_f32() * scale).round() as u32,
            height: (screen.height.as_f32() * scale).round() as u32,
            window: 3,
            frame: Some(WindowFrame {
                x: units(100) as i32,
                y: units(100) as i32,
                w: units(600),
                h: units(500),
                display: display.id().into(),
            }),
            ..Default::default()
        })
        .unwrap();
        for input in ["escape", "drag", "keyboard"] {
            panel
                .update(cx, |s, _, cx| {
                    s.chat.selecting = true;
                    s.chat.region = None;
                    s.open_picker(target, cx).unwrap();
                })
                .unwrap();
            cx.run_until_parked();
            let picker = panel
                .update(cx, |s, _, _| {
                    s.chat.selection.unwrap_or_else(|| {
                        panic!(
                            "Picker failed to open for {input} at {scale}×: {}",
                            s.status
                        )
                    })
                })
                .unwrap();
            let mut view = gpui::VisualTestContext::from_window(picker, cx);
            view.run_until_parked();
            match input {
                "escape" => view.simulate_keystrokes("escape"),
                "keyboard" => view.simulate_keystrokes("right shift-down enter"),
                _ => {
                    let start = point(px(160.), px(180.));
                    let end = point(px(255.), px(280.));
                    view.simulate_mouse_down(start, MouseButton::Left, Default::default());
                    view.simulate_mouse_move(end, MouseButton::Left, Default::default());
                    view.simulate_mouse_up(end, MouseButton::Left, Default::default());
                }
            }
            view.run_until_parked();
            panel
                .update(cx, |s, _, _| {
                    assert!(!s.chat.selecting && s.chat.selection.is_none(), "{input}");
                    let picked = s.chat.region.map(|r| [r.x, r.y, r.width, r.height]);
                    match input {
                        "escape" => assert!(picked.is_none()),
                        "keyboard" => assert_eq!(picked, Some([258, 225, 300, 258].map(units))),
                        _ => assert_eq!(picked, Some([160, 180, 95, 100].map(units))),
                    }
                })
                .unwrap();
        }
    }
}
