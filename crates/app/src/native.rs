//! Tray callbacks post commands to a local channel. Only the foreground GPUI
//! executor drains it, so native callbacks cannot reenter GPUI during a menu action.
pub use platform::{
    Tray, about, accent, approve_notification, extra_status, finish_menus, install, permission,
};

std::cfg_select! {
    target_os = "macos" => {
        mod platform {
            use anyhow::{Context, Result, ensure};
            use block2::RcBlock;
            use objc2::{
                AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::{Bool, ProtocolObject}, sel,
            };
            use objc2_app_kit::{
                NSApplication, NSCellImagePosition, NSColor, NSColorSpace, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusBarButton,
                NSStatusItem, NSVariableStatusItemLength,
            };
            use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
            use objc2_core_foundation::{CFBoolean, CFDictionary};
            use objc2_core_graphics::{CGRequestListenEventAccess, CGRequestScreenCaptureAccess};
            use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
            use objc2_foundation::{MainThreadMarker, NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSSet, NSString, ns_string};
            use objc2_user_notifications::{
                UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSettings,
                UNUserNotificationCenter, UNUserNotificationCenterDelegate, UNMutableNotificationContent,
                UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
                UNNotificationCategoryOptions, UNNotificationRequest, UNNotificationResponse,
                UNNotification, UNNotificationPresentationOptions,
            };
            use skyhand_core::PRODUCT;
            use std::{
                cell::Cell, process::Command as Process, ptr::NonNull,
                sync::{atomic::{AtomicBool, Ordering}, mpsc}, time::Duration,
            };

            #[derive(Clone, Copy)]
            enum Command {
                Open,
                Stop,
                Quit,
                Approve(i64, i64),
                Deny(i64, i64),
            }

            impl Command {
                fn name(self) -> String {
                    match self {
                        Self::Open => "open".into(),
                        Self::Stop => "stop".into(),
                        Self::Quit => "quit".into(),
                        Self::Approve(id, updated) => format!("approve:{id}:{updated}"),
                        Self::Deny(id, updated) => format!("deny:{id}:{updated}"),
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

            const CATEGORY: &str = "com.nexttek.skyhand.approval";

            fn bundled() -> bool {
                let bundle = NSBundle::mainBundle();
                bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
            }

            fn response_command(identifier: &str, action: &str) -> Option<Command> {
                let mut parts = identifier.split(':');
                if parts.next()? != CATEGORY {
                    return None;
                }
                let id: i64 = parts.next()?.parse().ok()?;
                let updated: i64 = parts.next()?.parse().ok()?;
                if id <= 0 || updated <= 0 || parts.next().is_some() {
                    return None;
                }
                match action {
                    "approve" => Some(Command::Approve(id, updated)),
                    "deny" => Some(Command::Deny(id, updated)),
                    _ => None,
                }
            }

            define_class!(
                // SAFETY: NSObject permits subclassing. Only the thread-safe event
                // sender is stored here since callbacks can arrive on any queue.
                #[unsafe(super = NSObject)]
                #[ivars = mpsc::Sender<Command>]
                struct SkyhandApprovalDelegate;

                // SAFETY: all required NSObject methods are inherited.
                unsafe impl NSObjectProtocol for SkyhandApprovalDelegate {}

                // SAFETY: signatures match the generated delegate protocol. No
                // callback keeps an Objective-C argument past its lifetime.
                unsafe impl UNUserNotificationCenterDelegate for SkyhandApprovalDelegate {
                    #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
                    fn present(&self, _center: &UNUserNotificationCenter, _notification: &UNNotification,
                               completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
                        completion.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
                    }

                    #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
                    fn respond(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse,
                               completion: &block2::DynBlock<dyn Fn()>) {
                        let request = response.notification().request();
                        if request.content().categoryIdentifier().to_string() == CATEGORY {
                            let action = response.actionIdentifier();
                            if let Some(command) = response_command(&request.identifier().to_string(), &action.to_string()) {
                                let _ = self.ivars().send(command);
                            // SAFETY: this immutable identifier is defined by UserNotifications.
                            } else if &*action == unsafe { objc2_user_notifications::UNNotificationDefaultActionIdentifier } {
                                let _ = self.ivars().send(Command::Open);
                            }
                        }
                        completion.call(());
                    }
                }
            );

            // Call on a worker. Authorization is requested only by the user's
            // permissions button. The identifier binds the tap to one revision.
            pub fn approve_notification(id: i64, updated: i64, detail: &str) -> Result<()> {
                ensure!(id > 0 && updated > 0 && !detail.trim().is_empty(), "Invalid approval request");
                ensure!(matches!(notification_status(), Some(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional)),
                    "Approval notifications require an authorized app bundle");
                let center = UNUserNotificationCenter::currentNotificationCenter();
                ensure!(center.delegate().is_some(), "Approval delegate unavailable");
                let options = UNNotificationActionOptions::AuthenticationRequired;
                let approve = UNNotificationAction::actionWithIdentifier_title_options(ns_string!("approve"), ns_string!("Approve"), options);
                let deny = UNNotificationAction::actionWithIdentifier_title_options(ns_string!("deny"), ns_string!("Deny"), options);
                let name = NSString::from_str(CATEGORY);
                let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &name, &NSArray::from_retained_slice(&[approve, deny]), &NSArray::new(), UNNotificationCategoryOptions::empty());
                center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
                let content = UNMutableNotificationContent::new();
                content.setTitle(&NSString::from_str(&format!("{PRODUCT} · Approval required")));
                content.setBody(&NSString::from_str(detail));
                content.setCategoryIdentifier(&name);
                let identifier = NSString::from_str(&format!("{CATEGORY}:{id}:{updated}"));
                let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&identifier, &content, None);
                let (tx, rx) = mpsc::channel();
                let callback = RcBlock::new(move |error: *mut NSError| {
                    let _ = tx.send(error.is_null());
                });
                center.addNotificationRequest_withCompletionHandler(&request, Some(&callback));
                ensure!(rx.recv_timeout(Duration::from_secs(3))?, "macOS rejected the notification");
                Ok(())
            }

            /// The accent color chosen in System Settings, as 0xRRGGBB.
            pub fn accent() -> Option<u32> {
                let color = NSColor::controlAccentColor()
                    .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
                let part = |v: f64| (v.clamp(0., 1.) * 255.).round() as u32;
                Some(part(color.redComponent()) << 16 | part(color.greenComponent()) << 8 | part(color.blueComponent()))
            }

            pub fn about() {
                if let Some(mtm) = MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
                }
            }

            /// GPUI names the Return key in menus, where macOS expects its character.
            pub fn finish_menus() {
                let Some(menu) = MainThreadMarker::new()
                    .and_then(|mtm| NSApplication::sharedApplication(mtm).mainMenu())
                else {
                    return;
                };
                for submenu in menu.itemArray().iter().filter_map(|i| i.submenu()) {
                    for item in submenu.itemArray() {
                        if item.keyEquivalent().to_string() == "enter" {
                            item.setKeyEquivalent(&NSString::from_str("\r"));
                        }
                    }
                }
            }

            pub struct Tray {
                // The notification center holds a weak reference.
                _approval_delegate: Option<Retained<SkyhandApprovalDelegate>>,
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
                let delegate = if bundled() {
                    let object = SkyhandApprovalDelegate::alloc().set_ivars(tx.clone());
                    // SAFETY: NSObject's designated initializer takes no arguments.
                    let delegate: Option<Retained<SkyhandApprovalDelegate>> = unsafe { msg_send![super(object), init] };
                    let delegate = delegate.context("Cannot initialize approval delegate")?;
                    UNUserNotificationCenter::currentNotificationCenter().setDelegate(
                        Some(ProtocolObject::from_ref(&*delegate))
                    );
                    Some(delegate)
                } else {None};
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
                    _approval_delegate: delegate,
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
                    self.events.try_recv().ok().map(Command::name)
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
                if !bundled() {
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

            /// Ask for a permission again, for this build. macOS ties each one to the
            /// signature of the app. Without a Developer ID that is one exact build, so
            /// an update leaves an entry that System Settings shows as on but that no
            /// longer matches. Turning it off and on does not repair it. Remove it first.
            ///
            /// Returns false if System Settings must be opened instead. That includes every
            /// later time, because macOS may apply a new permission only after a
            /// restart, and asking again would remove it.
            fn renew(index: usize, service: &str) -> Result<bool> {
                static ASKED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
                if !bundled() || ASKED[index].swap(true, Ordering::SeqCst) {
                    return Ok(false);
                }
                let id = NSBundle::mainBundle().bundleIdentifier().context("No bundle identifier")?;
                let status = Process::new("/usr/bin/tccutil")
                    .args(["reset", service, &id.to_string()])
                    .status()?;
                if !status.success() {
                    return Ok(false);
                }
                match index {
                    0 => {
                        CGRequestScreenCaptureAccess();
                    }
                    1 => {
                        // SAFETY: this option takes a Boolean, and both are immutable
                        // system constants.
                        unsafe {
                            let ask = CFDictionary::from_slices(
                                &[kAXTrustedCheckOptionPrompt],
                                &[CFBoolean::new(true)],
                            );
                            AXIsProcessTrustedWithOptions(Some(ask.as_opaque()));
                        }
                    }
                    _ => {
                        CGRequestListenEventAccess();
                    }
                }
                Ok(true)
            }

            /// Call only in response to a user's permission button, off the UI thread.
            pub fn permission(index: usize) -> Result<()> {
                // The system's own prompt leads to the right page of System Settings.
                if let Some(service) = ["ScreenCapture", "Accessibility", "ListenEvent"].get(index)
                    && renew(index, service)?
                {
                    return Ok(());
                }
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
                let status = Process::new("/usr/bin/open")
                    .arg(format!("x-apple.systempreferences:{pane}"))
                    .status()?;
                ensure!(status.success(), "Could not open System Settings");
                Ok(())
            }

            #[cfg(test)]
            mod tests {
                use super::*;
                #[test]
                fn notification_commands_are_revision_bound() {
                    let id = format!("{CATEGORY}:31:987");
                    for action in ["approve", "deny"] {
                        assert_eq!(response_command(&id, action).unwrap().name(), format!("{action}:31:987"));
                    }
                    assert!(response_command(&id, "open").is_none());
                    assert!(response_command("other:31:987", "approve").is_none());
                    assert!(response_command(&format!("{id}:77"), "approve").is_none());
                }
            }
        }

    }
    windows => {
        mod windows;
        use windows as platform;
    }
    target_os = "linux" => {
        mod linux;
        use linux as platform;
    }
    _ => {
        mod platform {
            pub struct Tray;
            pub fn accent() -> Option<u32> {
                None
            }
            pub fn about() {}
            pub fn finish_menus() {}
            pub fn approve_notification(_: i64, _: i64, _: &str) -> anyhow::Result<()> {
                anyhow::bail!("Open the task inbox to review approvals")
            }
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
