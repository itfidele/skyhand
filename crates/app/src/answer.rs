//! Transient answers belong to a single foreground request. Nothing is
//! redisplayed from Activity, startup, or a routine status poll.
use super::*;

pub(super) struct Showing {
    target: Target,
    cancel: Arc<AtomicBool>,
}

impl Drop for Showing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Panel {
    pub(super) fn clear_answer(&mut self) {
        self.stage.answer = None;
        self.stage.reader = None;
    }

    pub(super) fn reconcile_answer(&mut self, finished: Option<Target>, cx: &mut Context<Self>) {
        let current = self.current().map(Target::from);
        if self
            .stage
            .answer
            .as_ref()
            .is_some_and(|a| Some(a.target) != current)
            || self.stage.reader.is_some_and(|t| Some(t) != current)
            || self.page != Page::Tasks
            || self.stage.hidden
            || self.locked
            || self.stage.expanded
        {
            self.clear_answer();
        }
        let Some(target) = finished.filter(|t| Some(*t) == current) else {
            return;
        };
        if self.page != Page::Tasks
            || self.stage.hidden
            || !self.compact_allowed()
            || self.stage.expanded
            || self.editing.is_some()
            || self.chat.selecting
            || !self.chat.draft.is_empty()
            || !self.utterances.is_empty()
        {
            return;
        }
        self.clear_answer();
        let Some(r) = self.current() else { return };
        if r.task.unattended {
            return;
        }
        let task = &r.task;
        if !matches!(r.state.as_str(), "done" | "paused" | "question") {
            self.show_reader(target, cx);
            return;
        }
        // Successful guidance and control already have their own pointer.
        let Some(text) = task
            .answer
            .as_deref()
            .or(task.question.as_deref())
            .or_else(|| (task.mode == Mode::Ask).then_some(task.summary.as_str()))
        else {
            return;
        };
        let Some(source) = task.presentation.clone().filter(|p| {
            p.fresh() && task.can_present(&r.state) && skyhand_core::response::check(text).is_ok()
        }) else {
            self.show_reader(target, cx);
            return;
        };
        if cx.is_test() {
            return;
        }
        let waiting = r.state == "question";
        let region = task.region;
        let text = text.to_owned();
        let policy = self.prefs.policy.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.stage.answer = Some(Showing {
            target,
            cancel: cancel.clone(),
        });
        self.work(
            cx,
            move || {
                // A changed window must never receive an old answer, including
                // the reader fallback. Only read accessibility data here.
                let verified = || {
                    let matches = || {
                        skyhand_perception::front_frame().ok()
                            == Some((source.window, Some(source.frame)))
                    };
                    if cancel.load(Ordering::Acquire) || !matches() {
                        return None;
                    }
                    let mut obs = match region {
                        Some(region) => skyhand_perception::observe_region(false, &policy, &region),
                        None => skyhand_perception::observe(false, &policy),
                    }
                    .ok()?;
                    if obs.secure || obs.safety_view().elements.iter().any(|e| e.secure) {
                        return None;
                    }
                    obs.sanitize();
                    (source.verify(&obs) && !cancel.load(Ordering::Acquire) && matches())
                        .then_some(obs)
                };
                let Some(obs) = verified() else {
                    return Ok(false);
                };
                let visible = Arc::new(AtomicBool::new(false));
                let show = if waiting {
                    skyhand_overlay::show_question
                } else {
                    skyhand_overlay::show_answer
                };
                let _ = show(
                    &obs,
                    source.anchor.clone(),
                    &text,
                    cancel.clone(),
                    visible.clone(),
                );
                Ok(!visible.load(Ordering::Acquire) && verified().is_some())
            },
            move |s, fallback, cx| s.finish_answer(&token, fallback, cx),
        );
    }

    // If no unobstructed rectangle fits, replace the existing badge briefly.
    // Never stack an answer under the editor or take keyboard focus.
    fn show_reader(&mut self, target: Target, cx: &mut Context<Self>) {
        self.stage.reader = Some(target);
        let Some(record) = self.current() else { return };
        if matches!(record.state.as_str(), "question" | "paused") || cx.is_test() {
            return;
        }
        let text = record
            .task
            .answer
            .as_deref()
            .unwrap_or_else(|| views::summary(&record.task));
        let delay = skyhand_overlay::reading_time(text);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |s, cx| {
                if s.stage.reader == Some(target) {
                    s.stage.reader = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_answer(&mut self, token: &Arc<AtomicBool>, fallback: bool, cx: &mut Context<Self>) {
        if let Some(active) = &self.stage.answer
            && Arc::ptr_eq(token, &active.cancel)
        {
            let target = active.target;
            let current = self.current().map(Target::from) == Some(target);
            self.clear_answer();
            if fallback && current && !self.stage.hidden && self.is_badge() {
                self.show_reader(target, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn result() -> Status {
        Status {
            jobs: vec![Record {
                id: 9,
                state: "done".into(),
                updated: 34,
                task: Job {
                    mode: Mode::Ask,
                    manual_resume: true,
                    summary: "The time is on the left.".into(),
                    ..Default::default()
                },
            }],
            ..Default::default()
        }
    }

    fn attach(panel: &mut Panel) -> Arc<AtomicBool> {
        let token = Arc::new(AtomicBool::new(false));
        panel.stage.answer = Some(Showing {
            target: Target::from(&panel.jobs[0]),
            cancel: token.clone(),
        });
        token
    }

    #[gpui::test]
    fn only_the_tracked_reply_can_open_the_fallback(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |s, cx| {
            s.sync(result(), cx);
            assert!(s.is_badge());
            s.tracking = Some(9);
            s.sync(result(), cx);
            assert!(s.stage.reader.is_some() && !s.stage.expanded);
            assert_eq!(
                s.current().unwrap().task.summary,
                "The time is on the left."
            );
        });
        panel.update_in(cx, |s, w, cx| {
            s.command(Cmd::Compact, w, cx);
            assert!(s.is_badge());
            s.sync(result(), cx);
            assert!(s.is_badge());
            s.tracking = Some(9);
            let mut unattended = result();
            unattended.jobs[0].task.unattended = true;
            s.sync(unattended, cx);
            assert!(s.is_badge());
        });
    }

    #[gpui::test]
    fn late_renderer_cannot_replace_a_follow_up_or_show_old_text(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |s, cx| {
            s.chat.thread = Some(9);
            s.sync(result(), cx);
            let first = attach(s);
            s.begin_typing(cx);
            assert!(first.load(Ordering::Acquire));
            s.stage.expanded = false;
            let second = attach(s);
            s.finish_answer(&first, true, cx);
            assert!(s.is_badge() && !second.load(Ordering::Acquire));
            let mut changed = result();
            changed.jobs[0].updated += 1;
            s.sync(changed, cx);
            assert!(second.load(Ordering::Acquire));
            s.finish_answer(&second, true, cx);
            assert!(s.is_badge());
            let next = attach(s);
            s.finish_answer(&next, true, cx);
            assert!(s.stage.reader.is_some());
        });
    }

    #[gpui::test]
    fn hiding_or_stopping_cancels_an_answer_and_suppresses_late_results(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |s, cx| {
            s.chat.thread = Some(9);
            s.sync(result(), cx);
            let hidden = attach(s);
            s.indicator_hidden(cx);
            assert!(hidden.load(Ordering::Acquire));
            s.tracking = Some(9);
            s.sync(result(), cx);
            assert!(s.stage.reader.is_none() && s.stage.answer.is_none());
            s.stage.hidden = false;
            let stopped = attach(s);
            s.stop(cx);
            assert!(stopped.load(Ordering::Acquire));
            s.finish_answer(&stopped, true, cx);
            assert!(s.is_badge() && s.chat.thread.is_none());
        });
    }
}
