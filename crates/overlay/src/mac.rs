use super::{Link, Mark, Visual, arrived};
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
use objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSValue};
use objc2_quartz_core::{
    CAKeyframeAnimation, CALayer, CAMediaTiming, CAShapeLayer, CATextLayer, CATransaction,
};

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

/// AppKit uses logical points and a bottom-left origin. Give Core Animation
/// the same trajectory as the other native renderers.
fn pointer_animation(motion: &super::motion::Motion, height: f64) -> Retained<CAKeyframeAnimation> {
    let animation =
        CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str("position")));
    let frames = (motion.duration * 120.).ceil() as u32;
    let points: Vec<Retained<objc2::runtime::AnyObject>> = (0..=frames)
        .map(|i| {
            let (x, y) = motion.point(f64::from(i) / f64::from(frames) * motion.duration);
            NSValue::new(NSPoint::new(x, height - y)).into()
        })
        .collect();
    // SAFETY: each immutable NSValue contains the CGPoint required by position.
    unsafe { animation.setValues(Some(&NSArray::from_retained_slice(&points))) };
    animation.setDuration(motion.duration);
    animation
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
        let motion = mark.motion(w as i32, h as i32, 1.);
        let animation = pointer_animation(&motion, h);
        let (sx, sy) = motion.point(0.);
        tip.setPosition(NSPoint::new(sx, h - sy));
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

        animate(motion.duration, || {
            // Set the final model position without a competing implicit animation.
            CATransaction::setDisableActions(true);
            tip.setPosition(NSPoint::new(x, y));
            tip.addAnimation_forKey(&animation, Some(&NSString::from_str("position")));
        });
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

fn paint(root: &CALayer, size: NSSize, scale: f64, scene: super::Scene) -> Result<()> {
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
        if stroke.len() > 2 && stroke.first() == stroke.last() {
            CGMutablePath::close_subpath(Some(&path));
        }
    }
    for (width, rgb) in [(6., [6, 16, 37]), (3., scene.accent)] {
        let line = CAShapeLayer::new();
        line.setPath(Some(&path));
        line.setFillColor(None);
        line.setStrokeColor(Some(&color(rgb)));
        line.setLineWidth(width);
        line.setLineJoin(&NSString::from_str("round"));
        line.setLineCap(&NSString::from_str("round"));
        root.addSublayer(&line);
    }
    let [left, top, width, height] = scene.label.map(f64::from);
    let padding = f64::from(scene.padding);
    let leading = f64::from(scene.line_height);
    let label = CALayer::new();
    label.setContentsScale(scale);
    label.setFrame(frame(left, size.height - top - height, width, height));
    if let Some(background) = scene.background {
        label.setBackgroundColor(Some(&color(background)));
        label.setCornerRadius(12.);
        label.setBorderWidth(1.);
        label.setBorderColor(Some(&color(scene.accent)));
    } else {
        // Couple a soft shadow with a tight edge on each text line. The
        // spaces between words and lines remain transparent.
        label.setShadowColor(Some(&color(super::INK)));
        label.setShadowOpacity(1.);
        label.setShadowRadius(1.8);
        label.setShadowOffset(NSSize::new(0., -0.5));
    }
    for (index, line) in scene.lines.iter().enumerate() {
        let text = CATextLayer::new();
        text.setFrame(frame(
            padding,
            height - padding - leading * (index + 1) as f64,
            width - 2. * padding,
            leading,
        ));
        text.setContentsScale(scale);
        text.setFontSize(f64::from(scene.font_size));
        text.setForegroundColor(Some(&color(scene.text)));
        // SAFETY: CATextLayer accepts and retains this immutable NSString.
        unsafe { text.setString(Some(&NSString::from_str(line))) };
        if scene.background.is_some() {
            text.setAlignmentMode(&NSString::from_str("center"));
            text.setTruncationMode(&NSString::from_str("end"));
        } else {
            let measured = text.preferredFrameSize();
            ensure!(
                measured.width <= width && measured.height <= leading,
                "Cannot fit answer text"
            );
            text.setAlignmentMode(&NSString::from_str("left"));
            text.setShadowColor(Some(&color(super::INK)));
            text.setShadowOpacity(1.);
            text.setShadowRadius(0.9);
            text.setShadowOffset(NSSize::new(0., 0.));
        }
        label.addSublayer(&text);
    }
    root.addSublayer(&label);
    Ok(())
}

pub(crate) fn draw(drawing: Visual, mut link: Link) -> Result<()> {
    autoreleasepool(|_| {
        let (panel, display, root) = surface()?;
        let size = display.frame().size;
        let scene = drawing.layout(size.width as i32, size.height as i32, 1.)?;
        paint(&root, size, display.backingScaleFactor(), scene)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_keyframes_place_the_tip_on_the_verified_control() {
        autoreleasepool(|_| {
            let mut mark = Mark::new(450, 80, None, 1.);
            mark.previous = Some((50, 80));
            let motion = mark.motion(640, 480, 1.);
            let animation = pointer_animation(&motion, 480.);
            assert_eq!(animation.duration(), motion.duration);
            let points = animation.values().unwrap();
            let point = |i| {
                points
                    .objectAtIndex(i)
                    .downcast::<NSValue>()
                    .unwrap()
                    .get_point()
                    .unwrap()
            };
            assert_eq!(point(0), NSPoint::new(50., 400.));
            assert!(point(points.count() / 2).y < 400.);
            assert_eq!(point(points.count() - 1), NSPoint::new(450., 400.));
        });
    }

    #[test]
    fn measure_native_answer_text_before_presenting() {
        autoreleasepool(|_| {
            // Exercise real Core Animation font metrics offscreen. Never
            // create an application, window or screen capture in this test.
            let sample = |width| crate::Scene {
                strokes: Vec::new(),
                label: [60, 140, width, 62],
                lines: vec!["Washington, DC".into(), "1:44 AM".into()],
                font_size: 20,
                line_height: 31,
                padding: 0,
                text: [255; 3],
                accent: crate::MINT,
                background: None,
            };
            let size = NSSize::new(640., 480.);
            for scale in [1., 2.] {
                paint(&CALayer::new(), size, scale, sample(350)).unwrap();
                assert!(paint(&CALayer::new(), size, scale, sample(24)).is_err());
            }
        });
    }
}
