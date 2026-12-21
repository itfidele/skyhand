//! The small, always-available end of the floating command bar.
use super::*;
use crate::{
    ui::{Theme, col, glyph, row},
    views::run,
};
use gpui::{Animation, AnimationExt, BoxShadow, img, rgb, rgba};

pub(super) const WIDTH: f32 = 144.;
pub(super) const HEIGHT: f32 = 92.;

#[derive(Default)]
pub(super) struct Stage {
    pub expanded: bool,
    pub hidden: bool,
    /// A reply that could not be painted in the target window. Display
    /// a standalone reader in place of the input, without taking focus.
    pub reader: Option<Target>,
    pub size: (u32, u32),
    pub answer: Option<answer::Showing>,
}

impl Panel {
    pub(super) fn compact_allowed(&self) -> bool {
        !self.locked
            && self.download.is_none()
            && self.chat.prompt.is_none()
            && self.chat.clarification.is_none()
            && self.chat.region.is_none()
            && self.chat.frame_pending.is_none()
            && self.live_status().is_none()
            && (self.control.is_some() || self.mic.is_none())
            && matches!(self.status.as_str(), "" | "Opening…" | "Stop requested")
            && !self.current().is_some_and(|r| r.state == "approval")
    }

    pub(super) fn is_badge(&self) -> bool {
        self.page == Page::Tasks
            && !self.stage.expanded
            && self.stage.reader.is_none()
            && self.compact_allowed()
    }

    pub(super) fn begin_typing(&mut self, cx: &mut Context<Self>) {
        self.clear_answer();
        // Opening the draft can precede the OS restoring a hidden window.
        // Only its visibility callback can allow voice to resume.
        self.page = Page::Tasks;
        self.stage.expanded = true;
        if !self.locked && self.current().is_some_and(|r| r.state == "running") {
            self.bind_reply(cx);
        }
    }

    fn badge_label(&self) -> &'static str {
        if self.control.as_ref().is_some_and(|e| !e.ready) {
            return "Starting";
        }
        if self.control.as_ref().is_some_and(|e| e.words.is_some()) {
            return "Listening";
        }
        if self.pending {
            return if launch_action(&self.heard).is_some() {
                "Opening"
            } else {
                "Thinking"
            };
        }
        let state = self.current().map(|r| r.state.as_str());
        if state == Some("paused") || state == Some("running") && self.phase == Phase::Paused {
            return "Paused";
        }
        if state == Some("running") || self.tracking.is_some() {
            if self.phase == Phase::WaitingForMouse {
                return "Mouse busy";
            }
            if self
                .current()
                .is_some_and(|r| skyhand_session::local_launch(&r.task, None).is_some())
            {
                return "Opening";
            }
            return match self.phase {
                Phase::Observing => "Looking",
                Phase::Acting => "Working",
                _ => "Thinking",
            };
        }
        if state == Some("question") {
            return "Reply";
        }
        if self.mic.is_some() {
            return "Listening";
        }
        if !self.chat.draft.is_empty() {
            return "Draft";
        }
        if self.current().is_some_and(|r| {
            r.task.answer.is_some() || r.task.mode == Mode::Ask && r.state == "done"
        }) {
            return "Answer";
        }
        "Skyhand"
    }

    pub(super) fn badge(&mut self, t: Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.fit_panel(WIDTH, HEIGHT, window, cx);
        let label = self.badge_label();
        let listening = self.mic.is_some();
        let working = self.pending
            || self.tracking.is_some()
            || self.current().is_some_and(|r| r.state == "running");
        let (button, icon, command) = if working {
            ("Stop", "stop", Cmd::Stop)
        } else if listening {
            ("Turn off microphone", "stop", Cmd::Control)
        } else if let Some(r) = self.current().filter(|r| {
            r.state == "paused"
                && r.task.held.is_none()
                && r.task.question.is_none()
                && self.chat.draft.is_empty()
        }) {
            ("Continue", "play", Cmd::Chat(chat::Event::Resume(r.into())))
        } else {
            ("Microphone", "mic", Cmd::Control)
        };
        let mark = img("badge.svg").size(px(52.));
        // Keep the listening label and stop button visible between phrases
        // without redrawing the entire window 24 times a second.
        let speaking = self.control.as_ref().is_some_and(|ear| ear.words.is_some());
        let mark = if !cx.is_test() && !cx.reduce_motion() && (working || speaking) {
            mark.with_animation(
                "breathe",
                Animation::new(Duration::from_millis(if listening { 1700 } else { 2400 }))
                    .repeat()
                    .with_max_fps(24.),
                |mark, t| mark.mt(px(3. * (std::f32::consts::TAU * t).sin())),
            )
            .into_any_element()
        } else {
            mark.into_any_element()
        };
        let symbol = t
            .base("symbol", &"Ask Skyhand".into(), Role::Button)
            .size(px(52.))
            .cursor_pointer()
            .tooltip(|_, cx| {
                cx.new(|_| ui::Hint("Type a question or instruction"))
                    .into()
            })
            .child(mark)
            .on_click(run(cx, Cmd::Expand));
        let caption = t
            .base("caption", &label.into(), Role::Button)
            .h(px(28.))
            .pl(px(10.))
            .pr(px(7.))
            .gap(px(5.))
            .cursor_pointer()
            .when(listening && label != "Listening", |d| {
                d.child(glyph("mic", rgb(0x75efcd), 13.))
            })
            .child(label)
            .on_click(run(cx, Cmd::Expand));
        let action = t
            .base("badge-action", &button.into(), Role::Button)
            .size(px(21.))
            .mr(px(4.))
            .cursor_pointer()
            .rounded_full()
            .bg(rgb(0xffffff))
            .hover(|s| s.bg(rgb(0xc9fff1)))
            .active(|s| s.bg(rgb(0x75efcd)))
            .tooltip(move |_, cx| cx.new(|_| ui::Hint(button)).into())
            .child(glyph(icon, rgb(0x15243b), 15.))
            .on_click(run(cx, command));
        let pill = row()
            .gap(px(2.))
            .flex_shrink_0()
            .rounded_full()
            .h(px(31.))
            .border_1()
            .border_color(rgba(0xffffff54))
            .bg(rgba(0x182336e6))
            .text_color(rgb(0xffffff))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .shadow(vec![BoxShadow {
                color: rgba(0x08132448).into(),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(caption)
            .child(action);
        col()
            .size_full()
            .pt(px(2.))
            .items_center()
            .font_family(".SystemUIFont")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "enter" && s.focus.is_focused(w) {
                    s.command(Cmd::Expand, w, cx)
                }
            }))
            .child(symbol)
            .child(pill)
    }
}
