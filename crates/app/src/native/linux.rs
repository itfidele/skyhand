//! A StatusNotifierItem tray. Desktops without a tray host get none, and the
//! main window then closes normally.
use anyhow::{Context, Result, bail, ensure};
use ksni::{
    Icon, MenuItem, ToolTip,
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};
use skyhand_core::PRODUCT;
use std::{
    cell::Cell,
    sync::{Mutex, mpsc},
    time::Duration,
};

type Counts = (usize, usize, usize);
type Sender = mpsc::Sender<&'static str>;
static SENDER: Mutex<Option<Sender>> = Mutex::new(None);

struct Menu {
    events: Sender,
    counts: Counts,
}

fn summary((running, queued, approval): Counts) -> String {
    format!("{running} running · {queued} queued · {approval} awaiting approval")
}

/// The same cursor as on Windows, as 22 × 22 ARGB in network byte order.
fn cursor_icon() -> Icon {
    let mut data = Vec::with_capacity(22 * 22 * 4);
    for y in 0..22 {
        for x in 0..22 {
            let (x, y) = (x - 5, y - 4);
            let arrow = x >= 0
                && y >= 0
                && ((y <= 10 && x <= y && x <= 9 && x + y <= 15)
                    || (y <= 12 && (0..=4).contains(&(y - 2 * x + 2))));
            data.extend(if arrow {
                [0xff, 0xc7, 0xff, 0x45]
            } else {
                [0xff, 0x06, 0x10, 0x25]
            });
        }
    }
    Icon {
        width: 22,
        height: 22,
        data,
    }
}

impl ksni::Tray for Menu {
    fn id(&self) -> String {
        skyhand_core::APP_ID.into()
    }
    fn title(&self) -> String {
        PRODUCT.into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![cursor_icon()]
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: PRODUCT.into(),
            description: summary(self.counts),
            ..Default::default()
        }
    }
    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.events.send("open");
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, command: &'static str| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |menu: &mut Self| {
                    let _ = menu.events.send(command);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            StandardItem {
                label: summary(self.counts),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            item("Open", "open"),
            item("Stop all", "stop"),
            MenuItem::Separator,
            item("Quit", "quit"),
        ]
    }
}

pub struct Tray {
    handle: Handle<Menu>,
    events: mpsc::Receiver<&'static str>,
    counts: Cell<Counts>,
}

pub fn install() -> Result<Tray> {
    let (tx, events) = mpsc::channel();
    // Notifications open the inbox with or without a tray.
    *SENDER.lock().unwrap() = Some(tx.clone());
    let counts = (0, 0, 0);
    let handle = Menu { events: tx, counts }
        .spawn()
        .context("This desktop has no status tray")?;
    Ok(Tray {
        handle,
        events,
        counts: Cell::new(counts),
    })
}

impl Tray {
    pub fn poll(&self) -> Option<String> {
        self.events.try_recv().ok().map(String::from)
    }
    pub fn update(&self, running: usize, queued: usize, approval: usize) {
        let counts = (running, queued, approval);
        if self.counts.replace(counts) != counts {
            self.handle.update(|menu| menu.counts = counts);
        }
    }
}

pub fn approve_notification(id: i64, updated: i64, detail: &str) -> Result<()> {
    ensure!(
        id > 0 && updated > 0 && !detail.trim().is_empty(),
        "Invalid approval request"
    );
    let events = SENDER.lock().unwrap().clone();
    // Any local program can imitate a notification response. It only opens the
    // inbox, where the decision is checked against the current revision.
    let note = notify_rust::Notification::new()
        .appname(PRODUCT)
        .icon(skyhand_core::APP_ID)
        .summary(&format!("{PRODUCT} · Approval required"))
        .body(&format!(
            "Review request {id} in Activity. {}",
            detail.replace('&', "&amp;").replace('<', "&lt;")
        ))
        .action("default", "Review")
        .show()?;
    std::thread::spawn(move || {
        note.wait_for_action(|action| {
            if action == "default"
                && let Some(events) = events
            {
                let _ = events.send("inbox");
            }
        });
    });
    Ok(())
}

/// Desktops have no common place for this, so the default blue is used.
pub fn accent() -> Option<u32> {
    None
}

/// Settings shows the version here. Only macOS has a standard About panel.
pub fn about() {}
pub fn finish_menus() {}

/// The microphone has no per-app permission here, so report a usable device.
pub fn extra_status() -> (bool, bool) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(notify_rust::get_server_information().is_ok());
    });
    (
        skyhand_inference::microphone(),
        rx.recv_timeout(Duration::from_secs(1)).unwrap_or(false),
    )
}

pub fn permission(index: usize) -> Result<()> {
    bail!(match index {
        0..=2 =>
            "Skyhand needs an X11 session with accessibility support. Choose an X11 or Xorg session when you sign in, and install at-spi2-core.",
        3 => "Connect a microphone and select it as the input device in your sound settings.",
        4 => "Start a notification service. Most desktops include one.",
        _ => "Unknown permission",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_matches_its_declared_size() {
        let icon = cursor_icon();
        assert_eq!(icon.data.len() as i32, icon.width * icon.height * 4);
    }
}
