//! Capture only an explicit list of windows. Never include entire applications
//! or fall back to the unfiltered display when a target is unavailable.
use std::{ptr::NonNull, sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use objc2::AnyThread;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGMainDisplayID,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

pub(super) fn same_frame(a: CGRect, b: CGRect) -> bool {
    [
        (a.origin.x, b.origin.x),
        (a.origin.y, b.origin.y),
        (a.size.width, b.size.width),
        (a.size.height, b.size.height),
    ]
    .iter()
    .all(|(x, y)| (x - y).abs() <= 2.)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
    pub pid: i32,
    pub number: Option<u32>,
    pub frame: CGRect,
    pub title: String,
}

pub(super) fn capture(
    pid: i32,
    frame: CGRect,
    title: &str,
    width: usize,
    height: usize,
) -> Result<CFRetained<CGImage>> {
    selected(
        CGMainDisplayID(),
        vec![Window {
            pid,
            number: None,
            frame,
            title: title.to_owned(),
        }],
        width,
        height,
    )
}

pub(super) fn selected(
    display_id: u32,
    targets: Vec<Window>,
    width: usize,
    height: usize,
) -> Result<CFRetained<CGImage>> {
    ensure!(
        objc2::available!(macos = 14.0),
        "Capturing requires macOS 14 or later"
    );
    ensure!(!targets.is_empty(), "No verified windows to capture");
    ensure!(
        targets.len() == 1 || targets.iter().all(|t| t.number.is_some()),
        "Missing window identity"
    );
    let (tx, rx) = mpsc::channel();
    let content = RcBlock::new(move |raw: *mut SCShareableContent, _: *mut NSError| {
        let result = (|| -> Result<()> {
            // SAFETY: ScreenCaptureKit owns callback arguments for this invocation.
            // This callback passes a retained configuration, filter and copied
            // completion block to the asynchronous API, and no borrowed references
            // are transferred to the next callback.
            unsafe {
                let content = raw.as_ref().context("Check Screen Recording permission")?;
                let display = content
                    .displays()
                    .iter()
                    .find(|d| d.displayID() == display_id && display_id == CGMainDisplayID())
                    .context("Main display unavailable")?;
                let available = content.windows();
                let mut matching = Vec::with_capacity(targets.len());
                for target in &targets {
                    let mut candidates = available.iter().filter(|w| {
                        w.isOnScreen()
                            && w.owningApplication()
                                .is_some_and(|a| a.processID() == target.pid)
                            && same_frame(w.frame(), target.frame)
                            && w.title()
                                .map(|s| {
                                    let text = s.to_string();
                                    if target.number.is_some() {
                                        text.trim().to_owned()
                                    } else {
                                        text.trim().chars().take(180).collect()
                                    }
                                })
                                .unwrap_or_default()
                                == target.title
                    });
                    let window = candidates.next().context("Window no longer available")?;
                    ensure!(candidates.next().is_none(), "Ambiguous capture target");
                    if let Some(id) = target.number {
                        ensure!(
                            window.windowID() == id
                                && window.windowLayer() == 0
                                && window.isActive(),
                            "Selected window changed"
                        );
                    }
                    matching.push(window);
                }
                let filter = SCContentFilter::initWithDisplay_includingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::from_retained_slice(&matching),
                );
                let config = SCStreamConfiguration::new();
                if objc2::available!(macos = 14.2) {
                    filter.setIncludeMenuBar(false);
                    config.setIncludeChildWindows(false);
                }
                config.setWidth(width);
                config.setHeight(height);
                config.setShowsCursor(false);
                let reply = tx.clone();
                let on_image = RcBlock::new(move |image: *mut CGImage, _: *mut NSError| {
                    let result = NonNull::new(image)
                        .context("No image from ScreenCaptureKit")
                        .map(|image| CFRetained::retain(image));
                    let _ = reply.send(result);
                });
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&on_image),
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            let _ = tx.send(Err(error));
        }
    });
    // SAFETY: both escaping blocks own their captures. A timeout only drops the receiver.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &content);
    }
    rx.recv_timeout(Duration::from_millis(1500))
        .context("Screen capture timed out")?
}

pub(super) fn rgba(image: &CGImage, width: usize, height: usize) -> Result<Vec<u8>> {
    let color = CGColorSpace::new_device_rgb().context("RGB color space unavailable")?;
    let mut buffer = vec![0; width * height * 4];
    // SAFETY: the owned buffer holds the requested rows and outlives the context.
    // Drawing is synchronous, and the context is released before accessing pixels.
    let ctx = unsafe {
        CGBitmapContextCreate(
            buffer.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&color),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .context("Cannot prepare image buffer")?;
    CGContext::draw_image(
        Some(&ctx),
        CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
        Some(image),
    );
    drop(ctx);
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_must_match_to_select_window() {
        let a = CGRect::new(CGPoint::ZERO, CGSize::new(500., 401.));
        let mut b = a;
        b.size.width -= 1.;
        assert!(same_frame(a, b));
        b.origin.x += 10.;
        assert!(!same_frame(a, b));
    }
}
