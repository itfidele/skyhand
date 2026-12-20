use super::{Drawing, Link, Mark, arrived};
use anyhow::{Context, Result, ensure};
use objc2::{
    MainThreadMarker, MainThreadOnly,
    rc::{Retained, autoreleasepool},
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSEvent, NSPanel,
    NSScreen, NSWindowCollectionBehavior as Behavior, NSWindowSharingType, NSWindowStyleMask,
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

        let lime = NSColor::colorWithSRGBRed_green_blue_alpha(0.78, 1., 0.27, 1.).CGColor();
        let navy = NSColor::colorWithSRGBRed_green_blue_alpha(0.025, 0.064, 0.145, 0.98).CGColor();

        let pulse = CALayer::new();
        pulse.setFrame(frame(x - 11., y - 11., 22., 22.));
        pulse.setBorderColor(Some(&lime));
        pulse.setBorderWidth(3.);
        pulse.setCornerRadius(11.);
        pulse.setOpacity(0.);
        root.addSublayer(&pulse);

        let tip = CAShapeLayer::new();
        let path = CGMutablePath::new();
        // SAFETY: null is Core Graphics' identity transform. The path is owned here.
        unsafe {
            CGMutablePath::move_to_point(Some(&path), std::ptr::null(), 0., 0.);
            for (dx, dy) in [
                (4., -23.),
                (9., -17.),
                (14., -26.),
                (19., -23.),
                (14., -14.),
                (22., -13.),
            ] {
                CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), dx, dy);
            }
        }
        CGMutablePath::close_subpath(Some(&path));
        tip.setPath(Some(&path));
        tip.setFillColor(Some(&lime));
        tip.setStrokeColor(Some(&navy));
        tip.setLineWidth(1.6);
        tip.setPosition(NSEvent::mouseLocation());
        root.addSublayer(&tip);

        let label = CALayer::new();
        let width = (mark.caption.chars().count() as f64 * 8. + 32.).clamp(60., (w - 16.).max(60.));
        let left = (x - width / 2.).clamp(8., (w - width - 8.).max(8.));
        label.setFrame(frame(
            left,
            if y + 73. > h { y - 80. } else { y + 30. },
            width,
            34.,
        ));
        label.setCornerRadius(17.);
        label.setBackgroundColor(Some(&navy));
        label.setOpacity(0.);
        let text = CATextLayer::new();
        text.setFrame(frame(12., 6., width - 24., 20.));
        text.setContentsScale(display.backingScaleFactor());
        text.setFontSize(14.);
        text.setForegroundColor(Some(&NSColor::whiteColor().CGColor()));
        text.setAlignmentMode(&NSString::from_str("center"));
        text.setTruncationMode(&NSString::from_str("end"));
        // SAFETY: CATextLayer accepts immutable NSString and copies it.
        unsafe { text.setString(Some(&NSString::from_str(&mark.caption))) };
        label.addSublayer(&text);
        root.addSublayer(&label);
        panel.orderFrontRegardless();
        CATransaction::flush();

        animate(mark.duration(), || tip.setPosition(NSPoint::new(x, y)));
        animate(0.09, || {
            pulse.setOpacity(1.);
            label.setOpacity(1.);
        });
        arrived()?;
        for _ in 0..3 {
            animate(0.48, || {
                pulse.setFrame(frame(x - 25., y - 25., 50., 50.));
                pulse.setCornerRadius(25.);
                pulse.setOpacity(0.18);
            });
            animate(0.32, || {
                pulse.setFrame(frame(x - 11., y - 11., 22., 22.));
                pulse.setCornerRadius(11.);
                pulse.setOpacity(1.);
            });
        }
        animate(0.2, || {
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
