//! The floating command bar is the whole interactive surface. Its window
//! expands only for information that needs to stay visible or be acted on.
use super::*;
use crate::{
    chat::{Event, Prompt, recurrence},
    ui::{Theme, col, glyph, row},
    views::{drags, run},
};
use gpui::{BoxShadow, rgb, rgba};
pub(super) const WIDTH: f32 = 620.;
pub(super) const HEIGHT: f32 = 90.;
const NAVY: u32 = 0x142338;
const MINT: u32 = 0x75efcd;

#[derive(Default)]
struct Response {
    title: &'static str,
    text: String,
    actions: Vec<(&'static str, Cmd)>,
    dismiss: bool,
}

impl Panel {
    pub(super) fn resize_panel(&mut self, h: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.fit_panel(WIDTH, h, window, cx);
    }
    pub(super) fn fit_panel(
        &mut self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let desired = (width as u32, height as u32);
        if self.stage.size != desired {
            let center = self.stage.size.0 != desired.0;
            self.stage.size = desired;
            if !cx.is_test() {
                position::resize(window, cx, width, height, center);
            }
        }
    }
    fn response(&self) -> Response {
        let mut card = Response::default();
        if self.locked {
            card.title = "Emergency stop is on";
            card.text = "Screen access and control are paused.".into();
            card.actions.push(("Turn back on", Cmd::Unlock));
            return card;
        }
        if let Some(prompt) = &self.chat.prompt {
            card.dismiss = true;
            let confirm = Cmd::Chat(Event::Confirm(prompt.clone()));
            match prompt {
                Prompt::Control(..) | Prompt::EnableControl => {
                    card.title = "Allow Skyhand to control your computer?";
                    card.text = "Skyhand can click and type across apps. You can change this choice in More → Permissions.".into();
                    if let Prompt::Control(text, _) = prompt {
                        let goal = self
                            .chat
                            .clarification
                            .as_ref()
                            .map_or_else(|| text.clone(), |goal| format!("{goal} — {text}"));
                        card.text = format!("“{goal}”\n{}", card.text);
                    }
                    card.actions
                        .push(("Allow & remember", Cmd::RememberControl(prompt.clone())));
                    card.actions.push(("Only this session", confirm));
                }
                Prompt::SettingUp => {
                    let (title, body, step) = self.setup_status();
                    card.title = title;
                    card.text = body.into();
                    if let Some(i) = step {
                        card.actions.push(("Open settings", Cmd::Permission(i)));
                    } else if self.agent_access.blocked() {
                        card.actions.push(("Reconnect", Cmd::ReconnectControl));
                    }
                    card.actions.push(("Cancel", Cmd::Chat(Event::Dismiss)));
                }
                Prompt::Schedule(goal, rule) => {
                    card.title = "Run automatically when your computer is idle?";
                    card.text = format!("{} in local time\n{goal}", recurrence(rule));
                    card.actions.push(("Add schedule", confirm));
                }
                Prompt::Access(i) => {
                    if self.scan.access[*i] {
                        card.text = "Access granted. Try your request again.".into();
                    } else {
                        card.text = if self.status.is_empty() {
                            "Allow access, then check again.".into()
                        } else {
                            self.status.clone()
                        };
                        card.actions.push(("Open settings", Cmd::Permission(*i)));
                        card.actions.push(("Check again", Cmd::Refresh));
                    }
                }
                Prompt::Speech => {
                    if self.prefs.local_only {
                        card.text="Voice needs the local speech model. Local-only mode is blocking its download.".into();
                        card.actions.push(("Connections", Cmd::Visit(Page::Brains)));
                    } else {
                        card.text="Voice uses local speech recognition. Download the speech model once (about 61 MB).".into();
                        card.actions.push(("Enable voice", Cmd::Download));
                    }
                }
                Prompt::Connect => {
                    card.text =
                        "This request needs a model. Choose a local model or connect an account."
                            .into();
                    if let Some(local) = self.scan.brains.iter().find(|p| p.local) {
                        card.actions
                            .push(("Use local model", Cmd::Pin(local.id.clone())));
                    } else if self.can_download_model() {
                        card.actions
                            .push(("Download & use local model (563 MB)", Cmd::Builtin));
                    }
                    card.actions.push(("Connections", Cmd::Visit(Page::Brains)));
                }
            }
            return card;
        }
        if let Some(goal) = &self.chat.clarification {
            card.title = skyhand_brains::commands::HELP_CHOICE;
            card.text = goal.clone();
            card.dismiss = true;
            if !self.status.is_empty() && self.status != card.title {
                card.text.push_str(&format!("\n{}", self.status));
            }
            return card;
        }
        if let Some(r) = self.current() {
            let target = Target::from(r);
            let task = &r.task;
            let checked = |text: &str| {
                if skyhand_core::response::check(text).is_ok() {
                    text.to_owned()
                } else {
                    "Response hidden by Skyhand’s safety checks.".into()
                }
            };
            let body = || {
                task.answer
                    .as_deref()
                    .map(checked)
                    .unwrap_or_else(|| views::summary(task).to_owned())
            };
            match r.state.as_str() {
                "approval" => {
                    card.title = "Allow this action once?";
                    if let Some(held) = &task.held {
                        card.text = views::approval_detail(held);
                        card.actions
                            .push(("Approve once", Cmd::Review(target, true)));
                        card.actions.push(("Deny", Cmd::Review(target, false)));
                    } else {
                        card.text = "Review this action in Activity.".into();
                        card.actions.push(("Activity", Cmd::Visit(Page::Inbox)));
                    }
                }
                "question" => {
                    card.title = "Your reply";
                    if let Some(region) = self.chat.region
                        && self.chat.target == Some(target)
                        && self.chat.draft.is_empty()
                    {
                        card.actions.push((
                            "Use frame as answer",
                            Cmd::Chat(Event::AnswerFrame(target, region)),
                        ));
                    }
                    card.text = task.question.as_deref().map(checked).unwrap_or_else(body);
                    if let Some(answer) = task.answer.as_deref() {
                        card.text = format!("{}\n\n{}", checked(answer), card.text);
                    }
                }
                "running" | "paused" if r.state == "paused" || self.phase == Phase::Paused => {
                    card.title = "Paused";
                    card.text = body();
                    if card.text.is_empty() {
                        card.text = task.goal.clone();
                    }
                    if self.chat.draft.is_empty() {
                        card.actions
                            .push(("Continue", Cmd::Chat(Event::Resume(target))));
                    } else {
                        card.actions
                            .push(("Clear draft", Cmd::Chat(Event::ClearDraft)));
                    }
                }
                "running" | "queued" | "approved" | "restart" => {
                    card.title = if r.state == "running" && self.phase == Phase::WaitingForMouse {
                        "Mouse in use · Resuming when idle"
                    } else if task.query.is_some() {
                        "Answering your question"
                    } else if skyhand_session::local_launch(task, None).is_some() {
                        "Opening"
                    } else if r.state != "running" {
                        "Getting ready"
                    } else {
                        match self.phase {
                            Phase::Observing => "Looking at the window",
                            Phase::Acting => "Working",
                            Phase::Thinking => "Thinking",
                            _ => "Working",
                        }
                    };
                    card.text = task.query.clone().unwrap_or_else(|| {
                        if let Some((goal, reply)) = task.goal.rsplit_once("\nUser correction: ") {
                            skyhand_brains::commands::corrected_launch(goal, reply)
                                .unwrap_or_else(|| reply.into())
                        } else {
                            task.goal.clone()
                        }
                    });
                    if r.state == "running" {
                        card.actions.push(("Pause", Cmd::Chat(Event::Pause)));
                    }
                }
                _ if self.stage.expanded => {
                    // Opening a fresh editor must not bring the previous
                    // answer (or a previous failure) back below the field.
                }
                _ => {
                    card.text = body();
                    card.title = match r.state.as_str() {
                        "failed" => "Couldn’t finish",
                        "denied" => "Action declined",
                        "stopped" => "Stopped",
                        _ => "",
                    };
                    if card.text.is_empty() && card.title.is_empty() {
                        card.text = "Done".into();
                    }
                    card.dismiss = true;
                }
            }
        } else if self.tracking.is_some() || self.pending {
            card.title = "Getting ready";
        } else if !self.heard.is_empty() && self.status.is_empty() {
            card.text = self.heard.clone();
            card.dismiss = true;
        }
        let caption = self.live_text();
        if !caption.is_empty() {
            if !card.text.is_empty() {
                card.text.push('\n');
            }
            card.text.push_str(&caption);
        }
        if !self.status.is_empty() && self.status != card.text {
            if !card.text.is_empty() {
                card.text.push('\n');
            }
            card.text.push_str(&self.status);
            if self.subject().is_none() && !self.busy {
                card.dismiss = true;
            }
        }
        card
    }
    pub(super) fn bar(&mut self, t: Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.is_badge() {
            if self.task.focus_handle(cx).is_focused(window) {
                window.focus(&self.focus, cx);
            }
            return self.badge(t, window, cx);
        }
        let navy = rgb(NAVY);
        let mint = rgb(MINT);
        let active =
            self.busy || self.tracking.is_some() || self.subject().is_some() || self.pending;
        let listening = self.mic.is_some();
        let has_text = !self.task.read(cx).value().is_empty();
        let mut card = self.response();
        let reading = self.stage.reader.is_some()
            && !self.stage.expanded
            && self.compact_allowed()
            && !has_text;
        if reading {
            card.dismiss = true;
            card.actions
                .push((if active { "Reply" } else { "Ask Skyhand" }, Cmd::Expand));
            card.actions.push((
                if listening {
                    "Turn off microphone"
                } else {
                    "Microphone"
                },
                Cmd::Control,
            ));
        }
        let mut height = HEIGHT;
        let mut panel = col()
            .w_full()
            .rounded(px(28.))
            .overflow_hidden()
            .border_1()
            .border_color(t.edge)
            .bg(if t.dark { rgb(0x1b202a) } else { rgb(0xffffff) })
            .shadow(vec![BoxShadow {
                color: rgba(0x07192d35).into(),
                offset: point(px(0.), px(3.)),
                blur_radius: px(11.),
                spread_radius: px(0.),
                inset: false,
            }]);
        let mut circle =
            |name: &'static str, icon: &'static str, cmd: Cmd, fill: gpui::Rgba, fg: gpui::Rgba| {
                t.base(name, &name.into(), Role::Button)
                    .size(px(39.))
                    .rounded_full()
                    .bg(fill)
                    .cursor_pointer()
                    .hover(move |s| {
                        s.bg(if fill.a == 0. {
                            t.fill
                        } else {
                            fill.opacity(0.8)
                        })
                    })
                    .active(move |s| s.bg(t.pressed))
                    .tooltip(move |_, cx| cx.new(|_| ui::Hint(name)).into())
                    .child(glyph(icon, fg, 20.))
                    .on_click(run(cx, cmd))
            };
        let brand = drags(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded(px(15.))
                .bg(navy)
                .child(glyph("mark", rgb(0xffffff), 25.))
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(4.))
                        .child(glyph("spark", mint, 16.)),
                ),
        );
        let (fill, icon) = if t.dark {
            (mint, navy)
        } else {
            (navy, rgb(0xffffff))
        };
        let top = row()
            .gap(px(3.))
            .flex_shrink_0()
            .h(px(64.))
            .px(px(12.))
            .child(brand)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mx(px(11.))
                    .child(self.task.clone()),
            )
            .when(active, |d| {
                d.child(circle("Stop", "stop", Cmd::Stop, t.bad, rgb(0xffffff)))
            })
            .child(circle(
                "Draw frame",
                "frame",
                Cmd::Chat(Event::Frame),
                if self.chat.region.is_some() {
                    mint
                } else {
                    rgba(0)
                },
                if self.chat.region.is_some() {
                    navy
                } else {
                    t.muted
                },
            ))
            .when(self.compact_allowed(), |d| {
                d.child(circle("Collapse", "fold", Cmd::Compact, rgba(0), t.muted))
            })
            .child(circle(
                "More",
                "more",
                Cmd::Visit(Page::More),
                rgba(0),
                t.muted,
            ))
            .child(if listening {
                circle("Turn off microphone", "wave", Cmd::Control, mint, navy)
            } else if has_text {
                circle("Microphone", "mic", Cmd::Control, rgba(0), t.muted)
            } else {
                circle("Microphone", "mic", Cmd::Control, fill, icon)
            })
            .when(has_text, |d| {
                d.child(circle("Send", "send", Cmd::Submit, fill, icon))
            });
        // The reader temporarily occupies the badge's location. It has no
        // editor to grab focus from the window the user was working in.
        let mut editor = (!reading).then_some(top);
        if reading {
            height -= 64.;
        }
        let answering = self.current().is_some_and(|r| r.state == "question")
            && self.chat.prompt.is_none()
            && !self.locked;
        if !answering && let Some(top) = editor.take() {
            panel = panel.child(top);
        }
        if self.download.is_some() {
            height += 54.;
            panel = panel.child(self.download_row(t, cx));
        }
        let mut chip = |label: String, action: Cmd| {
            t.base(label.clone(), &label.clone().into(), Role::Button)
                .px(px(10.))
                .h(px(26.))
                .rounded_full()
                .bg(t.fill)
                .gap(px(7.))
                .text_size(px(12.))
                .child(label)
                .child(glyph("cross", t.muted, 13.))
                .on_click(run(cx, action))
        };
        if self.chat.region.is_some() || self.chat.limit.is_some() {
            height += 36.;
            panel = panel.child(
                row()
                    .h(px(36.))
                    .px(px(18.))
                    .pb(px(8.))
                    .when_some(self.chat.region, |d, r| {
                        d.child(chip(
                            format!("Frame  {} × {}", r.width, r.height),
                            Cmd::Chat(Event::RemoveFrame),
                        ))
                    })
                    .when_some(self.chat.limit, |d, m| {
                        d.child(chip(
                            format!("{} mode", m.name()),
                            Cmd::Chat(Event::ResetMode),
                        ))
                    }),
            );
        }
        if listening {
            height += 32.;
            let words = match &self.control {
                Some(ear) if !ear.ready => "Starting microphone…".into(),
                Some(ear) => views::newest(ear.words.as_deref().unwrap_or("")),
                None => "Dictating…".into(),
            };
            panel = panel.child(
                row()
                    .h(px(32.))
                    .pb(px(8.))
                    .px(px(21.))
                    .child(glyph(
                        "wave",
                        if t.dark { mint } else { rgb(0x007461) },
                        17.,
                    ))
                    .child(t.small(words).truncate()),
            );
        }
        if let Some(live) = self.live_status() {
            height += 40.;
            panel = panel.child(
                row()
                    .h(px(40.))
                    .px(px(18.))
                    .child(t.small(live).text_color(t.bad).min_w_0().flex_1())
                    .child(
                        t.button("end-live", "End Live")
                            .on_click(run(cx, Cmd::Chat(Event::EndLive))),
                    ),
            );
        }
        if !card.title.is_empty() || !card.text.is_empty() || !card.actions.is_empty() {
            let lines = card
                .text
                .lines()
                .map(|s| s.chars().count().div_ceil(68).max(1))
                .sum::<usize>()
                .min(9);
            let body_h = lines as f32 * 21. + if card.title.is_empty() { 0. } else { 24. };
            let buttons = !card.actions.is_empty();
            let h = body_h.max(30.) + 26. + if buttons { 42. } else { 0. };
            height += h;
            let body = col()
                .id("answer")
                .flex_1()
                .min_w_0()
                .h(px(body_h.max(30.)))
                .overflow_y_scroll()
                .when(!card.title.is_empty(), |d| {
                    d.child(
                        div()
                            .h(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(card.title),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .child(card.text),
                );
            let footer = col()
                .h(px(h))
                .flex_shrink_0()
                .when(!reading && !answering, |d| d.border_t_1())
                .border_color(t.line)
                .px(px(20.))
                .py(px(12.))
                .child(row().items_start().child(body).when(card.dismiss, |d| {
                    d.child(
                        t.tool("dismiss", "Dismiss", "cross", false)
                            .on_click(run(cx, Cmd::Chat(Event::Dismiss))),
                    )
                }))
                .when(buttons, |d| {
                    d.child(
                        row()
                            .mt(px(10.))
                            .children(card.actions.into_iter().enumerate().map(
                                |(i, (label, cmd))| {
                                    let button = if i == 0 {
                                        t.primary(label, label)
                                    } else {
                                        t.button(label, label)
                                    };
                                    button.h(px(30.)).rounded(px(10.)).on_click(run(cx, cmd))
                                },
                            )),
                    )
                });
            panel = panel.child(footer);
        }
        if let Some(top) = editor {
            panel = panel.child(top);
        }
        self.resize_panel(height, window, cx);
        div()
            .size_full()
            .p(px(12.))
            .text_color(t.ink)
            .text_size(px(14.))
            .line_height(px(20.))
            .font_family(".SystemUIFont")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && s.compact_allowed() {
                    s.command(Cmd::Compact, w, cx);
                }
                // A global input monitor can see the submit key's release
                // after the command starts and mistake it for a takeover.
                if !e.is_held {
                    s.chat.submit_on_release =
                        e.keystroke.key == "enter" && s.task.focus_handle(cx).is_focused(w);
                }
            }))
            .on_key_up(cx.listener(|s, e: &gpui::KeyUpEvent, w, cx| {
                if e.keystroke.key == "enter"
                    && std::mem::take(&mut s.chat.submit_on_release)
                    && s.task.focus_handle(cx).is_focused(w)
                {
                    s.command(Cmd::Submit, w, cx);
                }
            }))
            .child(panel)
    }
}
