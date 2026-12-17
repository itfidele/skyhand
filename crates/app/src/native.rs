//! Tray callbacks post commands to a local channel. Only the foreground GPUI
//! executor drains it, so AppKit cannot reenter GPUI during a menu action.
pub use platform::{Tray, extra_status, install, permission};

std::cfg_select! {
    target_os = "macos" => {
        mod platform {
            use anyhow::{Context, Result, ensure};
            use block2::RcBlock;
            use objc2::{
                DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::Bool, sel,
            };
            use objc2_app_kit::{
                NSCellImagePosition, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusBarButton,
                NSStatusItem, NSVariableStatusItemLength,
            };
            use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
            use objc2_foundation::{MainThreadMarker, NSBundle, NSError, NSObject, NSString, ns_string};
            use objc2_user_notifications::{
                UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSettings,
                UNUserNotificationCenter,
            };
            use skyhand_core::PRODUCT;
            use std::{cell::Cell, ptr::NonNull, sync::mpsc, time::Duration};

            #[derive(Clone, Copy)]
            enum Command {
                Open,
                Stop,
                Quit,
            }

            impl Command {
                fn name(self) -> &'static str {
                    match self {
                        Self::Open => "open",
                        Self::Stop => "stop",
                        Self::Quit => "quit",
                    }
                }
            }

            define_class!(
                // SAFETY: NSObject has no extra subclassing requirements. This class
                // stays on the main thread and all owned state is in its ivars.
                #[unsafe(super = NSObject)]
                #[thread_kind = MainThreadOnly]
                #[ivars = mpsc::Sender<Command>]
                struct SkyhandMenuTarget;

                impl SkyhandMenuTarget {
                    // SAFETY: wired only to NSMenuItem actions with this signature.
                    #[unsafe(method(skyhandChoose:))]
                    fn choose(&self, sender: &NSMenuItem) {
                        let cmd = match sender.tag() {
                            1 => Command::Open,
                            2 => Command::Stop,
                            3 => Command::Quit,
                            _ => return,
                        };
                        let _ = self.ivars().send(cmd);
                    }
                }
            );

            pub struct Tray {
                item: Retained<NSStatusItem>,
                button: Retained<NSStatusBarButton>,
                summary: Retained<NSMenuItem>,
                _target: Retained<SkyhandMenuTarget>,
                counts: Cell<Option<(usize, usize, usize)>>,
                events: mpsc::Receiver<Command>,
            }

            impl Drop for Tray {
                fn drop(&mut self) {
                    self.item.setMenu(None);
                    NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
                }
            }

            pub fn install() -> Result<Tray> {
                let mtm = MainThreadMarker::new().context("Install the status menu on the main thread")?;
                let (tx, events) = mpsc::channel();
                let object = SkyhandMenuTarget::alloc(mtm).set_ivars(tx);
                // SAFETY: NSObject's designated initializer takes no arguments.
                let target: Option<Retained<SkyhandMenuTarget>> = unsafe { msg_send![super(object), init] };
                let target = target.context("Cannot create menu target")?;
                let menu = NSMenu::new(mtm);
                menu.setAutoenablesItems(false);
                let name = NSString::from_str(PRODUCT);
                menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&name, mtm));
                let summary = NSMenuItem::new(mtm);
                summary.setEnabled(false);
                menu.addItem(&summary);
                for (tag, label) in [(1, "Open"), (2, "Stop all"), (3, "Quit")] {
                    if tag != 2 {
                        menu.addItem(&NSMenuItem::separatorItem(mtm));
                    }
                    let entry = NSMenuItem::new(mtm);
                    entry.setTitle(&NSString::from_str(label));
                    entry.setTag(tag);
                    // SAFETY: Tray retains the target until after the status item is
                    // removed. The target implements the selected NSMenuItem action.
                    unsafe {
                        entry.setTarget(Some(&target));
                        entry.setAction(Some(sel!(skyhandChoose:)));
                    }
                    menu.addItem(&entry);
                }

                let bar = NSStatusBar::systemStatusBar();
                let item = bar.statusItemWithLength(NSVariableStatusItemLength);
                let Some(button) = item.button(mtm) else {
                    bar.removeStatusItem(&item);
                    anyhow::bail!("The system status bar is unavailable");
                };
                if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    ns_string!("hand.point.up.left.fill"),
                    Some(&name),
                ) {
                    button.setImage(Some(&icon));
                    button.setImagePosition(NSCellImagePosition::ImageLeft);
                }
                item.setMenu(Some(&menu));
                let tray = Tray {
                    item,
                    button,
                    summary,
                    _target: target,
                    counts: Cell::new(None),
                    events,
                };
                tray.update(0, 0, 0);
                Ok(tray)
            }

            impl Tray {
                pub fn update(&self, running: usize, queued: usize, approval: usize) {
                    let counts = Some((running, queued, approval));
                    if self.counts.replace(counts) == counts {
                        return;
                    }
                    let text =
                        format!("{running} running · {queued} queued · {approval} awaiting approval");
                    self.summary.setTitle(&NSString::from_str(&text));
                    self.button
                        .setToolTip(Some(&NSString::from_str(&format!("{PRODUCT}\n{text}"))));
                    let title = if counts == Some((0, 0, 0)) {
                        if self.button.image().is_some() {
                            String::new()
                        } else {
                            "➤".into()
                        }
                    } else {
                        format!(" {running} ▶  {queued} ◷  {approval} !")
                    };
                    self.button.setTitle(&NSString::from_str(&title));
                }
                pub fn poll(&self) -> Option<String> {
                    self.events.try_recv().ok().map(|cmd| cmd.name().to_owned())
                }
            }

            fn mic_status() -> Option<AVAuthorizationStatus> {
                // SAFETY: the media type is Apple's immutable audio constant, one of
                // the two types accepted by authorizationStatusForMediaType:.
                unsafe { AVMediaTypeAudio.map(|ty| AVCaptureDevice::authorizationStatusForMediaType(ty)) }
            }

            fn notification_status() -> Option<UNAuthorizationStatus> {
                // Calling currentNotificationCenter from an unbundled cargo binary
                // may raise an Objective-C exception before an error can be reported.
                let bundle = NSBundle::mainBundle();
                bundle.bundleIdentifier()?;
                if !bundle.bundlePath().to_string().ends_with(".app") {
                    return None;
                }
                let (tx, rx) = mpsc::channel();
                let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                    // SAFETY: Apple's callback owns the settings for its duration.
                    // Only the copied enum value crosses the channel.
                    let status = unsafe { settings.as_ref() }.authorizationStatus();
                    let _ = tx.send(status);
                });
                UNUserNotificationCenter::currentNotificationCenter()
                    .getNotificationSettingsWithCompletionHandler(&handler);
                rx.recv_timeout(Duration::from_secs(1)).ok()
            }

            /// Call from the background executor. Does not ask for permissions.
            pub fn extra_status() -> (bool, bool) {
                (
                    mic_status() == Some(AVAuthorizationStatus::Authorized),
                    matches!(
                        notification_status(),
                        Some(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional)
                    ),
                )
            }

            /// Call only in response to a user's permission button, off the UI thread.
            pub fn permission(index: usize) -> Result<()> {
                let pane = match index {
                    0 => "com.apple.preference.security?Privacy_ScreenCapture",
                    1 => "com.apple.preference.security?Privacy_Accessibility",
                    2 => "com.apple.preference.security?Privacy_ListenEvent",
                    3 => {
                        if mic_status() == Some(AVAuthorizationStatus::NotDetermined)
                            && NSBundle::mainBundle()
                                .objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription"))
                                .is_some()
                        {
                            let callback = RcBlock::new(|_: Bool| {});
                            // SAFETY: the app bundle includes a purpose string. Audio
                            // is a supported type and the block captures no references.
                            unsafe {
                                let audio = AVMediaTypeAudio.context("Audio unavailable")?;
                                AVCaptureDevice::requestAccessForMediaType_completionHandler(
                                    audio, &callback,
                                );
                            }
                            return Ok(());
                        }
                        "com.apple.preference.security?Privacy_Microphone"
                    }
                    4 => {
                        if notification_status() == Some(UNAuthorizationStatus::NotDetermined) {
                            let callback = RcBlock::new(|_: Bool, _: *mut NSError| {});
                            UNUserNotificationCenter::currentNotificationCenter()
                                .requestAuthorizationWithOptions_completionHandler(
                                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                                    &callback,
                                );
                            return Ok(());
                        }
                        "com.apple.Notifications-Settings.extension"
                    }
                    _ => anyhow::bail!("Unknown permission"),
                };
                let status = std::process::Command::new("/usr/bin/open")
                    .arg(format!("x-apple.systempreferences:{pane}"))
                    .status()?;
                ensure!(status.success(), "Could not open System Settings");
                Ok(())
            }
        }

    }
    _ => {
        mod platform {
            pub struct Tray;
            pub fn install() -> anyhow::Result<Tray> {
                anyhow::bail!("Tray unsupported")
            }
            impl Tray {
                pub fn update(&self, _: usize, _: usize, _: usize) {}
                pub fn poll(&self) -> Option<String> {
                    None
                }
            }
            pub fn permission(_: usize) -> anyhow::Result<()> {
                anyhow::bail!("Use your system privacy settings")
            }
            pub fn extra_status() -> (bool, bool) {
                (false, false)
            }
        }

    }
}
