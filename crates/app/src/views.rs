use super::*;
use crate::ui::{M, Theme, col, glyph, line, row};
use gpui::{AnyElement, Toggled};

pub fn icon(name: &str) -> Option<&'static str> {
    Some(match name {
        "mark" => {
            r#"<path fill="white" d="m3 4 17 7-7 2-3 7z"/><path d="m12 13 6 6M13 5l1-2m4 4 3-1"/>"#
        }
        "inbox" => r#"<path d="M3 13l3-8h12l3 8v6H3zM3 13h5l2 3h4l2-3h5"/>"#,
        "brain" => {
            r#"<rect x="5" y="5" width="14" height="14" rx="3"/><path d="M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3M9 9h6v6H9z"/>"#
        }
        "skill" => r#"<path d="M12 6q-3-2.5-9-2v14q6-.5 9 2 3-2.5 9-2V4q-6-.5-9 2zv14"/>"#,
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
        "check" => r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#,
        "alert" => r#"<path d="M12 3 2 20h20zM12 10v4m0 3v.2"/>"#,
        "stop" => r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="white"/>"#,
        "cross" => r#"<path d="M6 6l12 12M18 6 6 18"/>"#,
        "float" => {
            r#"<rect x="2" y="4" width="20" height="16" rx="3"/><rect x="6" y="7.5" width="12" height="3.5" rx="1.75" fill="white"/>"#
        }
        _ => return None,
    })
}
pub(super) fn approval_detail(request: &skyhand_core::safety::Approval) -> String {
    use skyhand_core::Action;
    let action = match &request.action {
        Action::Click { id } => format!("Click control {id}"),
        Action::Key { key } => format!("Press {key}"),
        Action::TypeText { text } => format!("Type {text:?}"),
        Action::WebSearch { .. } => return request.target.clone(),
        Action::UseTool {
            server,
            tool,
            input,
        } => return format!("Use {tool} in {server} with {input}"),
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

pub(super) fn approval_prompt(request: &skyhand_core::safety::Approval) -> String {
    format!("Select to approve: {}", approval_detail(request))
}
fn task_details(task: &Job) -> String {
    let count = task.steps.len();
    let unit = if count == 1 { "step" } else { "steps" };
    let mut parts = vec![task.mode.name().to_string()];
    if task.active == COMMANDS {
        parts.push("Built-in commands".into());
    } else if !task.active.is_empty() {
        parts.push(format!("{} {}", task.active, task.model).trim().to_string());
        if task.tokens > 0 {
            parts.push(format!("{} tokens", task.tokens));
        }
        if task.cost > 0. {
            parts.push(format!("Est. ${:.4}", task.cost));
        } else if matches!(task.active.as_str(), "codex" | "claude") {
            parts.push("Plan usage · cost unknown".into());
        } else if task.active != "Named rule" && task.active != "builtin" {
            parts.push("Cost unknown".into());
        }
    }
    parts.push(format!("{count} {unit}"));
    parts.join("  ·  ")
}
pub(super) fn summary(task: &Job) -> &str {
    if task.summary.is_empty() || skyhand_core::response::check(&task.summary).is_ok() {
        &task.summary
    } else {
        "Response hidden by Skyhand's safety checks."
    }
}
/// How a task state reads to a person, with its symbol and color.
fn progress(state: &str, t: Theme) -> (&'static str, &'static str, gpui::Rgba) {
    match state {
        "approval" => ("Waiting for approval", "alert", t.warn),
        "running" => ("Running", "mark", t.tint),
        "queued" | "approved" | "restart" => ("Queued", "clock", t.muted),
        "paused" => ("Paused", "clock", t.warn),
        "done" => ("Done", "check", t.good),
        "failed" => ("Failed", "cross", t.bad),
        "denied" => ("Denied", "cross", t.muted),
        "stopped" => ("Stopped", "stop", t.muted),
        _ => ("Unknown", "clock", t.muted),
    }
}

fn ago(updated: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    match (now - updated).max(0) / 60_000 {
        _ if updated <= 0 => String::new(),
        0 => "Just now".into(),
        m @ 1..60 => format!("{m} min ago"),
        m @ 60..1440 => format!("{} h ago", m / 60),
        m if m < 2880 => "Yesterday".into(),
        m => format!("{} days ago", m / 1440),
    }
}

#[derive(Clone)]
struct Move(usize, String);
impl Render for Move {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .px(px(10.))
            .py(px(5.))
            .rounded(px(M.radius))
            .border_1()
            .border_color(t.edge)
            .bg(t.window)
            .text_color(t.ink)
            .text_size(px(M.text))
            .child(self.1.clone())
    }
}

/// Lets a toolbar move the window, as a title bar does. Windows and Linux
/// keep the title bar that the system draws.
fn drags(area: Div) -> Div {
    if !cfg!(target_os = "macos") {
        return area;
    }
    area.on_mouse_down(MouseButton::Left, |e, window, _| {
        if e.click_count == 2 {
            window.titlebar_double_click()
        } else {
            window.start_window_move()
        }
    })
}

fn run(cx: &mut Context<Panel>, cmd: Cmd) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |s, _: &ClickEvent, w, cx| s.command(cmd.clone(), w, cx))
}

const PAGES: [(Page, &str, &str); 7] = [
    (Page::Tasks, "new", "New task"),
    (Page::Inbox, "inbox", "Task inbox"),
    (Page::Schedules, "clock", "Schedules"),
    (Page::Brains, "brain", "Brains"),
    (Page::Permissions, "shield", "Permissions"),
    (Page::Skills, "skill", "Skills"),
    (Page::Settings, "settings", "Settings"),
];

impl Panel {
    fn sidebar(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let waiting = self.jobs.iter().filter(|r| r.state == "approval").count();
        let blocked = !self.checking && !self.scan.access[1];
        let mut left = col()
            .w(px(M.sidebar))
            .flex_shrink_0()
            .h_full()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.line)
            .child(drags(div().flex_shrink_0().h(px(
                if cfg!(target_os = "macos") {
                    M.bar
                } else {
                    10.
                },
            ))));
        for (i, (page, symbol, name)) in PAGES.into_iter().enumerate() {
            if i == 0 || i == 3 {
                left = left.child(
                    t.small(if i == 0 { "Tasks" } else { "Setup" })
                        .font_weight(FontWeight::SEMIBOLD)
                        .px(px(18.))
                        .pt(px(if i == 0 { 0. } else { 14. }))
                        .pb(px(4.)),
                );
            }
            let selected = page == self.page;
            // A filled row on the Mac, a quiet row with a marker on Windows.
            let solid = selected && t.active && cfg!(target_os = "macos");
            let ink = if solid { t.on_accent } else { t.ink };
            let tint = if solid { t.on_accent } else { t.tint };
            let fill = t.fill;
            left = left.child(
                row()
                    .id(("nav", i))
                    .debug_selector(move || name.to_string())
                    .role(Role::Tab)
                    .aria_label(name)
                    .aria_selected(selected)
                    .tab_index(0)
                    .focusable()
                    .relative()
                    .mx(px(8.))
                    .mb(px(1.))
                    .h(px(M.nav))
                    .px(px(8.))
                    .rounded(px(M.radius))
                    .border_1()
                    .border_color(gpui::rgba(0))
                    .focus_visible(move |s| s.border_color(t.accent))
                    .cursor_default()
                    .text_color(ink)
                    .when(selected, |d| d.bg(if solid { t.accent } else { t.fill }))
                    .when(!selected && !cfg!(target_os = "macos"), |d| {
                        d.hover(move |s| s.bg(fill))
                    })
                    .when(selected && cfg!(windows), |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .top(px((M.nav - 18.) / 2.))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(t.accent),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .child(glyph(symbol, tint, 16.))
                    .child(div().flex_1().truncate().child(name))
                    .when(page == Page::Inbox && waiting > 0, |d| {
                        d.child(
                            div()
                                .min_w(px(18.))
                                .px(px(5.))
                                .rounded_full()
                                .bg(if solid { t.on_accent } else { t.warn })
                                .text_color(if solid { t.accent } else { t.window })
                                .text_size(px(M.small))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_center()
                                .child(waiting.to_string()),
                        )
                    })
                    .when(page == Page::Permissions && blocked, |d| {
                        d.child(glyph("alert", if solid { ink } else { t.warn }, 14.))
                    })
                    .on_click(run(cx, Cmd::Visit(page))),
            );
        }
        left.child(div().flex_1()).child(
            col()
                .px(px(18.))
                .pb(px(12.))
                .child(div().truncate().child(if self.checking {
                    "Checking…".to_string()
                } else {
                    self.provider_label()
                }))
                .child(t.small(if self.using_commands() {
                    "On device"
                } else if self.prefs.local_only {
                    "Local only"
                } else {
                    "Automatic failover"
                })),
        )
    }

    fn toolbar(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let title = PAGES
            .iter()
            .find(|p| p.0 == self.page)
            .map_or(PRODUCT, |p| p.2);
        let refresh = if self.checking {
            "Checking…"
        } else if self.page == Page::Brains {
            "Detect again"
        } else {
            "Check again"
        };
        drags(row())
            .flex_shrink_0()
            .h(px(M.bar))
            .px(px(20.))
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .id("title")
                    .role(Role::Heading)
                    .aria_label(title)
                    .flex_1()
                    .text_size(px(M.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(
                matches!(self.page, Page::Brains | Page::Permissions | Page::Skills),
                |d| d.child(t.button("refresh", refresh).on_click(run(cx, Cmd::Refresh))),
            )
            .when(self.page == Page::Tasks, |d| {
                d.child(
                    t.tool("pill", "Show floating bar", "float", false)
                        .on_click(run(cx, Cmd::Compact)),
                )
            })
    }

    /// Only a click here turns input back on. No voice command or model can.
    fn emergency(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        row()
            .flex_shrink_0()
            .px(px(20.))
            .py(px(10.))
            .gap(px(10.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.warn.opacity(0.1))
            .child(glyph("alert", t.warn, 18.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Emergency stop is on"),
                    )
                    .child(t.small("Skyhand cannot look, click or type. Everything that was running or waiting was cancelled.")),
            )
            .child(
                t.primary("unlock", "Turn back on")
                    .on_click(run(cx, Cmd::Unlock)),
            )
    }

    fn status_bar(&self, t: Theme) -> Div {
        row()
            .flex_shrink_0()
            .min_h(px(28.))
            .px(px(20.))
            .py(px(5.))
            .border_t_1()
            .border_color(t.line)
            .when_some(self.live_status(), |d, status| {
                d.child(t.small(status).text_color(t.bad).mr(px(10.)))
            })
            .child(
                // Messages can carry instructions, so they wrap instead of ending in dots.
                t.small(if !self.status.is_empty() {
                    self.status.clone()
                } else if self.busy {
                    "Working".into()
                } else {
                    "Ready".into()
                })
                .flex_1()
                .min_w_0()
                .when(!self.status.is_empty(), |d| d.text_color(t.ink)),
            )
            .child(
                t.small(if cfg!(windows) {
                    "Ctrl+Alt+Esc is the emergency stop"
                } else if cfg!(target_os = "linux") {
                    "Alt+Esc is the emergency stop"
                } else {
                    "⌥⎋ is the emergency stop"
                })
                .flex_shrink_0(),
            )
    }

    /// The overlay bar of a scrolling area. It appears when there is more to see.
    fn scrollbar(&self, t: Theme, area: usize, cx: &mut Context<Self>) -> Div {
        let handle = self.scrolls[area].clone();
        let view = handle.bounds().size.height - px(4.);
        let hidden = handle.max_offset().y;
        if hidden < px(1.) || view < px(40.) {
            return div();
        }
        let length = (view * (view / (view + hidden))).max(px(28.));
        let travel = view - length;
        let top = travel * (-handle.offset().y / hidden).clamp(0., 1.);
        div()
            .absolute()
            .top(px(2.) + top)
            .right(px(2.))
            .w(px(7.))
            .h(length)
            .rounded_full()
            .bg(t.ink.opacity(0.28))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                    s.grab = Some((area, e.position.y, handle.offset().y, hidden / travel));
                }),
            )
    }

    fn scrolling(
        &self,
        t: Theme,
        id: &'static str,
        area: usize,
        children: Vec<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id(id)
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scrolls[area])
                    .children(children),
            )
            .child(self.scrollbar(t, area, cx))
    }

    fn permissions(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let rows: Vec<_> = [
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
                "Pause Control when you move the mouse or press a key.",
            ),
            (
                "mic",
                "Microphone",
                "Control your computer by voice and dictate tasks. Speech stays on this device.",
            ),
            (
                "bell",
                "Notifications",
                "Get a reminder when a task needs your approval.",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (symbol, name, hint))| {
            line()
                .child(glyph(symbol, t.tint, 20.))
                .child(t.setting(name, hint).flex_1().px_0().py_0().min_h_0())
                .child(if self.scan.access[i] {
                    row()
                        .gap(px(4.))
                        .text_color(t.muted)
                        .child(glyph("check", t.good, 14.))
                        .child("Allowed")
                        .into_any_element()
                } else {
                    t.button(
                        ("permission", i),
                        if cfg!(target_os = "linux") {
                            "Show instructions"
                        } else {
                            "Open settings…"
                        },
                    )
                    .on_click(run(cx, Cmd::Permission(i)))
                    .into_any_element()
                })
        })
        .collect();
        col()
            .when(!self.prefs.setup, |d| {
                d.child(
                    div()
                        .mb(px(12.))
                        .child("Choose what Skyhand may use. You can change this at any time."),
                )
            })
            .child(t.group("", rows))
            .when(!self.prefs.setup, |d| {
                d.child(
                    row()
                        .justify_end()
                        .child(t.primary("next", "Continue").on_click(run(cx, Cmd::Finish))),
                )
            })
    }

    fn brains(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut models: Vec<gpui::AnyElement> = vec![
            t.setting(
                "Built-in commands",
                "Point, click, type or scroll. No account or model needed.",
            )
            .child(if self.using_commands() {
                row()
                    .gap(px(4.))
                    .text_color(t.muted)
                    .child(glyph("check", t.good, 14.))
                    .child("Active")
                    .into_any_element()
            } else {
                t.button("commands", "Use commands")
                    .on_click(run(cx, Cmd::Pin(COMMANDS.into())))
                    .into_any_element()
            })
            .into_any_element(),
        ];
        for (i, brain) in self.scan.brains.iter().enumerate() {
            let selected = self.prefs.pinned == brain.id;
            let allowed = self.prefs.consent.contains(&brain.id);
            models.push(
                t.setting(brain.label(), brain.model.clone())
                    .id(("provider", i))
                    .on_drag(Move(i, brain.label()), |v, _, _, cx| cx.new(|_| v.clone()))
                    .drag_over::<Move>(move |s, _, _, _| s.bg(t.fill))
                    .on_drop(cx.listener(move |s, m: &Move, _, cx| {
                        if m.0 < s.scan.brains.len() {
                            let item = s.scan.brains.remove(m.0);
                            s.scan.brains.insert(i, item);
                            s.prefs.order = s.scan.brains.iter().map(|p| p.id.clone()).collect();
                            s.persist(cx);
                            cx.notify();
                        }
                    }))
                    .when(!brain.local, |d| {
                        d.child(
                            t.button(
                                ("share", i),
                                if allowed {
                                    "Revoke access"
                                } else {
                                    "Allow screen"
                                },
                            )
                            .on_click(run(cx, Cmd::Share(brain.id.clone()))),
                        )
                    })
                    .child(if selected {
                        t.primary(("pin", i), "Pinned")
                            .on_click(run(cx, Cmd::Pin(brain.id.clone())))
                    } else {
                        t.button(("pin", i), "Pin")
                            .on_click(run(cx, Cmd::Pin(brain.id.clone())))
                    })
                    .into_any_element(),
            );
        }
        if self.scan.brains.is_empty() {
            models.push(
                t.setting(
                    if self.checking {
                        "Looking for models…"
                    } else {
                        "No models found"
                    },
                    "Start a local vision server, then choose Detect again.",
                )
                .when(
                    skyhand_inference::builtin::SUPPORTED && !self.prefs.local_only,
                    |d| {
                        d.child(
                            t.button("model", "Download local model (563 MB)")
                                .on_click(run(cx, Cmd::Builtin)),
                        )
                    },
                )
                .into_any_element(),
            );
        }
        let several = self.scan.brains.len() > 1;
        let ui = col()
            .child(t.group("Available", models))
            .when(several, |d| {
                d.child(
                    t.small("If one model fails, the next one is tried. Drag to change the order.")
                        .mt(px(-12.))
                        .mb(px(18.)),
                )
            })
            .child(
                t.group(
                    "Privacy",
                    [t.setting(
                        "Local only",
                        "Turn off cloud models and block model downloads.",
                    )
                    .child(
                        t.switch("local", "Local only", self.prefs.local_only)
                            .on_click(run(cx, Cmd::Local)),
                    )],
                ),
            );
        if self.prefs.local_only {
            return ui;
        }
        const APIS: [(&str, &str); 4] = [
            ("anthropic", "Anthropic"),
            ("openai", "OpenAI"),
            ("gemini", "Gemini"),
            ("openrouter", "OpenRouter"),
        ];
        let focused = self.key.focus_handle(cx).is_focused(window);
        let choices = APIS.map(|(id, name)| (name.into(), self.api == id));
        ui.child(t.group(
            "API keys",
            [
                line()
                    .child(div().flex_1().child("Provider"))
                    .child(t.segments("api", cx, choices, |s: &mut Panel, i, w, cx| {
                        s.command(Cmd::Api(APIS[i].0.into()), w, cx)
                    })),
                line()
                    .child(t.frame(focused).child(self.key.clone()))
                    .child(t.button("save", "Save key").on_click(run(cx, Cmd::SaveKey))),
            ],
        ))
        .child(
            t.small("Allow screen shares your task, visible controls, marked screenshots, and the skills and MCP results that a task uses with that provider.")
                .mt(px(-12.)),
        )
    }

    fn skills(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = &self.prefs;
        let add = |field: &Entity<Field>, cx: &App| {
            t.frame(field.focus_handle(cx).is_focused(window))
                .child(field.clone())
        };
        let mut servers: Vec<AnyElement> = vec![];
        for (i, server) in self.scan.servers.iter().enumerate() {
            let hint = format!("{}  ·  From {}", server.summary(), server.source);
            let id = server.id();
            servers.push(
                t.setting(server.name.clone(), hint)
                    .when(server.own(), |d| {
                        d.child(
                            t.button(("remove-server", i), "Remove")
                                .on_click(run(cx, Cmd::RemoveServer(id.clone()))),
                        )
                    })
                    .child(
                        t.switch(("server", i), server.name.clone(), p.servers.contains(&id))
                            .on_click(run(cx, Cmd::Server(id))),
                    )
                    .into_any_element(),
            );
        }
        servers.push(
            line()
                .child(add(&self.server, cx))
                .child(
                    t.button("add-server", "Add server")
                        .on_click(run(cx, Cmd::AddServer)),
                )
                .into_any_element(),
        );
        let all = &self.scan.skills;
        let on = skyhand_skills::enabled(all, &p.skills).len();
        let every = on > 0 && on == all.len();
        let found = match all.len() {
            0 if self.checking => "Looking for skills…".into(),
            0 => "No skills on this computer yet".into(),
            n => format!("{on} of {n} turned on"),
        };
        let mut ui = col()
            .when(self.using_commands(), |d| {
                d.child(
                    t.group(
                        "",
                        [t.setting(
                            "Skills need a model",
                            "Built-in commands run one step and cannot use skills or servers.",
                        )
                        .child(
                            t.button("choose", "Choose a model")
                                .on_click(run(cx, Cmd::Visit(Page::Brains))),
                        )],
                    ),
                )
            })
            .child(t.group(
                "Skills",
                [
                    t.setting("Use all skills", found).child(
                        t.switch("every", "Use all skills", every)
                            .on_click(run(cx, Cmd::Skills(!every))),
                    ),
                    line()
                        .child(add(&self.skill, cx))
                        .child(
                            t.button("add-skill", "Add skill")
                                .on_click(run(cx, Cmd::AddSkill)),
                        )
                        .child(
                            t.button("folder", "Choose folder…")
                                .on_click(run(cx, Cmd::SkillFolder)),
                        ),
                ],
            ))
            .child(
                t.small("A skill tells the model how to do something. Add only skills you trust. Skyhand reads them and never runs their scripts, so a skill that needs a terminal may not work.")
                    .mt(px(-12.))
                    .mb(px(18.)),
            )
            .child(t.group("MCP servers", servers))
            .child(
                t.small(if p.local_only {
                    "Local only is on in Brains, so Skyhand does not use MCP servers."
                } else {
                    "Tools that only look something up run on their own. Others wait for your approval. Servers that need a sign-in do not work yet."
                })
                .mt(px(-12.))
                .mb(px(18.)),
            );
        // Each assistant's skills in a box of their own.
        let mut i = 0usize;
        for group in all.chunk_by(|a, b| a.source == b.source) {
            let rows: Vec<_> = group
                .iter()
                .map(|skill| {
                    i += 1;
                    let id = skill.id();
                    let hint = match skill.description.char_indices().nth(140) {
                        Some((end, _)) => format!("{}…", skill.description[..end].trim_end()),
                        None => skill.description.clone(),
                    };
                    t.setting(skill.name.clone(), hint)
                        .when(skill.own(), |d| {
                            d.child(
                                t.button(("remove-skill", i), "Remove")
                                    .on_click(run(cx, Cmd::RemoveSkill(id.clone()))),
                            )
                        })
                        .child(
                            t.switch(("skill", i), skill.name.clone(), p.skills.contains(&id))
                                .on_click(run(cx, Cmd::Skill(id))),
                        )
                })
                .collect();
            ui = ui.child(t.group(
                match group[0].source {
                    PRODUCT => "Added in Skyhand",
                    other => other,
                },
                rows,
            ));
        }
        ui
    }

    fn tasks(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let listening = self.mic.is_some() && self.control.is_none();
        let focused = self.task.focus_handle(cx).is_focused(window);
        let hint = match (self.using_commands(), self.mode) {
            (true, Mode::Ask) => {
                "Ask what you can click or where a control is. For other questions, choose a model in Brains."
            }
            (false, Mode::Ask) => {
                "Skyhand looks at the window and answers. It never clicks or types."
            }
            (true, Mode::Guide) => {
                "Name a visible control. Skyhand highlights it without clicking."
            }
            (false, Mode::Guide) => "Skyhand highlights a control without clicking it.",
            (true, Mode::Control) => {
                "Give one command at a time. Sensitive actions wait for approval."
            }
            (false, Mode::Control) => {
                "Skyhand works on its own. Sensitive actions wait for approval."
            }
        };
        let examples = match (self.using_commands(), self.mode) {
            (true, Mode::Ask) => [
                "What can I click?",
                "Where is Search?",
                "Where is Settings?",
            ],
            (false, Mode::Ask) => [
                "What is this window for?",
                "Summarize what is on screen",
                "What should I do next?",
            ],
            (true, Mode::Guide) => [
                "Find Search",
                "Point to Settings",
                "Circle Search then box Settings then draw an arrow to Save",
            ],
            (true, Mode::Control) => [
                "Search for events near me",
                "Click Search",
                "Type quarterly report",
            ],
            (false, Mode::Guide) => [
                "Where do I turn on dark mode?",
                "Show me the search field",
                "Where can I change the view?",
            ],
            (false, Mode::Control) => [
                "Turn on dark mode",
                "Focus the search field",
                "Scroll down one page",
            ],
        };
        let rows: Vec<_> = examples
            .into_iter()
            .enumerate()
            .map(|(i, text)| {
                line()
                    .id(("example", i))
                    .role(Role::Button)
                    .aria_label(text)
                    .tab_index(0)
                    .focusable()
                    .focus_visible(move |s| s.bg(t.fill))
                    .cursor_default()
                    .hover(move |s| s.bg(t.fill))
                    .active(move |s| s.bg(t.pressed))
                    .min_h(px(M.nav))
                    .py(px(3.))
                    .child(glyph("mark", t.muted, 14.))
                    .child(text)
                    .on_click(run(cx, Cmd::Example(text)))
            })
            .collect();
        let control = self.control.is_some();
        col()
            .child(t.group(
                "Voice control",
                [t.setting(
                    "Control this computer by voice",
                    "Voice uses your selected mode. Choose Control to click or type. Say “Stop listening” to finish.",
                )
                .child(
                    t.switch("control", "Control this computer by voice", control)
                        .on_click(run(cx, Cmd::Control)),
                )],
            ))
            .child(
                t.frame(focused)
                    .flex_none()
                    .w_full()
                    .h(px(M.button + 8.))
                    .child(self.task.clone()),
            )
            .child(
                row()
                    .mt(px(10.))
                    .child(t.segments(
                        "mode",
                        cx,
                        Mode::ALL.map(|mode| (mode.name().into(), self.mode == mode)),
                        |s: &mut Panel, i, w, cx| s.command(Cmd::Choose(Mode::ALL[i]), w, cx),
                    ))
                    .child(div().flex_1())
                    .child(
                        t.tool(
                            "mic",
                            if listening { "Stop dictating" } else { "Dictate" },
                            "mic",
                            listening,
                        )
                        .on_click(run(cx, Cmd::Mic)),
                    )
                    .when_some(self.subject().filter(|r| can_follow(r) && self.editing.is_none()), |d, r| {
                        d.child(t.button("compose", "Follow up").on_click(run(cx, Cmd::Compose(r.into()))))
                    })
                    .child(if self.busy {
                        t.button("go", "Stop").on_click(run(cx, Cmd::Stop))
                    } else {
                        t.primary("go", "Start").on_click(run(cx, Cmd::Submit))
                    }),
            )
            .child(
                col()
                    .mt(px(10.))
                    .mb(px(22.))
                    .child(t.small(hint))
                    .child(t.small(
                        "Skyhand uses the app behind this window. After you start, you have 3 seconds to switch to another one.",
                    )),
            )
            .child(self.live_answer(t))
            .child(t.group("Examples", rows))
    }

    fn schedules(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let field = |name: &'static str, f: &Entity<Field>, cx: &App| {
            line()
                .child(div().w(px(48.)).flex_shrink_0().child(name))
                .child(
                    t.frame(f.focus_handle(cx).is_focused(window))
                        .child(f.clone()),
                )
        };
        let form = [
            field("Task", &self.task, cx),
            field("When", &self.cron, cx),
            line()
                .child(
                    t.small("Weekdays at 8 AM if left empty. Enter a five-field cron expression, time:08:00, app:Finder or folder:~/Downloads.")
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    t.primary("schedule", "Add schedule")
                        .on_click(run(cx, Cmd::Schedule)),
                ),
        ];
        let saved: Vec<_> = self
            .schedules
            .iter()
            .enumerate()
            .map(|(i, (id, goal, rule))| {
                t.setting(goal.clone(), rule.clone()).child(
                    t.button(("remove", i), "Remove")
                        .on_click(run(cx, Cmd::Remove(*id))),
                )
            })
            .collect();
        col()
            .child(t.group("New schedule", form))
            .child(if saved.is_empty() {
                t.group(
                    "Scheduled",
                    [line().text_color(t.muted).child("No schedules yet")],
                )
            } else {
                t.group("Scheduled", saved)
            })
            .child(
                t.group(
                    "PDF sorting",
                    [
                        t.setting(
                            "Preapprove PDF sorting",
                            "Only move PDFs from Downloads to Documents/PDFs. Never overwrite files.",
                        )
                        .child(
                            t.switch("sort", "Preapprove PDF sorting", self.prefs.sort_pdfs)
                                .on_click(run(cx, Cmd::Sort)),
                        ),
                        t.setting("Sorting task", "Fill in the task above.").child(
                            t.button("fillpdf", "Use PDF sorting task")
                                .on_click(run(cx, Cmd::Example(skyhand_daemon::PDF_RULE))),
                        ),
                    ],
                ),
            )
            .child(
                t.small("Schedules run Control tasks in the background, even with this window closed.")
                    .mt(px(-8.)),
            )
    }

    fn settings(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        const SPEND: [(f64, &str); 4] = [(0.25, "$0.25"), (1., "$1"), (2., "$2"), (5., "$5")];
        const SPEED: [(f32, &str); 4] = [(0.5, "0.5×"), (1., "1×"), (1.5, "1.5×"), (2., "2×")];
        const SENSITIVITY: [(f32, &str); 3] = [(0.3, "Low"), (0.5, "Normal"), (0.65, "High")];
        const IDLE: [(u64, &str); 4] =
            [(30, "30 s"), (60, "1 min"), (120, "2 min"), (300, "5 min")];
        let p = &self.prefs;
        let spend = SPEND.map(|(v, name)| (name.into(), p.spend == v));
        let speed = SPEED.map(|(v, name)| (name.into(), p.speed == v));
        let idle = IDLE.map(|(v, name)| (name.into(), p.idle == v));
        let sensitivity = SENSITIVITY.map(|(v, name)| (name.into(), p.sensitivity == v));
        let focused = self.filter.focus_handle(cx).is_focused(window);
        col()
            .child(
                t.group(
                    "General",
                    [
                        t.setting(
                            "Start at login",
                            "Keep the task agent running after sign-in.",
                        )
                        .child(
                            t.switch("login", "Start at login", p.login)
                                .on_click(run(cx, Cmd::Login)),
                        ),
                        t.setting(
                            "Local grounding",
                            "Ask a local model to resolve direct-mode clicks.",
                        )
                        .child(
                            t.switch("router", "Local grounding", p.router)
                                .on_click(run(cx, Cmd::Router)),
                        ),
                        t.setting("API budget", "Stop a task at this estimated cost.")
                            .child(t.segments("spend", cx, spend, |s: &mut Panel, i, w, cx| {
                                s.command(Cmd::Spend(SPEND[i].0), w, cx)
                            })),
                    ],
                ),
            )
            .child(
                t.group(
                    "Pointer",
                    [
                        t.setting("Cursor speed", "How fast the on-screen pointer moves.")
                            .child(t.segments("speed", cx, speed, |s: &mut Panel, i, w, cx| {
                                s.command(Cmd::Speed(SPEED[i].0), w, cx)
                            })),
                        t.setting(
                            "Idle time",
                            "Wait this long before using the pointer for scheduled work.",
                        )
                        .child(t.segments(
                            "idle",
                            cx,
                            idle,
                            |s: &mut Panel, i, w, cx| s.command(Cmd::Idle(IDLE[i].0), w, cx),
                        )),
                    ],
                ),
            )
            .child(
                t.group(
                    "Voice",
                    [
                        t.setting(
                            "Voice input",
                            "Recognize speech on this computer. The download is 61 MB.",
                        )
                        .child(if self.scan.speech {
                            row()
                                .gap(px(4.))
                                .text_color(t.muted)
                                .child(glyph("check", t.good, 14.))
                                .child("Installed")
                                .into_any_element()
                        } else {
                            t.button("speech", "Download model")
                                .on_click(run(cx, Cmd::Download))
                                .into_any_element()
                        }),
                        t.setting(
                            "Sensitivity",
                            "Choose Low for a noisy room or High if you speak softly.",
                        )
                        .child(t.segments(
                            "sensitivity",
                            cx,
                            sensitivity,
                            |s: &mut Panel, i, w, cx| {
                                s.command(Cmd::Sensitivity(SENSITIVITY[i].0), w, cx)
                            },
                        )),
                        t.setting("Read results aloud", "Requires local Kokoro voice files.")
                            .child(
                                t.switch("voice", "Read results aloud", p.voice)
                                    .on_click(run(cx, Cmd::Voice)),
                            ),
                    ],
                ),
            )
            .child(t.group("Microphone", self.microphones(t, cx)))
            .child(self.experience_settings(t, cx))
            .child(
                t.group(
                    "Additional blocked apps",
                    [line()
                        .child(t.frame(focused).child(self.filter.clone()))
                        .child(t.button("save", "Save").on_click(run(cx, Cmd::SaveFilter)))],
                ),
            )
            .child(
                t.small("Password managers and banking apps are blocked by default.")
                    .mt(px(-12.))
                    .mb(px(18.)),
            )
            .child(
                t.group(
                    "About",
                    [
                        t.setting(PRODUCT, format!("Version {}", skyhand_core::VERSION))
                            .child(
                                t.button("website", "Open GitHub page")
                                    .on_click(|_, _, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY"))),
                            ),
                    ],
                ),
            )
    }

    /// One row for each microphone, as in the sound settings of the system.
    fn microphones(&self, t: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let chosen = &self.prefs.microphone;
        let connected = &self.scan.microphones;
        let mut rows = vec![(String::new(), "System default".to_owned())];
        rows.extend(connected.iter().map(|name| (name.clone(), name.clone())));
        if !chosen.is_empty() && !connected.contains(chosen) {
            let hint = format!("{chosen} (not connected, using the system default)");
            rows.push((chosen.clone(), hint));
        }
        rows.into_iter()
            .enumerate()
            .map(|(i, (name, label))| {
                let on = *chosen == name;
                line()
                    .id(("microphone", i))
                    .debug_selector(|| label.clone())
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .tab_index(0)
                    .focusable()
                    .focus_visible(move |s| s.bg(t.fill))
                    .cursor_default()
                    .hover(move |s| s.bg(t.fill))
                    .active(move |s| s.bg(t.pressed))
                    .min_h(px(M.nav))
                    .py(px(3.))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(on, |d| d.child(glyph("check", t.tint, 14.)))
                    .on_click(run(cx, Cmd::Microphone(name)))
                    .into_any_element()
            })
            .collect()
    }

    /// The task shown beside the list: the chosen one, else the first that
    /// needs an answer, else the newest.
    pub(super) fn picked(&self) -> Option<usize> {
        self.jobs
            .iter()
            .position(|r| Some(r.id) == self.choice)
            .or_else(|| self.jobs.iter().position(|r| r.state == "approval"))
            .or((!self.jobs.is_empty()).then_some(0))
    }

    fn inbox(&self, t: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(picked) = self.picked() else {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(glyph("inbox", t.muted, 34.))
                .child(
                    div()
                        .text_size(px(M.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No tasks yet"),
                )
                .child(t.small("Tasks you start appear here.").mb(px(8.)))
                .child(
                    t.button("new", "Start a task")
                        .on_click(run(cx, Cmd::Visit(Page::Tasks))),
                );
        };
        let focused = self.list.is_focused(window) && t.active;
        let mut tasks = vec![];
        for (i, r) in self.jobs.iter().enumerate() {
            let (state, symbol, color) = progress(&r.state, t);
            let on = i == picked;
            let solid = on && focused;
            let id = r.id;
            tasks.push(
                row()
                    .id(("task", i))
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{}, {state}", r.task.goal))
                    .aria_selected(on)
                    .flex_shrink_0()
                    .mx(px(6.))
                    .mt(px(if i == 0 { 6. } else { 1. }))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(M.radius))
                    .cursor_default()
                    .when(on, |d| d.bg(if solid { t.accent } else { t.fill }))
                    .when(solid, |d| d.text_color(t.on_accent))
                    .child(glyph(symbol, if solid { t.on_accent } else { color }, 15.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(r.task.goal.clone()))
                            .child(
                                t.small(state)
                                    .truncate()
                                    .when(solid, |d| d.text_color(t.on_accent.opacity(0.85))),
                            ),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.choice = Some(id);
                        cx.notify()
                    }))
                    .into_any_element(),
            );
        }
        row()
            .items_stretch()
            .gap_0()
            .flex_1()
            .min_h_0()
            .child(
                col()
                    .id("list")
                    .role(Role::ListBox)
                    .aria_label("Tasks")
                    .track_focus(&self.list)
                    .tab_index(0)
                    .w(px(M.sidebar + 20.))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(t.line)
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                        let Some(at) = s.picked() else { return };
                        let next = match e.keystroke.key.as_str() {
                            "up" => at.saturating_sub(1),
                            "down" => (at + 1).min(s.jobs.len() - 1),
                            "home" => 0,
                            "end" => s.jobs.len() - 1,
                            _ => return,
                        };
                        s.choice = Some(s.jobs[next].id);
                        s.scrolls[1].scroll_to_item(next);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(self.scrolling(t, "tasks", 1, tasks, cx)),
            )
            .child(self.scrolling(
                t,
                "detail",
                2,
                vec![self.detail(t, picked, cx).into_any_element()],
                cx,
            ))
    }

    fn detail(&self, t: Theme, picked: usize, cx: &mut Context<Self>) -> Div {
        let r = &self.jobs[picked];
        let task = &r.task;
        let (state, symbol, color) = progress(&r.state, t);
        let when = ago(r.updated);
        let held = r.state == "approval";
        let mut ui = col()
            .p(px(20.))
            .child(
                div()
                    .text_size(px(M.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(task.goal.clone()),
            )
            .child(
                row()
                    .gap(px(5.))
                    .mt(px(3.))
                    .mb(px(14.))
                    .text_color(t.muted)
                    .child(glyph(symbol, color, 14.))
                    .child(if when.is_empty() {
                        state.to_string()
                    } else {
                        format!("{state}  ·  {when}")
                    }),
            );
        if held || r.state == "paused" {
            ui = ui.child(
                col()
                    .mb(px(18.))
                    .p(px(14.))
                    .gap(px(12.))
                    .rounded(px(M.group))
                    .border_1()
                    .border_color(t.warn.opacity(0.6))
                    .bg(t.warn.opacity(0.1))
                    .child(match &task.held {
                        Some(a) => col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Skyhand wants to:"),
                            )
                            .child(approval_detail(a)),
                        None => col().child("This task is paused."),
                    })
                    .child(
                        row()
                            .justify_end()
                            .child(
                                t.button(("deny", r.id as usize), "Deny")
                                    .on_click(run(cx, Cmd::Review(r.into(), false))),
                            )
                            .child(
                                t.primary(
                                    ("resume", r.id as usize),
                                    if held { "Approve once" } else { "Resume" },
                                )
                                .on_click(run(cx, Cmd::Review(r.into(), true))),
                            ),
                    ),
            );
        } else if let Some(a) = &task.held {
            ui = ui.child(div().mb(px(14.)).child(approval_detail(a)));
        }
        if !task.summary.is_empty() && !(held && task.summary == "Approval required") {
            ui = ui.child(div().mb(px(18.)).child(summary(task).to_owned()));
        }
        if !self.locked && can_follow(r) && self.editing.is_none() {
            ui = ui.child(
                row()
                    .mb(px(14.))
                    .when(self.phase == Phase::Paused && r.state == "running", |d| {
                        d.child(
                            t.button("continue", "Continue")
                                .on_click(run(cx, Cmd::Resume)),
                        )
                    })
                    .child(
                        t.button("follow", "Follow up")
                            .on_click(run(cx, Cmd::Compose(r.into()))),
                    )
                    .child(t.small(format!("Continue in {} mode", task.mode.name()))),
            );
        } else if task.active == COMMANDS || task.brain == COMMANDS {
            ui = ui.child(t.small("Built-in commands run one step. Start a new task with the whole replacement command.").mb(px(12.)));
        }
        if !task.steps.is_empty() {
            ui = ui.child(t.group(
                "Steps",
                task.steps.iter().enumerate().map(|(i, step)| {
                    line()
                        .min_h(px(M.nav))
                        .py(px(4.))
                        .child(t.small(format!("{}", i + 1)).w(px(14.)))
                        .child(div().flex_1().min_w_0().child(step.clone()))
                }),
            ));
        }
        ui = ui
            .child(t.small(task_details(task)))
            .child(t.small(crate::experience::timings(task)));
        if !task.latency_ms.is_empty() {
            let times: Vec<_> = task.latency_ms.iter().map(u64::to_string).collect();
            ui = ui.child(t.small(format!("Response times: {} ms", times.join(", "))));
        }
        ui
    }

    /// The same editor moves between the floating bar and the full window.
    /// A change in revision requires a second explicit review of this task.
    fn composer(&self, t: Theme, window: &Window, cx: &App, owner: WeakEntity<Panel>) -> Div {
        let Some(target) = self.editing else {
            return row();
        };
        let focused = self.follow.focus_handle(cx).is_focused(window);
        let click = |cmd: Cmd| {
            let weak = owner.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |s, cx| s.command(cmd.clone(), w, cx));
            }
        };
        let same = self
            .jobs
            .iter()
            .find(|r| r.id == target.id && can_follow(r));
        let submit = match same {
            Some(r) if r.updated == target.updated => t
                .primary("update", "Update")
                .on_click(click(Cmd::FollowUp))
                .into_any_element(),
            Some(r) if !self.pill && self.page == Page::Inbox && self.choice == Some(target.id) => {
                t.button("rebind", "Use latest")
                    .on_click(click(Cmd::Compose(r.into())))
                    .into_any_element()
            }
            _ => t
                .button("review-draft", "Review in inbox")
                .on_click(click(Cmd::ReviewDraft))
                .into_any_element(),
        };
        let key = owner.clone();
        row()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(t.small(match same {
                Some(r) => format!("#{} · {}", target.id, r.task.mode.name()),
                None => format!("#{}", target.id),
            }))
            .child(
                t.frame(focused)
                    .h(px(M.button + 4.))
                    .child(self.follow.clone())
                    .on_key_down(move |e: &KeyDownEvent, w, cx| {
                        if e.keystroke.key == "enter" {
                            let _ = key.update(cx, |s, cx| s.command(Cmd::FollowUp, w, cx));
                            cx.stop_propagation();
                        }
                    }),
            )
            .child(submit)
            .child(
                t.tool("discard", "Discard follow-up", "cross", false)
                    .on_click(click(Cmd::Discard)),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = |state: &str| self.jobs.iter().filter(|r| r.state == state).count();
        if let Some(t) = &self.tray {
            t.update(
                count("running").max(self.busy as usize),
                count("queued"),
                count("approval"),
            )
        }
        let t = Theme::get(cx);
        let page = match self.page {
            Page::Start => col(),
            Page::Permissions => self.permissions(t, cx),
            Page::Brains => self.brains(t, window, cx),
            Page::Tasks => self.tasks(t, window, cx),
            Page::Settings => self.settings(t, window, cx),
            Page::Skills => self.skills(t, window, cx),
            Page::Schedules => self.schedules(t, window, cx),
            Page::Inbox => self.inbox(t, window, cx),
        };
        let page = if self.page == Page::Inbox {
            page
        } else {
            // Forms stay readable in a wide window.
            let form = div()
                .p(px(20.))
                .flex()
                .justify_center()
                .child(page.w_full().max_w(px(680.)));
            self.scrolling(t, "content", 0, vec![form.into_any_element()], cx)
        };
        row()
            .gap_0()
            .items_stretch()
            .size_full()
            .text_color(t.ink)
            .text_size(px(M.text))
            .line_height(px(M.text + 5.))
            .font_family(".SystemUIFont")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "enter"
                    && s.page == Page::Tasks
                    && s.task.focus_handle(cx).is_focused(w)
                {
                    s.command(Cmd::Submit, w, cx)
                }
            }))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if let Some((area, from, offset, ratio)) = s.grab {
                    let handle = &s.scrolls[area];
                    let y = offset - (e.position.y - from) * ratio;
                    handle.set_offset(point(px(0.), y.clamp(-handle.max_offset().y, px(0.))));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| s.grab = None),
            )
            .child(self.sidebar(t, cx))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(t.window)
                    .child(self.toolbar(t, cx))
                    .when(self.locked, |d| d.child(self.emergency(t, cx)))
                    .child(page)
                    .when(!self.pill && self.editing.is_some(), |d| {
                        d.child(row().px(px(20.)).py(px(10.)).child(self.composer(
                            t,
                            window,
                            cx,
                            cx.weak_entity(),
                        )))
                    })
                    .child(self.status_bar(t)),
            )
    }
}

/// How many characters of live speech fit in the floating bar.
const SPOKEN: usize = if cfg!(target_os = "macos") { 40 } else { 48 };
/// The end of what the user is saying, which matters most when there is no
/// room for all of it.
fn newest(words: &str) -> String {
    let Some((start, _)) = words.char_indices().rev().nth(SPOKEN) else {
        return if words.is_empty() {
            "Listening…"
        } else {
            words
        }
        .into();
    };
    let end = &words[start..];
    let end = end.split_once(' ').map_or(end, |(_, rest)| rest);
    format!("…{end}")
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
        let t = Theme::get(cx);
        let active = s.jobs.iter().find(|r| r.state == "running");
        let control = s.control.is_some();
        let words = s.control.as_ref().and_then(|ear| ear.words.as_deref());
        let paused = s.phase == Phase::Paused && !s.locked;
        let name = if s.locked {
            "Skyhand cannot look, click or type".into()
        } else if control {
            // The microphone stays on while a command runs or waits.
            let busy = words.is_none()
                && (s.phase.working()
                    || matches!(s.phase, Phase::WaitingForApproval | Phase::Paused));
            let doing = if busy { s.phase } else { Phase::Listening };
            format!("Voice control  ·  {}", doing.label())
        } else if let Some(r) = active.filter(|r| !r.task.active.is_empty()) {
            let step = r.task.steps.len() + 1;
            format!("{}  ·  Step {step}  ·  {}", r.task.active, s.phase.label())
        } else {
            s.provider_label()
        };
        let live;
        let status = if s.locked {
            "Emergency stop is on"
        } else if let Some(words) = words {
            live = newest(words);
            &live
        } else if control {
            [s.status.as_str(), s.heard.as_str()]
                .into_iter()
                .find(|text| !text.is_empty())
                .unwrap_or(if s.control.as_ref().is_some_and(|ear| ear.ready) {
                    "Say a command, such as “Scroll down”"
                } else {
                    "Getting ready…"
                })
        } else if !s.status.is_empty() {
            &s.status
        } else if s.mic.is_some() {
            "Listening…"
        } else if s.pending {
            "Starting…"
        } else if s.busy {
            active
                .and_then(|r| r.task.events.last().map(String::as_str))
                .unwrap_or("Working")
        } else if s.page == Page::Inbox {
            "Open task inbox"
        } else {
            "Ready"
        }
        .to_owned();
        let listening = s.mic.is_some();
        let locked = s.locked;
        let mode = s.mode;
        let editing = s.editing.is_some();
        let click = |cmd: Cmd| {
            let weak = self.0.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |s, cx| s.command(cmd.clone(), w, cx));
            }
        };
        let weak = self.0.clone();
        let modes = t.segments(
            "mode",
            cx,
            Mode::ALL.map(|each| (each.name().into(), mode == each)),
            move |_: &mut Pill, i, w, cx| {
                let _ = weak.update(cx, |s, cx| s.command(Cmd::Choose(Mode::ALL[i]), w, cx));
            },
        );
        let s = panel.read(cx);
        row()
            .size_full()
            .px(px(12.))
            .bg(t.window)
            .border_1()
            .border_color(t.edge)
            .rounded(px(if cfg!(windows) { 8. } else { 14. }))
            .overflow_hidden()
            .text_color(t.ink)
            .text_size(px(M.text))
            .line_height(px(M.text + 4.))
            .font_family(".SystemUIFont")
            .child(
                // Drag the bar by its symbol. The text beside it opens the window.
                div()
                    .py(px(10.))
                    .pr(px(2.))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                    .child(glyph("mark", t.tint, 20.)),
            )
            .when(editing, |d| {
                d.child(s.composer(t, window, cx, self.0.clone()))
            })
            .when(!editing, |d| {
                d.child(
                    col()
                        .id("open")
                        .role(Role::Button)
                        .aria_label("Open Skyhand")
                        .flex_1()
                        .min_w_0()
                        .cursor_default()
                        .on_click(click(Cmd::Open))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(status),
                        )
                        .child(t.small(name).truncate())
                        .child(s.live_caption(t)),
                )
            })
            .when_some(s.live_status(), |d, status| {
                d.child(t.small(status).text_color(t.bad))
            })
            .when(!locked && !editing, |d| {
                d.when_some(s.subject().filter(|r| can_follow(r)), |d, r| {
                    d.child(
                        t.button("follow", "Follow up")
                            .on_click(click(Cmd::Compose(r.into()))),
                    )
                })
            })
            .when(!locked, |d| {
                d.child(
                    t.tool(
                        "voice",
                        if listening {
                            "Stop listening"
                        } else {
                            "Voice control"
                        },
                        "mic",
                        listening,
                    )
                    .on_click(click(Cmd::Control)),
                )
                .when(!editing, |d| {
                    d.child(if paused {
                        t.button("continue", "Continue")
                            .on_click(click(Cmd::Resume))
                            .into_any_element()
                    } else {
                        modes.into_any_element()
                    })
                })
            })
            .child(if locked {
                t.primary("unlock", "Turn back on")
                    .on_click(click(Cmd::Unlock))
            } else {
                t.button("stop", "Stop all")
                    .text_color(t.bad)
                    .on_click(click(Cmd::Stop))
            })
            .child(t.button("exit", "Exit").on_click(click(Cmd::Exit)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_words_keep_their_end() {
        assert_eq!(newest(""), "Listening…");
        assert_eq!(newest("Scroll down"), "Scroll down");
        let long = newest(&"wörter und ".repeat(20));
        assert!(long.starts_with("…") && long.ends_with("und "), "{long}");
        assert!(long.chars().count() <= SPOKEN + 1);
    }
    use skyhand_core::{Action, safety::Approval};

    #[test]
    fn inbox_shows_local_steps_and_the_exact_approval_target() {
        let job = Job {
            mode: Mode::Control,
            active: COMMANDS.into(),
            steps: vec!["Click Search in Finder".into()],
            ..Default::default()
        };
        assert_eq!(
            task_details(&job),
            "Control  ·  Built-in commands  ·  1 step"
        );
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
        request.action = Action::UseTool {
            server: "shop".into(),
            tool: "cancel_order".into(),
            input: serde_json::json!({"id": 7}),
        };
        assert_eq!(
            approval_detail(&request),
            r#"Use cancel_order in shop with {"id":7}"#
        );
    }
}
