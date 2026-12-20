//! An override-redirect X11 window, shaped to the visible marks. Its input
//! region is empty, so the pointer and clicks pass straight through.
use super::{Link, Mark, Scene, Visual, arrived};
use anyhow::{Context, Result, ensure};
use cosmic_text::{
    Align, Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics,
    Shaping, SwashCache, Weight, Wrap,
};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::{
        shape::{ConnectionExt as _, SK, SO},
        xproto::*,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

type Rgb = [u8; 3];
const NAVY: Rgb = [0x06, 0x10, 0x25];
const WHITE: Rgb = [0xff; 3];
const WIDTH: i32 = 520;
const HEIGHT: i32 = 194;
const PILL: i32 = 36;
const ARROW: [(i32, i32); 7] = super::ARROW;

fn blend(under: Rgb, over: Rgb, alpha: u8) -> Rgb {
    let a = u16::from(alpha);
    std::array::from_fn(|i| {
        ((u16::from(over[i]) * a + u16::from(under[i]) * (255 - a)) / 255) as u8
    })
}

/// Signed distance to the arrow's outline, negative inside.
fn arrow(x: f64, y: f64) -> f64 {
    let mut inside = false;
    let mut nearest = f64::MAX;
    for (i, &(ax, ay)) in ARROW.iter().enumerate() {
        let (bx, by) = ARROW[(i + 1) % ARROW.len()];
        let (ax, ay, bx, by) = (f64::from(ax), f64::from(ay), f64::from(bx), f64::from(by));
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            inside = !inside;
        }
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        nearest = nearest.min((x - ax - t * dx).hypot(y - ay - t * dy));
    }
    if inside { -nearest } else { nearest }
}

fn pointer_color(u: f64, v: f64) -> Option<Rgb> {
    let mut color = None;
    if (-1.0..=25.).contains(&u) && (-1.0..=29.).contains(&v) {
        let edge = arrow(u, v);
        if edge <= 1. {
            color = Some(if edge > -1. { WHITE } else { super::INK });
        }
    }
    if (15.0..=37.).contains(&u) && (-10.0..=11.).contains(&v) {
        for (sx, sy, r) in super::STARS {
            let (dx, dy) = ((u - f64::from(sx)).abs(), (v - f64::from(sy)).abs());
            let edge = dx.max(dy) + 2. * dx.min(dy) - f64::from(r);
            if edge <= 1.5 {
                color = Some(if edge > 0. { super::INK } else { super::MINT });
            }
        }
    }
    color
}

/// A rendered caption, with coverage for each pixel of the pill's text area.
struct Caption {
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

impl Caption {
    fn render(text: &str, scale: f64, limit: i32, click: bool) -> Self {
        let size = (if click { 13. } else { 15. } * scale) as f32;
        Self::line(&mut FontSystem::new(), text, size, limit, false)
    }

    fn line(fonts: &mut FontSystem, text: &str, size: f32, limit: i32, answer: bool) -> Self {
        let mut caption = Self {
            width: 0,
            height: 0,
            alpha: Vec::new(),
        };
        // Shaping panics without any installed font. The arrow still helps.
        if text.is_empty() || fonts.db().faces().next().is_none() || limit < 1 {
            return caption;
        }
        let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.3));
        buffer.set_wrap(Wrap::None);
        if !answer {
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        }
        buffer.set_size(Some(limit as f32), None);
        let attrs = Attrs::new().family(Family::SansSerif).weight(if answer {
            Weight::MEDIUM
        } else {
            Weight::SEMIBOLD
        });
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(Align::Left));
        buffer.shape_until_scroll(fonts, false);
        let width = buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0., f32::max);
        if answer && width > limit as f32 {
            return caption;
        }
        caption.width = (width.ceil() as i32).clamp(0, limit);
        caption.height = (size * 1.3).ceil() as i32;
        caption.alpha = vec![0; (caption.width * caption.height) as usize];
        let mut cache = SwashCache::new();
        let white = Color::rgb(255, 255, 255);
        buffer.draw(fonts, &mut cache, white, |x, y, w, h, color| {
            for y in y..y.saturating_add_unsigned(h) {
                for x in x..x.saturating_add_unsigned(w) {
                    if (0..caption.width).contains(&x) && (0..caption.height).contains(&y) {
                        let i = (y * caption.width + x) as usize;
                        caption.alpha[i] = caption.alpha[i].max(color.a());
                    }
                }
            }
        });
        caption
    }

    fn at(&self, x: i32, y: i32) -> u8 {
        if (0..self.width).contains(&x) && (0..self.height).contains(&y) {
            self.alpha[(y * self.width + x) as usize]
        } else {
            0
        }
    }
}

struct Frame {
    origin: (i32, i32),
    size: (i32, i32),
    /// BGRX rows, and a mask with one bit per pixel and 32-bit aligned rows.
    pixels: Vec<u8>,
    mask: Vec<u8>,
    opacity: f64,
}

impl Frame {
    /// A plain X11 server has a one-bit window shape and cannot blend alpha.
    /// Dissolve that shape in ordered steps when there is no compositor.
    fn dissolve(&mut self, opacity: f64) {
        let row = (self.size.0 as usize).div_ceil(32) * 4;
        let threshold = (opacity * 16.).round() as u8;
        let order = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        for (index, byte) in self.mask.iter_mut().enumerate() {
            let pattern = order[index / row % 4];
            for bit in 0..8 {
                if pattern[bit % 4] >= threshold {
                    *byte &= !(1 << bit);
                }
            }
        }
    }
    fn overlay(scene: Scene, scale: f64, width: i32, height: i32) -> Result<Self> {
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let [l, t, w, h] = scene.label;
        let edge = if scene.background.is_none() { px(1) } else { 0 };
        let (mut left, mut top, mut right, mut bottom) =
            (l - edge, t - edge, l + w + edge, t + h + edge);
        for &[x, y] in scene.strokes.iter().flatten() {
            left = left.min(x - px(4)).max(0);
            top = top.min(y - px(4)).max(0);
            right = right.max(x + px(4)).min(width);
            bottom = bottom.max(y + px(4)).min(height);
        }
        if let Some(tip) = scene.pointer {
            let [l, t, r, b] = super::placement::pointer_bounds(tip, scale);
            left = left.min(l);
            top = top.min(t);
            right = right.max(r);
            bottom = bottom.max(b);
        }
        let (width, height) = (right - left, bottom - top);
        ensure!(
            i64::from(width) * i64::from(height) <= 36_000_000,
            "Overlay target too large"
        );
        let row = (width as usize).div_ceil(32) * 4;
        let mut frame = Self {
            origin: (left, top),
            size: (width, height),
            pixels: vec![0; (width * height * 4) as usize],
            mask: vec![0; row * height as usize],
            opacity: 1.,
        };
        let mut paint = |x: i32, y: i32, [r, g, b]: Rgb| {
            let (x, y) = (x - left, y - top);
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let i = ((y * width + x) * 4) as usize;
                frame.pixels[i..i + 4].copy_from_slice(&[b, g, r, 0]);
                frame.mask[y as usize * row + x as usize / 8] |= 1 << (x % 8);
            }
        };
        for (radius, color) in [(px(3), NAVY), (px(3) / 2, scene.accent)] {
            for pair in scene.strokes.iter().flat_map(|line| line.windows(2)) {
                let [x, y] = pair[0];
                let [dx, dy] = [pair[1][0] - x, pair[1][1] - y];
                let n = dx.abs().max(dy.abs()).max(1);
                for i in 0..=n {
                    let (a, b) = (x + i * dx / n, y + i * dy / n);
                    for v in -radius..=radius {
                        for u in -radius..=radius {
                            if v * v + u * u <= radius * radius {
                                paint(a + u, b + v, color);
                            }
                        }
                    }
                }
            }
        }
        if let Some([cx, cy]) = scene.pointer {
            let [l, t, r, b] = super::placement::pointer_bounds([cx, cy], scale);
            for y in t..b {
                for x in l..r {
                    if let Some(color) =
                        pointer_color(f64::from(x - cx) / scale, f64::from(y - cy) / scale)
                    {
                        paint(x, y, color);
                    }
                }
            }
        }
        let mut fonts = FontSystem::new();
        let lines: Vec<_> = scene
            .lines
            .iter()
            .map(|s| {
                Caption::line(
                    &mut fonts,
                    s,
                    scene.font_size as f32,
                    w - 2 * scene.padding,
                    scene.background.is_none(),
                )
            })
            .collect();
        let Some(background) = scene.background else {
            // X11 has a one-bit mask. Outline the inked glyphs first, then
            // composite the antialiased text over that edge alone.
            for (index, line) in lines.iter().enumerate() {
                ensure!(
                    line.alpha.iter().any(|&a| a > 64),
                    "Cannot draw answer text"
                );
                let y =
                    t + index as i32 * scene.line_height + (scene.line_height - line.height) / 2;
                for (i, &alpha) in line.alpha.iter().enumerate() {
                    if alpha > 64 {
                        let x = l + i as i32 % line.width;
                        let y = y + i as i32 / line.width;
                        for dy in -edge..=edge {
                            for dx in -edge..=edge {
                                paint(x + dx, y + dy, super::INK);
                            }
                        }
                    }
                }
                for (i, &alpha) in line.alpha.iter().enumerate() {
                    if alpha > 0 {
                        paint(
                            l + i as i32 % line.width,
                            y + i as i32 / line.width,
                            blend(super::INK, scene.text, alpha),
                        );
                    }
                }
            }
            return Ok(frame);
        };
        let radius = px(12);
        for y in 0..h {
            for x in 0..w {
                let dx = x - x.clamp(radius, w - radius);
                let dy = y - y.clamp(radius, h - radius);
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                let line = (y - scene.padding).div_euclid(scene.line_height);
                let alpha = lines.get(line as usize).map_or(0, |c| {
                    c.at(
                        x - (w - c.width) / 2,
                        y - scene.padding - line * scene.line_height,
                    )
                });
                paint(x + l, y + t, blend(background, scene.text, alpha));
            }
        }
        Ok(frame)
    }

    fn draw(
        target: (i32, i32),
        screen: i32,
        scale: f64,
        caption: &Caption,
        pulse: Option<f64>,
        click: bool,
    ) -> Self {
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let (w, h) = (px(WIDTH), px(HEIGHT));
        let centered = target.0 - w / 2;
        let left = if pulse.is_some() {
            centered.clamp(0, (screen - w).max(0))
        } else {
            centered
        };
        let (cx, cy) = (target.0 - left, h / 2);
        let pill_height = px(if click { 27 } else { PILL });
        let pill = pulse.filter(|_| caption.width > 0).map(|_| {
            let width = (caption.width + px(28)).min(w);
            let x = (cx - width / 2).clamp(0, w - width);
            let y = if target.1 < px(86) {
                cy + px(40)
            } else {
                cy - px(40) - pill_height
            };
            (x, y, width)
        });
        let radius = pulse.map(|t| (18. + 7. * (t * 7.5).sin()) * scale);
        let half = f64::from(pill_height) / 2.;
        let row = (w as usize).div_ceil(32) * 4;
        let mut pixels = vec![0; (w * h * 4) as usize];
        let mut mask = vec![0; row * h as usize];
        for y in 0..h {
            for x in 0..w {
                let mut color = None;
                let (dx, dy) = (f64::from(x - cx), f64::from(y - cy));
                if radius.is_some_and(|r| (dx.hypot(dy) - r).abs() <= 1.5 * scale) {
                    color = Some(super::MINT);
                }
                if let Some((left, top, width)) = pill {
                    // Distance to the segment between the two rounded ends.
                    let (fx, fy) = (f64::from(x - left) + 0.5, f64::from(y - top) + 0.5);
                    let end = (f64::from(width) - half).max(half);
                    if (fx - fx.clamp(half, end)).hypot(fy - half) <= half {
                        let text = caption.at(
                            x - left - (width - caption.width) / 2,
                            y - top - (pill_height - caption.height) / 2,
                        );
                        color = Some(blend(super::INK, WHITE, text));
                    }
                }
                let color = pointer_color(dx / scale, dy / scale).or(color);
                if let Some([r, g, b]) = color {
                    let i = ((y * w + x) * 4) as usize;
                    pixels[i..i + 4].copy_from_slice(&[b, g, r, 0]);
                    mask[y as usize * row + x as usize / 8] |= 1 << (x % 8);
                }
            }
        }
        Self {
            origin: (left, target.1 - cy),
            size: (w, h),
            pixels,
            mask,
            opacity: 1.,
        }
    }
}

/// Xft.dpi is how desktops publish their text scale on X11.
fn scale(conn: &RustConnection) -> f64 {
    x11rb::resource_manager::new_from_default(conn)
        .ok()
        .and_then(|db| db.get_value::<f64>("Xft.dpi", "").ok().flatten())
        .map_or(1., |dpi| dpi / 96.)
        .clamp(1., 4.)
}

pub(crate) fn present(mark: Mark) -> Result<()> {
    let (conn, index) = x11rb::connect(None).context("An X11 display is required")?;
    let setup = conn.setup();
    let screen = &setup.roots[index];
    let (width, height) = (
        i32::from(screen.width_in_pixels),
        i32::from(screen.height_in_pixels),
    );
    ensure!(
        width >= 320
            && height >= 240
            && (0..width).contains(&mark.x)
            && (0..height).contains(&mark.y),
        "Target outside display"
    );
    let scale = scale(&conn);
    let limit = (((WIDTH - 60) as f64) * scale) as i32;
    let caption = Caption::render(&mark.caption, scale, limit.min(width - 60), mark.click);

    let blank = Caption {
        width: 0,
        height: 0,
        alpha: Vec::new(),
    };
    let motion = mark.motion(width, height, scale);
    let point = |elapsed| {
        let (x, y) = motion.point(elapsed);
        (x.round() as i32, y.round() as i32)
    };
    let start = point(0.);
    let first = Frame::draw(start, width, scale, &blank, None, mark.click);
    let wm = conn
        .intern_atom(false, format!("_NET_WM_CM_S{index}").as_bytes())?
        .reply()?
        .atom;
    let compositor = conn.get_selection_owner(wm)?.reply()?.owner != 0;
    mark.verify_position()?;
    display(&conn, screen, &first, |show| {
        let began = Instant::now();
        let mut acknowledged = false;
        loop {
            let elapsed = began.elapsed().as_secs_f64();
            let pulse = (elapsed >= motion.duration).then_some(elapsed - motion.duration);
            let mut frame = Frame::draw(point(elapsed), width, scale, &caption, pulse, mark.click);
            let fade = (elapsed - motion.duration - mark.dwell()) / super::FADE;
            if acknowledged && fade >= 1. {
                return Ok(());
            }
            if fade > 0. && acknowledged {
                if compositor {
                    frame.opacity = 1. - fade;
                } else {
                    frame.dissolve(1. - fade);
                }
            }
            show(&frame)?;
            if pulse.is_some() && !acknowledged {
                arrived()?;
                acknowledged = true;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    })
}

pub(crate) fn draw(drawing: Visual, mut link: Link) -> Result<()> {
    let (conn, index) = x11rb::connect(None).context("An X11 display is required")?;
    let screen = &conn.setup().roots[index];
    let (w, h) = (
        i32::from(screen.width_in_pixels),
        i32::from(screen.height_in_pixels),
    );
    let scale = scale(&conn);
    let scene = drawing.layout(w, h, scale)?;
    let frame = Frame::overlay(scene, scale, w, h)?;
    link.verify_position()?;
    display(&conn, screen, &frame, |_| {
        arrived()?;
        while link.alive() {
            std::thread::sleep(Duration::from_millis(35));
        }
        Ok(())
    })
}

type Show<'a> = dyn Fn(&Frame) -> Result<()> + 'a;

fn display(
    conn: &RustConnection,
    screen: &Screen,
    first: &Frame,
    run: impl FnOnce(&Show<'_>) -> Result<()>,
) -> Result<()> {
    let setup = conn.setup();
    ensure!(
        screen.root_depth == 24
            && setup.image_byte_order == ImageOrder::LSB_FIRST
            && setup.bitmap_format_bit_order == ImageOrder::LSB_FIRST
            && setup.bitmap_format_scanline_pad == 32,
        "Unsupported X11 pixel format"
    );
    conn.shape_query_version()?
        .reply()
        .context("The X11 SHAPE extension is required")?;
    let size = (first.size.0 as u16, first.size.1 as u16);
    let (window, mask) = (conn.generate_id()?, conn.generate_id()?);
    let (gc, mask_gc) = (conn.generate_id()?, conn.generate_id()?);
    conn.create_window(
        screen.root_depth,
        window,
        screen.root,
        first.origin.0 as i16,
        first.origin.1 as i16,
        size.0,
        size.1,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new().override_redirect(1),
    )?
    .check()?;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"skyhand-overlay\0Skyhand\0",
    )?;
    conn.shape_rectangles(
        SO::SET,
        SK::INPUT,
        ClipOrdering::UNSORTED,
        window,
        0,
        0,
        &[],
    )?
    .check()?;
    conn.create_pixmap(1, mask, window, size.0, size.1)?
        .check()?;
    conn.create_gc(gc, window, &CreateGCAux::new())?.check()?;
    conn.create_gc(
        mask_gc,
        mask,
        &CreateGCAux::new().foreground(1).background(0),
    )?
    .check()?;

    let opacity = conn
        .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")?
        .reply()?
        .atom;
    let show = |frame: &Frame| -> Result<()> {
        if frame.opacity < 1. {
            conn.change_property32(
                PropMode::REPLACE,
                window,
                opacity,
                AtomEnum::CARDINAL,
                &[(frame.opacity * f64::from(u32::MAX)) as u32],
            )?;
        }
        // A request holds 256 KiB without BIG-REQUESTS. Send a few rows at a time.
        let stride = frame.size.0 as usize * 4;
        let rows = (200 * 1024 / stride).max(1);
        let mask_stride = (frame.size.0 as usize).div_ceil(32) * 4;
        let mask_rows = (200 * 1024 / mask_stride).max(1);
        for (i, part) in frame.mask.chunks(mask_rows * mask_stride).enumerate() {
            conn.put_image(
                ImageFormat::XY_BITMAP,
                mask,
                mask_gc,
                size.0,
                (part.len() / mask_stride) as u16,
                0,
                (i * mask_rows) as i16,
                0,
                1,
                part,
            )?;
        }
        conn.shape_mask(SO::SET, SK::BOUNDING, window, 0, 0, mask)?;
        let place = ConfigureWindowAux::new()
            .x(frame.origin.0)
            .y(frame.origin.1)
            .stack_mode(StackMode::ABOVE);
        conn.configure_window(window, &place)?;
        for (i, part) in frame.pixels.chunks(rows * stride).enumerate() {
            let count = (part.len() / stride) as u16;
            let y = (i * rows) as i16;
            conn.put_image(
                ImageFormat::Z_PIXMAP,
                window,
                gc,
                size.0,
                count,
                0,
                y,
                0,
                screen.root_depth,
                part,
            )?;
        }
        // Wait for the server, so that slow displays skip frames, not queue them.
        conn.sync()?;
        while let Some(event) = conn.poll_for_event()? {
            if let x11rb::protocol::Event::Error(error) = event {
                anyhow::bail!("X11 overlay error {:?}", error.error_kind)
            }
        }
        Ok(())
    };
    conn.map_window(window)?.check()?;
    show(first)?;

    run(&show)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_tip_is_the_target() {
        assert!(arrow(0., 0.) <= 0.01);
        assert!(arrow(6., 8.) < -1.);
        assert!(arrow(-5., -5.) > 5.);
    }
    #[test]
    fn independent_pointer_has_white_edges_mint_stars_and_a_fallback_fade() {
        let blank = Caption {
            width: 0,
            height: 0,
            alpha: Vec::new(),
        };
        let mut frame = Frame::draw((480, 350), 1024, 1., &blank, None, true);
        let color = |x: i32, y: i32| {
            let index =
                ((350 - frame.origin.1 + y) * frame.size.0 + 480 - frame.origin.0 + x) as usize * 4;
            [
                frame.pixels[index + 2],
                frame.pixels[index + 1],
                frame.pixels[index],
            ]
        };
        assert_eq!(color(0, 0), WHITE);
        assert_eq!(color(6, 8), super::super::INK);
        assert_eq!(color(23, -2), super::super::MINT);
        let coverage = |f: &Frame| f.mask.iter().map(|b| b.count_ones()).sum::<u32>();
        let full = coverage(&frame);
        frame.dissolve(0.5);
        assert!((1..full).contains(&coverage(&frame)));
        frame.dissolve(0.);
        assert_eq!(coverage(&frame), 0);
    }

    #[test]
    fn caption_stays_on_screen_and_only_marks_are_opaque() {
        let caption = Caption {
            width: 200,
            height: 20,
            alpha: vec![255; 4000],
        };
        for x in [0, 640, 1279] {
            let frame = Frame::draw((x, 400), 1280, 1., &caption, Some(0.), false);
            assert!(frame.origin.0 >= 0 && frame.origin.0 + frame.size.0 <= 1280);
            let opaque: u32 = frame.mask.iter().map(|b| b.count_ones()).sum();
            assert!((8_000..12_000).contains(&opaque), "{opaque}");
        }
    }

    #[test]
    fn answer_keeps_gaps_transparent_while_stroking_each_glyph() {
        let scene = Scene {
            strokes: vec![vec![[15, 42], [85, 42]]],
            pointer: Some([60, 115]),
            label: [115, 30, 380, 62],
            lines: vec!["Washington, DC".into(), "1:44 AM".into()],
            font_size: 20,
            line_height: 31,
            padding: 0,
            text: WHITE,
            accent: crate::MINT,
            background: None,
        };
        let frame = Frame::overlay(scene, 1., 640, 480);
        if FontSystem::new().db().faces().next().is_none() {
            assert!(frame.is_err());
            return;
        }
        let frame = frame.unwrap();
        // The pointer extends beyond the label and strokes. Its stars must
        // survive cropping at the far edge of the transparent X11 surface.
        let star = ((113 - frame.origin.1) * frame.size.0 + 83 - frame.origin.0) as usize * 4;
        let [r, g, b] = crate::MINT;
        assert_eq!(&frame.pixels[star..star + 4], &[b, g, r, 0]);
        let visible: u32 = frame.mask.iter().map(|b| b.count_ones()).sum();
        assert!((500..9_000).contains(&visible));
        for [r, g, b] in [WHITE, crate::MINT, crate::INK] {
            assert!(frame.pixels.as_chunks::<4>().0.contains(&[b, g, r, 0]));
        }
    }
}
