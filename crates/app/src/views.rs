use super::*;
const BASE: u32 = 0x0b1529;
const CARD: u32 = 0x101e34;
const LINE: u32 = 0x253650;
const INK: u32 = 0xf3f6fc;
const MUTED: u32 = 0x9daec7;
const ACCENT: u32 = 0xb9f65a;
pub fn icon(name: &str) -> Option<&'static str> {
    Some(match name {
        "mark" => {
            r#"<path fill="white" d="m3 4 17 7-7 2-3 7z"/><path d="m12 13 6 6M13 5l1-2m4 4 3-1"/>"#
        }
        "inbox" => r#"<path d="M3 13l3-8h12l3 8v6H3zM3 13h5l2 3h4l2-3h5"/>"#,
        "brain" => {
            r#"<rect x="5" y="5" width="14" height="14" rx="3"/><path d="M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3M9 9h6v6H9z"/>"#
        }
        "settings" => {
            r#"<path d="M3 7h4m6 0h8M3 17h8m6 0h4"/><circle cx="10" cy="7" r="3"/><circle cx="14" cy="17" r="3"/>"#
        }
        "new" => r#"<path d="M12 5v14M5 12h14"/><circle cx="12" cy="12" r="10"/>"#,
        "shield" => r#"<path d="M12 2 4 5v6q0 7 8 11 8-4 8-11V5zM8 12l3 3 5-6"/>"#,
        "mic" => {
            r#"<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 11a7 7 0 0 0 14 0m-7 7v4"/>"#
        }
        "screen" => {
            r#"<rect x="2" y="3" width="20" height="14" rx="3"/><path d="M12 17v4m-4 0h8"/>"#
        }
        "mouse" => r#"<rect x="5" y="2" width="14" height="20" rx="7"/><path d="M12 6v4"/>"#,
        "bell" => r#"<path d="M5 11q0-8 7-8t7 8l2 6H3zm5 9q2 2 4 0"/>"#,
        "clock" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l4 2"/>"#,
        _ => return None,
    })
}
fn glyph(name: &'static str, color: u32, n: f32) -> Svg {
    svg().path(name).size(px(n)).text_color(rgb(color))
}
fn row() -> Div {
    div().flex().flex_row().items_center().gap_3()
}
fn col() -> Div {
    div().flex().flex_col().gap_2()
}
fn label(s: impl Into<SharedString>) -> Div {
    div()
        .text_color(rgb(MUTED))
        .text_size(px(13.))
        .child(s.into())
}
fn dot(color: u32) -> Div {
    div().size(px(7.)).rounded_full().bg(rgb(color))
}
fn card() -> Div {
    col()
        .p_5()
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(LINE))
        .rounded_xl()
}
fn line() -> Div {
    row()
        .py_3()
        .min_h(px(58.))
        .border_b_1()
        .border_color(rgb(LINE))
        .w_full()
}
fn heading(title: &str, sub: &str) -> Div {
    col()
        .gap_1()
        .mb_4()
        .child(
            div()
                .text_size(px(29.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(label(sub.to_owned()))
}
fn txt(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text.into())
}
fn control(id: impl Into<ElementId>, name: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(id)
        .debug_selector(|| name.to_string())
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .flex_shrink_0()
        .h(px(34.))
        .px_3()
        .rounded_lg()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if on { BASE } else { INK }))
        .bg(rgb(if on { ACCENT } else { 0x20314c }))
        .hover(move |s| s.bg(rgb(if on { 0xd2ff8f } else { 0x304868 })))
        .child(name)
}
fn button(
    cx: &mut Context<Panel>,
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on: bool,
    cmd: Cmd,
) -> Stateful<Div> {
    control(id, name, on).on_click(cx.listener(move |s, _, w, cx| s.command(cmd.clone(), w, cx)))
}
fn input(f: &Entity<Field>) -> Div {
    row()
        .flex_1()
        .rounded_lg()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(CARD))
        .px_3()
        .py_1()
        .child(f.clone())
}
fn desc(title: impl Into<SharedString>, sub: impl Into<SharedString>) -> Div {
    col()
        .flex_1()
        .gap_1()
        .overflow_hidden()
        .child(txt(title))
        .child(label(sub))
}
fn on(v: bool) -> &'static str {
    if v { "On" } else { "Off" }
}

pub(super) fn approval_detail(request: &skyhand_core::safety::Approval) -> String {
    use skyhand_core::Action;
    let action = match &request.action {
        Action::Click { id } => format!("Click control {id}"),
        Action::Key { key } => format!("Press {key}"),
        Action::TypeText { text } => format!("Type {text:?}"),
        other => format!("{other:?}"),
    };
    let target = &request.target;
    if let Some((window, control)) = target.rsplit_once(" · ")
        && let Some(name) = control.strip_prefix("AXButton ")
        && !name.is_empty()
    {
        return format!("{action} · {window} · Button “{name}”");
    }
    format!("{action} · {target}")
}

fn task_details(task: &Job) -> String {
    let mode = if task.mode == Mode::Point {
        "POINT"
    } else {
        "ACT"
    };
    let count = task.steps.len();
    let unit = if count == 1 { "step" } else { "steps" };
    let mut parts = vec![mode.to_string()];
    if task.active == COMMANDS {
        parts.push("Built-in commands".into());
    } else if !task.active.is_empty() {
        parts.push(format!("{} {}", task.active, task.model).trim().to_string());
        if matches!(task.active.as_str(), "codex" | "claude") {
            parts.push("Plan usage".into());
        } else if task.tokens > 0 || task.cost > 0. {
            parts.push(format!("{} tokens · ${:.4}", task.tokens, task.cost));
        }
    }
    parts.push(format!("{count} {unit}"));
    parts.join("  ·  ")
}
#[derive(Clone)]
struct Move(usize, String);
impl Render for Move {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        card().text_color(rgb(INK)).child(self.1.clone())
    }
}
impl Panel {
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut left = col()
            .w(px(216.))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(0x081122))
            .border_r_1()
            .border_color(rgb(0x1c2b43))
            .px_4()
            .pt(px(58.))
            .pb_5()
            .child(
                row()
                    .gap_2()
                    .mb(px(34.))
                    .child(glyph("mark", ACCENT, 25.))
                    .child(txt(PRODUCT).text_size(px(15.))),
            );
        for (i, (p, ic, name)) in [
            (Page::Tasks, "new", "New task"),
            (Page::Inbox, "inbox", "Task inbox"),
            (Page::Schedules, "clock", "Schedules"),
            (Page::Brains, "brain", "Brains"),
            (Page::Permissions, "shield", "Permissions"),
            (Page::Settings, "settings", "Settings"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = p == self.page;
            let color = if selected { ACCENT } else { MUTED };
            left = left.child(
                row()
                    .id(("nav", i))
                    .debug_selector(|| name.to_string())
                    .h(px(42.))
                    .px_3()
                    .rounded_lg()
                    .text_color(rgb(color))
                    .when(selected, |d| d.bg(rgb(0x1a302e)))
                    .hover(|s| s.bg(rgb(0x16263e)))
                    .cursor_pointer()
                    .child(glyph(ic, color, 18.))
                    .child(txt(name))
                    .on_click(cx.listener(move |s, _, w, cx| s.command(Cmd::Visit(p), w, cx))),
            );
        }
        left.child(div().flex_1())
            .child(
                row()
                    .pl_3()
                    .gap_2()
                    .child(dot(
                        if !self.using_commands() && self.scan.brains.is_empty() {
                            MUTED
                        } else {
                            ACCENT
                        },
                    ))
                    .child(
                        label(if self.checking {
                            "Checking…".to_string()
                        } else {
                            self.provider_label()
                        })
                        .truncate(),
                    ),
            )
            .child(
                label(if self.using_commands() {
                    "On device"
                } else if self.prefs.local_only {
                    "Local only"
                } else {
                    "Automatic failover"
                })
                .pl_3(),
            )
    }
    fn permissions(&self, cx: &mut Context<Self>) -> Div {
        let mut ui = col().gap_1().child(heading(
            if self.prefs.setup {
                "Permissions"
            } else {
                "Set up your desktop"
            },
            "Enable only what you need. You can change access anytime.",
        ));
        for (i, (ic, name, hint)) in [
            (
                "screen",
                "Screen Recording",
                "See controls when the accessibility tree is incomplete.",
            ),
            (
                "shield",
                "Accessibility",
                "Read controls and interact with apps.",
            ),
            (
                "mouse",
                "Input Monitoring",
                "Pause ACT when you move the mouse or press a key.",
            ),
            (
                "mic",
                "Microphone",
                "Dictate tasks using on-device speech recognition.",
            ),
            (
                "bell",
                "Notifications",
                "Get a reminder when a task needs your approval.",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            ui = ui.child(
                line()
                    .child(
                        div()
                            .p_2()
                            .rounded_lg()
                            .bg(rgb(0x182a44))
                            .child(glyph(ic, 0xc0d1ed, 19.)),
                    )
                    .child(desc(name, hint))
                    .when(self.scan.access[i], |d| {
                        d.child(txt("✓  Allowed").text_color(rgb(ACCENT)).text_sm())
                    })
                    .when(!self.scan.access[i], |d| {
                        d.child(button(
                            cx,
                            ("permission", i),
                            if cfg!(target_os = "linux") {
                                "Show instructions"
                            } else {
                                "Open settings ↗"
                            },
                            false,
                            Cmd::Permission(i),
                        ))
                    }),
            );
        }
        ui.child(
            row()
                .mt_5()
                .justify_between()
                .child(button(cx, "refresh", "Check again", false, Cmd::Refresh))
                .child(button(cx, "next", "New task  →", true, Cmd::Finish)),
        )
    }
    fn brains(&self, cx: &mut Context<Self>) -> Div {
        let mut ui = col()
            .child(heading(
                "Brains",
                "Use built-in commands or pin a model for more complex tasks.",
            ))
            .child(
                line()
                    .child(desc(
                        "Built-in commands",
                        "Point, click, type or scroll. No account or model needed.",
                    ))
                    .when(self.using_commands(), |d| {
                        d.child(label("Active").text_color(rgb(ACCENT)))
                    })
                    .when(!self.using_commands(), |d| {
                        d.child(button(
                            cx,
                            "commands",
                            "Use commands",
                            false,
                            Cmd::Pin(COMMANDS.into()),
                        ))
                    }),
            )
            .child(
                row()
                    .justify_between()
                    .child(button(
                        cx,
                        "local",
                        format!("Local only   {}", on(self.prefs.local_only)),
                        self.prefs.local_only,
                        Cmd::Local,
                    ))
                    .child(button(
                        cx,
                        "scan",
                        if self.checking {
                            "Checking…"
                        } else {
                            "Detect again"
                        },
                        false,
                        Cmd::Refresh,
                    )),
            );
        if self.scan.brains.is_empty() && !self.checking {
            ui = ui.child(
                card()
                    .child(txt("Optional models"))
                    .child(label(
                        "Start a local vision server, then choose Detect again.",
                    ))
                    .when(
                        skyhand_inference::builtin::SUPPORTED && !self.prefs.local_only,
                        |d| {
                            d.child(button(
                                cx,
                                "model",
                                "Download local model · 563 MB",
                                false,
                                Cmd::Builtin,
                            ))
                        },
                    ),
            )
        }
        for (i, brain) in self.scan.brains.iter().enumerate() {
            let selected = self.prefs.pinned == brain.id;
            let allowed = self.prefs.consent.contains(&brain.id);
            ui = ui.child(
                line()
                    .id(("provider", i))
                    .child(
                        label("⠿")
                            .text_lg()
                            .cursor_move()
                            .id(("grip", i))
                            .on_drag(Move(i, brain.label()), |v, _, _, cx| cx.new(|_| v.clone())),
                    )
                    .on_drop(cx.listener(move |s, m: &Move, _, cx| {
                        if m.0 < s.scan.brains.len() {
                            let item = s.scan.brains.remove(m.0);
                            s.scan.brains.insert(i, item);
                            s.prefs.order = s.scan.brains.iter().map(|p| p.id.clone()).collect();
                            s.persist(cx);
                            cx.notify();
                        }
                    }))
                    .child(desc(brain.label(), brain.model.clone()))
                    .when(!brain.local, |d| {
                        d.child(button(
                            cx,
                            ("share", i),
                            if allowed {
                                "Revoke access"
                            } else {
                                "Allow screen"
                            },
                            false,
                            Cmd::Share(brain.id.clone()),
                        ))
                    })
                    .child(button(
                        cx,
                        ("pin", i),
                        if selected { "Pinned" } else { "Pin" },
                        selected,
                        Cmd::Pin(brain.id.clone()),
                    )),
            );
        }
        if !self.prefs.local_only {
            ui=ui.child(label("Allow screen shares your task, visible controls and marked screenshots with that provider.").my_2())
 .child(row().gap_1().children([("anthropic","Anthropic"),("openai","OpenAI"),("gemini","Gemini"),("openrouter","OpenRouter")].into_iter().map(|(id,name)|button(cx,id,name,self.api==id,Cmd::Api(id.into()))))).child(row().child(input(&self.key)).child(button(cx,"save","Save key",false,Cmd::SaveKey)));
        }
        ui.child(
            row()
                .mt_5()
                .justify_between()
                .child(button(
                    cx,
                    "login",
                    format!("Start at login   {}", on(self.prefs.login)),
                    false,
                    Cmd::Login,
                ))
                .child(button(cx, "finish", "New task  →", true, Cmd::Finish)),
        )
    }
    fn tasks(&self, cx: &mut Context<Self>) -> Div {
        let point = self.mode == Mode::Point;
        let listening = self.mic.is_some();
        let mut ui = col()
            .pt_4()
            .child(heading(
                "New task",
                if self.using_commands() && point {
                    "Name a visible control to highlight it without clicking."
                } else if self.using_commands() {
                    "Give one command at a time. Sensitive actions pause for approval."
                } else if point {
                    "Highlight a control without clicking it."
                } else {
                    "Let the agent work. Sensitive actions pause for approval."
                },
            ))
            .child(
                card()
                    .gap_5()
                    .border_color(rgb(0x395372))
                    .child(self.task.clone())
                    .child(
                        row()
                            .gap_1()
                            .child(button(
                                cx,
                                "point",
                                "POINT",
                                point,
                                Cmd::Choose(Mode::Point),
                            ))
                            .child(button(cx, "act", "ACT", !point, Cmd::Choose(Mode::Act)))
                            .child(div().flex_1())
                            .child(
                                button(
                                    cx,
                                    "mic",
                                    if listening { "Listening…" } else { "Voice" },
                                    listening,
                                    Cmd::Mic,
                                )
                                .child(glyph(
                                    "mic",
                                    if listening { BASE } else { INK },
                                    16.,
                                )),
                            )
                            .child(button(
                                cx,
                                "go",
                                if self.busy {
                                    "Stop"
                                } else if point {
                                    "Point  ↗"
                                } else {
                                    "Run  ↗"
                                },
                                true,
                                if self.busy { Cmd::Stop } else { Cmd::Submit },
                            )),
                    ),
            )
            .child(
                row()
                    .mt_1()
                    .justify_between()
                    .child(label(
                        "Switch to the target app within 3 seconds of starting.",
                    ))
                    .child(button(cx, "pill", "Open pill", false, Cmd::Compact)),
            )
            .child(label("Try a task").mt_6());
        let suggestions = if self.using_commands() && point {
            ["Find Search", "Point to Settings", "Find Save"]
        } else if self.using_commands() {
            ["Click Search", "Type quarterly report", "Scroll down"]
        } else if point {
            [
                "Where do I turn on dark mode?",
                "Show me the search field",
                "Where can I change the view?",
            ]
        } else {
            [
                "Turn on dark mode",
                "Focus the search field",
                "Scroll down one page",
            ]
        };
        for (i, t) in suggestions.into_iter().enumerate() {
            ui = ui.child(
                line()
                    .id(("example", i))
                    .cursor_pointer()
                    .hover(|d| d.text_color(rgb(ACCENT)))
                    .child(glyph("mark", MUTED, 16.))
                    .child(t)
                    .child(div().flex_1())
                    .child(label("↖"))
                    .on_click(cx.listener(move |s, _, w, cx| s.command(Cmd::Example(t), w, cx))),
            );
        }
        ui
    }
    fn schedules(&self, cx: &mut Context<Self>) -> Div {
        let mut ui=col().child(heading("Schedules","Run ACT tasks in the background, even with this window closed."))
 .child(card().child(txt("Task")).child(self.task.clone()).child(txt("When")).child(self.cron.clone())
 .child(label("Weekdays at 8 AM by default. Enter a five-field cron expression, time:08:00, app:Finder or folder:~/Downloads."))
 .child(row().justify_end().child(button(cx,"schedule","Add schedule",true,Cmd::Schedule))));
        ui = ui
            .child(
                line()
                    .child(desc(
                        "Preapprove PDF sorting",
                        "Only move PDFs from Downloads to Documents/PDFs. Never overwrite files.",
                    ))
                    .child(button(
                        cx,
                        "sort",
                        on(self.prefs.sort_pdfs),
                        self.prefs.sort_pdfs,
                        Cmd::Sort,
                    )),
            )
            .child(button(
                cx,
                "fillpdf",
                "Use PDF sorting task",
                false,
                Cmd::Example(skyhand_daemon::PDF_RULE),
            ));
        for (i, (id, goal, expr)) in self.schedules.iter().enumerate() {
            ui = ui.child(line().child(desc(goal.clone(), expr.clone())).child(button(
                cx,
                ("remove", i),
                "Remove",
                false,
                Cmd::Remove(*id),
            )))
        }
        ui
    }
    fn settings(&self, cx: &mut Context<Self>) -> Div {
        col()
            .child(heading(
                "Settings",
                "Adjust guidance, voice and background activity.",
            ))
            .child(
                line()
                    .child(desc(
                        "Start at login",
                        "Keep the task agent running after sign-in.",
                    ))
                    .child(button(
                        cx,
                        "login",
                        on(self.prefs.login),
                        self.prefs.login,
                        Cmd::Login,
                    )),
            )
            .child(
                line()
                    .child(desc(
                        "Local grounding",
                        "Ask a local model to resolve direct-mode clicks.",
                    ))
                    .child(button(
                        cx,
                        "router",
                        on(self.prefs.router),
                        self.prefs.router,
                        Cmd::Router,
                    )),
            )
            .child(
                line()
                    .child(desc(
                        "API budget",
                        "Stop after reaching the estimated spend per task.",
                    ))
                    .child(button(
                        cx,
                        "spend",
                        format!("${:.2}", self.prefs.spend),
                        false,
                        Cmd::Spend,
                    )),
            )
            .child(
                line()
                    .child(desc("Cursor speed", "Speed of the ghost cursor animation."))
                    .child(button(
                        cx,
                        "speed",
                        format!("{}×", self.prefs.speed),
                        false,
                        Cmd::Speed,
                    )),
            )
            .child(
                line()
                    .child(desc(
                        "Idle time",
                        "Wait before using the pointer during scheduled work.",
                    ))
                    .child(button(
                        cx,
                        "idle",
                        format!("{} sec", self.prefs.idle),
                        false,
                        Cmd::Idle,
                    )),
            )
            .child(
                line()
                    .child(desc(
                        "Voice input",
                        "Transcribe your microphone on this computer.",
                    ))
                    .when(self.scan.speech, |d| d.child(label("Installed")))
                    .when(!self.scan.speech, |d| {
                        d.child(button(cx, "speech", "Download model", false, Cmd::Download))
                    }),
            )
            .child(
                line()
                    .child(desc(
                        "Read results aloud",
                        "Requires local Kokoro voice files.",
                    ))
                    .child(button(
                        cx,
                        "voice",
                        on(self.prefs.voice),
                        self.prefs.voice,
                        Cmd::Voice,
                    )),
            )
            .child(txt("Additional blocked apps").mt_4())
            .child(row().child(input(&self.filter)).child(button(
                cx,
                "save",
                "Save",
                false,
                Cmd::SaveFilter,
            )))
            .child(label(
                "Password managers and banking apps are blocked by default.",
            ))
            .child(
                row()
                    .mt_4()
                    .justify_between()
                    .child(label(format!("{PRODUCT} {}", skyhand_core::VERSION)))
                    .child(
                        label("skyhand.nexttek.io ↗")
                            .text_color(rgb(ACCENT))
                            .id("website")
                            .cursor_pointer()
                            .on_click(|_, _, cx| cx.open_url(env!("CARGO_PKG_HOMEPAGE"))),
                    ),
            )
    }
    fn inbox(&self, cx: &mut Context<Self>) -> Div {
        let mut ui = col().gap_3().child(heading(
            "Task inbox",
            "Review requests, outcomes and model usage.",
        ));
        if self.jobs.is_empty() {
            ui = ui.child(
                card()
                    .items_center()
                    .py_8()
                    .gap_3()
                    .child(glyph("inbox", ACCENT, 30.))
                    .child(txt("No tasks yet"))
                    .child(button(
                        cx,
                        "new",
                        "Start a task",
                        true,
                        Cmd::Visit(Page::Tasks),
                    )),
            )
        }
        for r in &self.jobs {
            let task = &r.task;
            let mut box_ = card()
                .child(
                    row()
                        .child(txt(task.goal.clone()).flex_1())
                        .child(label(r.state.to_uppercase()).text_color(rgb(ACCENT))),
                )
                .when(
                    !task.summary.is_empty()
                        && !(r.state == "approval" && task.summary == "Approval required"),
                    |d| d.child(task.summary.clone()),
                )
                .child(label(task_details(task)));
            if !task.latency_ms.is_empty() {
                box_ = box_.child(label(format!("Latency in ms   {:?}", task.latency_ms)))
            }
            if let Some(a) = &task.held {
                box_ = box_.child(txt(approval_detail(a)))
            }
            if r.state == "approval" || r.state == "paused" {
                box_ = box_.child(
                    row()
                        .child(button(
                            cx,
                            ("deny", r.id as usize),
                            "Deny",
                            false,
                            Cmd::Review(r.id, false),
                        ))
                        .child(button(
                            cx,
                            ("resume", r.id as usize),
                            if r.state == "approval" {
                                "Approve once"
                            } else {
                                "Resume"
                            },
                            true,
                            Cmd::Review(r.id, true),
                        )),
                )
            }
            ui = ui.child(box_);
        }
        ui
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = |state: &str| self.jobs.iter().filter(|r| r.state == state).count();
        if let Some(t) = &self.tray {
            t.update(
                count("running").max(self.busy as usize),
                count("queued"),
                count("approval"),
            )
        }
        let view = match self.page {
            Page::Start => col().child(glyph("mark", ACCENT, 45.)),
            Page::Permissions => self.permissions(cx),
            Page::Brains => self.brains(cx),
            Page::Tasks => self.tasks(cx),
            Page::Settings => self.settings(cx),
            Page::Inbox => self.inbox(cx),
            Page::Schedules => self.schedules(cx),
        };
        row()
            .gap_0()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(INK))
            .text_size(px(15.))
            .font_family(".SystemUIFont")
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "enter" && s.page == Page::Tasks {
                    s.command(Cmd::Submit, w, cx)
                }
            }))
            .child(self.sidebar(cx))
            .child(
                col()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .px(px(38.))
                    .pt(px(54.))
                    .pb_6()
                    .child(
                        div()
                            .id("content")
                            .flex_1()
                            .overflow_y_scroll()
                            .pr_2()
                            .child(view),
                    )
                    .when(!self.status.is_empty(), |d| {
                        d.child(label(self.status.clone()).text_color(rgb(0xffd699)))
                    })
                    .child(
                        row()
                            .mt_2()
                            .justify_between()
                            .child(label(if self.prefs.setup {
                                "Desktop controls"
                            } else {
                                "First-time setup"
                            }))
                            .child(label(if cfg!(windows) {
                                "Ctrl + Alt + Esc   Stop task"
                            } else if cfg!(target_os = "linux") {
                                "Alt + Esc   Stop task"
                            } else {
                                "⌥  Esc   Stop task"
                            })),
                    ),
            )
    }
}
pub struct Pill(pub WeakEntity<Panel>);
impl Render for Pill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(panel) = self.0.upgrade() else {
            window.remove_window();
            return row();
        };
        let s = panel.read(cx);
        if !s.pill {
            window.remove_window();
            return row();
        }
        let name = s.provider_label();
        let active = s.jobs.iter().find(|r| r.state == "running");
        let name = active
            .filter(|r| !r.task.active.is_empty())
            .map(|r| format!("{}  ·  Step {}", r.task.active, r.task.steps.len() + 1))
            .unwrap_or(name);
        let status = if s.mic.is_some() {
            "Listening…"
        } else if s.pending {
            "Switch to your app"
        } else if s.busy {
            active
                .and_then(|r| r.task.events.last().map(String::as_str))
                .unwrap_or("Working")
        } else if s.page == Page::Inbox {
            "Open task inbox"
        } else {
            "Ready"
        };
        let mode = s.mode;
        let click = |cmd: Cmd| {
            let weak = self.0.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |s, cx| s.command(cmd.clone(), w, cx));
            }
        };
        row()
            .size_full()
            .px_4()
            .gap_2()
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(LINE))
            .rounded_full()
            .text_color(rgb(INK))
            .text_sm()
            .child(glyph("mark", ACCENT, 23.))
            .child(
                col()
                    .id("open")
                    .flex_1()
                    .gap_0()
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(click(Cmd::Open))
                    .child(txt(status.to_owned()).truncate())
                    .child(label(name).truncate()),
            )
            .child(control("voice", "Voice", s.mic.is_some()).on_click(click(Cmd::Mic)))
            .child(
                control("point", "POINT", mode == Mode::Point)
                    .on_click(click(Cmd::Choose(Mode::Point))),
            )
            .child(control("act", "ACT", mode == Mode::Act).on_click(click(Cmd::Choose(Mode::Act))))
            .child(
                control("stop", "■  Stop", false)
                    .text_color(rgb(0xff948b))
                    .on_click(click(Cmd::Stop)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Action, safety::Approval};

    #[test]
    fn inbox_shows_local_steps_and_the_exact_approval_target() {
        let job = Job {
            mode: Mode::Act,
            active: COMMANDS.into(),
            steps: vec!["Click Search in Finder".into()],
            ..Default::default()
        };
        assert_eq!(task_details(&job), "ACT  ·  Built-in commands  ·  1 step");
        let mut request = Approval {
            action: Action::Click { id: 4 },
            target: "Mail · New Message · AXButton Send".into(),
            fingerprint: 7,
            pixels: false,
        };
        assert_eq!(
            approval_detail(&request),
            "Click control 4 · Mail · New Message · Button “Send”"
        );
        request.action = Action::TypeText {
            text: "Confirm order".into(),
        };
        request.target = "Store · Checkout · Field Notes".into();
        assert_eq!(
            approval_detail(&request),
            r#"Type "Confirm order" · Store · Checkout · Field Notes"#
        );
    }
}
