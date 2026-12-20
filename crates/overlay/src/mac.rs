use super::{Drawing, Link, Mark, arrived};
use anyhow::{Context, Result, ensure};
use objc2::{
    MainThreadMarker, MainThreadOnly,
    rc::{Retained, autoreleasepool},
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSPanel, NSScreen,
    NSWindowCollectionBehavior as Behavior, NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_graphics::CGMutablePath;
use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
use objc2_quartz_core::{CALayer, CAShapeLayer, CATextLayer, CATransaction};

fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn animate(duration: f64, changes: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setAnimationDuration(duration);
    changes();
    CATransaction::commit();
    CATransaction::flush();
    NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(duration));
}

fn surface() -> Result<(Retained<NSPanel>, Retained<NSScreen>, Retained<CALayer>)> {
    let mtm = MainThreadMarker::new().context("overlay needs main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let display = NSScreen::screens(mtm).firstObject().context("no display")?;
    let bounds = display.frame();
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        bounds,
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setIgnoresMouseEvents(true);
    panel.setHidesOnDeactivate(false);
    panel.setLevel(25);
    panel.setSharingType(NSWindowSharingType::None);
    panel.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::IgnoresCycle
            | Behavior::Stationary,
    );

    let content = panel.contentView().context("no panel content")?;
    content.setWantsLayer(true);
    let root = content.layer().context("no panel layer")?;
    Ok((panel, display, root))
}

pub(crate) fn present(mark: Mark) -> Result<()> {
    autoreleasepool(|_| {
        let (panel, display, root) = surface()?;
        let w = display.frame().size.width;
        let h = display.frame().size.height;
        let x = f64::from(mark.x);
        let y = h - f64::from(mark.y);
        ensure!(
            (0.0..=w).contains(&x) && (0.0..=h).contains(&y),
            "target outside primary display"
        );

        let color = |rgb: [u8; 3]| {
            let [r, g, b] = rgb.map(|v| f64::from(v) / 255.);
            NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.).CGColor()
        };
        let mint = color(super::MINT);
        let navy = color(super::INK);
        let white = NSColor::whiteColor().CGColor();
        let pulse = CALayer::new();
        pulse.setFrame(frame(x - 11., y - 11., 22., 22.));
        pulse.setBorderColor(Some(&mint));
        pulse.setBorderWidth(2.5);
        pulse.setCornerRadius(11.);
        pulse.setOpacity(0.);
        root.addSublayer(&pulse);

        let tip = CALayer::new();
        let polygon = |points: &[(i32, i32)], sparkle: bool| {
            let shape = CAShapeLayer::new();
            let path = CGMutablePath::new();
            for (index, &(dx, dy)) in points.iter().enumerate() {
                let (dx, dy) = (f64::from(dx), -f64::from(dy));
                // SAFETY: null is the identity transform and the path is owned here.
                unsafe {
                    if index == 0 {
                        CGMutablePath::move_to_point(Some(&path), std::ptr::null(), dx, dy);
                    } else {
                        CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), dx, dy);
                    }
                }
            }
            CGMutablePath::close_subpath(Some(&path));
            shape.setPath(Some(&path));
            shape.setFillColor(Some(if sparkle { &mint } else { &navy }));
            shape.setStrokeColor(Some(if sparkle { &navy } else { &white }));
            shape.setLineWidth(if sparkle { 1. } else { 2. });
            tip.addSublayer(&shape);
        };
        polygon(&super::ARROW, false);
        for (x, y, r) in super::STARS {
            polygon(&super::star(x, y, r), true);
        }
        let (sx, sy) = mark.origin(w as i32, h as i32);
        tip.setPosition(NSPoint::new(f64::from(sx), h - f64::from(sy)));
        root.addSublayer(&tip);

        let label = CALayer::new();
        let (width, height, size) = if mark.click {
            (76., 26., 12.)
        } else {
            (
                (mark.caption.chars().count() as f64 * 8. + 32.).clamp(60., (w - 16.).max(60.)),
                34.,
                14.,
            )
        };
        let left = (x - width / 2.).clamp(8., (w - width - 8.).max(8.));
        label.setFrame(frame(
            left,
            if y + 73. > h { y - 80. } else { y + 30. },
            width,
            height,
        ));
        label.setCornerRadius(height / 2.);
        label.setBackgroundColor(Some(&navy));
        label.setOpacity(0.);
        if mark.click {
            label.setBorderWidth(1.);
            label.setBorderColor(Some(&mint));
        }
        let text = CATextLayer::new();
        text.setFrame(frame(8., (height - size - 6.) / 2., width - 16., size + 6.));
        text.setContentsScale(display.backingScaleFactor());
        text.setFontSize(size);
        text.setForegroundColor(Some(&NSColor::whiteColor().CGColor()));
        text.setAlignmentMode(&NSString::from_str("center"));
        text.setTruncationMode(&NSString::from_str("end"));
        // SAFETY: CATextLayer accepts immutable NSString and copies it.
        unsafe { text.setString(Some(&NSString::from_str(&mark.caption))) };
        label.addSublayer(&text);
        root.addSublayer(&label);
        mark.verify_position()?;
        panel.orderFrontRegardless();
        CATransaction::flush();

        animate(mark.duration(), || tip.setPosition(NSPoint::new(x, y)));
        animate(0.09, || {
            pulse.setOpacity(1.);
            if !mark.caption.is_empty() {
                label.setOpacity(1.);
            }
        });
        arrived()?;
        let cycles = if mark.click { 1 } else { 3 };
        let period = mark.dwell() / f64::from(cycles);
        for _ in 0..cycles {
            animate(period * 0.6, || {
                pulse.setFrame(frame(x - 25., y - 25., 50., 50.));
                pulse.setCornerRadius(25.);
                pulse.setOpacity(0.18);
            });
            animate(period * 0.4, || {
                pulse.setFrame(frame(x - 11., y - 11., 22., 22.));
                pulse.setCornerRadius(11.);
                pulse.setOpacity(1.);
            });
        }
        animate(super::FADE, || {
            tip.setOpacity(0.);
            pulse.setOpacity(0.);
            label.setOpacity(0.);
        });
        panel.orderOut(None);
        Ok(())
    })
}

pub(crate) fn draw(drawing: Drawing, mut link: Link) -> Result<()> {
    autoreleasepool(|_| {
        let (panel, display, root) = surface()?;
        let size = display.frame().size;
        let scene = drawing.layout(size.width as i32, size.height as i32, 1.)?;
        let color = |rgb: [u8; 3]| {
            let [r, g, b] = rgb.map(|n| f64::from(n) / 255.);
            NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.).CGColor()
        };
        let path = CGMutablePath::new();
        for stroke in &scene.strokes {
            for (i, &[x, y]) in stroke.iter().enumerate() {
                let (x, y) = (f64::from(x), size.height - f64::from(y));
                // SAFETY: owned geometry, null transform selects the identity.
                unsafe {
                    if i == 0 {
                        CGMutablePath::move_to_point(Some(&path), std::ptr::null(), x, y);
                    } else {
                        CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), x, y);
                    }
                }
            }
        }
        for (width, rgb) in [(6., [6, 16, 37]), (3., [199, 255, 69])] {
            let line = CAShapeLayer::new();
            line.setPath(Some(&path));
            line.setFillColor(None);
            line.setStrokeColor(Some(&color(rgb)));
            line.setLineWidth(width);
            root.addSublayer(&line);
        }
        let [left, top, width, height] = scene.label.map(f64::from);
        let card = CALayer::new();
        card.setFrame(frame(left, size.height - top - height, width, height));
        card.setBackgroundColor(Some(&color(scene.background)));
        card.setCornerRadius(12.);
        card.setBorderWidth(1.);
        card.setBorderColor(Some(&color([199, 255, 69])));
        for (index, line) in scene.lines.iter().enumerate() {
            let text = CATextLayer::new();
            text.setFrame(frame(
                8.,
                height - 29. - 20. * index as f64,
                width - 16.,
                20.,
            ));
            text.setContentsScale(display.backingScaleFactor());
            text.setFontSize(14.);
            text.setForegroundColor(Some(&color(scene.text)));
            text.setAlignmentMode(&NSString::from_str("center"));
            text.setTruncationMode(&NSString::from_str("end"));
            // SAFETY: CATextLayer accepts and retains this immutable NSString.
            unsafe { text.setString(Some(&NSString::from_str(line))) };
            card.addSublayer(&text);
        }
        root.addSublayer(&card);
        link.verify_position()?;
        panel.orderFrontRegardless();
        CATransaction::flush();
        arrived()?;
        while link.alive() {
            autoreleasepool(|_| {
                NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.035));
            });
        }
        panel.orderOut(None);
        Ok(())
    })
}
