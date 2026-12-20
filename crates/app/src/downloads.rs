//! Both optional models use the same cancellable, per-file progress UI.
use super::*;
use crate::{
    ui::{Theme, col, row},
    views::run,
};
use skyhand_inference::builtin::{self, Phase as Stage, Progress};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Speech,
    Language,
}

#[derive(Default)]
pub(super) struct Download {
    cancel: Arc<AtomicBool>,
    progress: Option<Progress>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn describe(p: Progress) -> (String, Option<f32>) {
    let name = if p.count > 1 {
        format!("{} of {} · {}", p.index, p.count, p.file)
    } else {
        p.file.into()
    };
    let mut fraction = None;
    let detail = match p.phase {
        Stage::Checking => "Checking…".into(),
        Stage::Connecting => "Connecting…".into(),
        Stage::Verifying => "Verifying…".into(),
        Stage::Installed => "Ready".into(),
        Stage::Downloading => {
            let mb = p.bytes as f64 / 1_000_000.;
            if let Some(total) = p.total.filter(|size| *size > 0) {
                let ratio = p.bytes.min(total) as f64 / total as f64;
                fraction = Some(ratio as f32);
                format!(
                    "{}% · {mb:.1} of {:.1} MB",
                    (100. * ratio) as u32,
                    total as f64 / 1_000_000.
                )
            } else {
                format!("{mb:.1} MB downloaded")
            }
        }
    };
    (format!("{name}   {detail}"), fraction)
}

impl Panel {
    pub(super) fn can_download_model(&self) -> bool {
        builtin::SUPPORTED
            && !self.prefs.local_only
            && self.download.is_none()
            && !self
                .scan
                .brains
                .iter()
                .any(|p| p.id == "builtin" && p.model == "Qwen3-VL-2B-Instruct")
    }

    pub(super) fn cancel_download(&mut self) {
        if self.download.take().is_some() {
            self.status = "Download cancelled.".into();
        }
    }

    pub(super) fn start_download(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.prefs.local_only {
            self.status = "Downloads are disabled in local-only mode.".into();
            return;
        }
        if self.download.is_some() {
            return;
        }
        self.chat.prompt = None;
        self.status.clear();
        self.heard.clear();
        let previous_pin = self.prefs.pinned.clone();
        let download = Download::default();
        let ticket = download.cancel.clone();
        let cancel = ticket.clone();
        self.download = Some(download);
        let (tx, rx) = async_channel::unbounded();
        let job = cx
            .background_executor()
            .scheduler_executor()
            .spawn_dedicated(move |_| async move {
                let report = |p| {
                    let _ = tx.try_send(p);
                };
                match kind {
                    Kind::Language => builtin::download_with_progress(&cancel, report),
                    Kind::Speech => voice::download_with_progress(&cancel, report),
                }
            });
        cx.spawn(async move |this, cx| {
            while let Ok(progress) = rx.recv().await {
                if this
                    .update(cx, |s, cx| {
                        if let Some(item) = s
                            .download
                            .as_mut()
                            .filter(|d| Arc::ptr_eq(&ticket, &d.cancel))
                        {
                            item.progress = Some(progress);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                // A cancelled transfer may finish after a new one has started.
                if !s
                    .download
                    .as_ref()
                    .is_some_and(|d| Arc::ptr_eq(&ticket, &d.cancel))
                {
                    return;
                }
                s.download = None;
                s.status = match result {
                    Err(e) => format!("Download failed. {e}"),
                    Ok(()) if kind == Kind::Speech => "Speech recognition is ready.".into(),
                    Ok(()) if s.prefs.pinned == previous_pin => {
                        s.prefs.pinned = "builtin".into();
                        s.persist(cx);
                        "Local model ready. You can send your request now.".into()
                    }
                    Ok(()) => "Local model downloaded. Your model selection is unchanged.".into(),
                };
                s.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn download_row(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let (label, value) = self
            .download
            .as_ref()
            .and_then(|d| d.progress)
            .map(describe)
            .unwrap_or_else(|| ("Preparing download…".into(), None));
        row()
            .h(px(54.))
            .px(px(18.))
            .flex_shrink_0()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .mr(px(12.))
                    .child(t.small(label).text_color(t.ink))
                    .when_some(value, |d, n| {
                        d.child(
                            div().w_full().h(px(4.)).rounded_full().bg(t.fill).child(
                                div()
                                    .w(gpui::relative(n))
                                    .h_full()
                                    .rounded_full()
                                    .bg(t.tint),
                            ),
                        )
                    }),
            )
            .child(
                t.button("cancel-model", "Cancel")
                    .on_click(run(cx, Cmd::CancelDownload)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_file_bytes_without_inventing_a_total() {
        let mut p = Progress {
            file: "Language model",
            index: 2,
            count: 3,
            bytes: 25_000_000,
            total: None,
            phase: Stage::Downloading,
        };
        let (message, value) = describe(p);
        assert!(
            message.contains("2 of 3") && message.contains("25.0 MB") && !message.contains('%')
        );
        assert!(value.is_none());
        p.total = Some(100_000_000);
        let (message, value) = describe(p);
        assert!(message.contains("25%"));
        assert_eq!(value, Some(0.25));
        p.phase = Stage::Verifying;
        assert!(describe(p).0.contains("Verifying"));
        assert_eq!(describe(p).1, None);
    }

    #[test]
    fn cancelling_one_transfer_leaves_the_next_running() {
        let item = Download::default();
        let ticket = item.cancel.clone();
        drop(item);
        let next = Download::default();
        assert!(ticket.load(Ordering::Acquire));
        assert!(!next.cancel.load(Ordering::Acquire));
    }
}
