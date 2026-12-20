//! An override-redirect X11 window, shaped to the visible marks. Its input
//! region is empty, so the pointer and clicks pass straight through.
use super::{Drawing, Link, Mark, arrived};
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
const LIME: Rgb = [0xc7, 0xff, 0x45];
const NAVY: Rgb = [0x06, 0x10, 0x25];
const WHITE: Rgb = [0xff; 3];
const WIDTH: i32 = 520;
const HEIGHT: i32 = 194;
const PILL: i32 = 36;
const ARROW: [(f64, f64); 7] = [
    (0., 0.),
    (4., 23.),
    (9., 17.),
    (14., 26.),
    (19., 23.),
    (14., 14.),
    (22., 13.),
];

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
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            inside = !inside;
        }
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        nearest = nearest.min((x - ax - t * dx).hypot(y - ay - t * dy));
    }
    if inside { -nearest } else { nearest }
}

/// A rendered caption, with coverage for each pixel of the pill's text area.
struct Caption {
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

impl Caption {
    fn render(text: &str, scale: f64, limit: i32) -> Self {
        let mut caption = Self {
            width: 0,
            height: 0,
            alpha: Vec::new(),
        };
        let mut fonts = FontSystem::new();
        // Shaping panics without any installed font. The arrow still helps.
        if text.is_empty() || fonts.db().faces().next().is_none() || limit < 1 {
            return caption;
        }
        let size = (15. * scale) as f32;
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, size * 1.3));
        buffer.set_wrap(Wrap::None);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        buffer.set_size(Some(limit as f32), None);
        let attrs = Attrs::new()
            .family(Family::SansSerif)
            .weight(Weight::SEMIBOLD);
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(Align::Left));
        buffer.shape_until_scroll(&mut fonts, false);
        let width = buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0., f32::max);
        caption.width = (width.ceil() as i32).clamp(0, limit);
        caption.height = (size * 1.3).ceil() as i32;
        caption.alpha = vec![0; (caption.width * caption.height) as usize];
        let mut cache = SwashCache::new();
        let white = Color::rgb(255, 255, 255);
        buffer.draw(&mut fonts, &mut cache, white, |x, y, w, h, color| {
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
}

impl Frame {
    fn tutorial(scene: super::drawing::Scene, scale: f64, width: i32, height: i32) -> Result<Self> {
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let [l, t, w, h] = scene.label;
        let (mut left, mut top, mut right, mut bottom) = (l, t, l + w, t + h);
        for &[x, y] in scene.strokes.iter().flatten() {
            left = left.min(x - px(4)).max(0);
            top = top.min(y - px(4)).max(0);
            right = right.max(x + px(4)).min(width);
            bottom = bottom.max(y + px(4)).min(height);
        }
        let (width, height) = (right - left, bottom - top);
        ensure!(
            i64::from(width) * i64::from(height) <= 36_000_000,
            "Tutorial target too large"
        );
        let row = (width as usize).div_ceil(32) * 4;
        let mut frame = Self {
            origin: (left, top),
            size: (width, height),
            pixels: vec![0; (width * height * 4) as usize],
            mask: vec![0; row * height as usize],
        };
        let mut paint = |x: i32, y: i32, [r, g, b]: Rgb| {
            let (x, y) = (x - left, y - top);
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let i = ((y * width + x) * 4) as usize;
                frame.pixels[i..i + 4].copy_from_slice(&[b, g, r, 0]);
                frame.mask[y as usize * row + x as usize / 8] |= 1 << (x % 8);
            }
        };
        for (radius, color) in [(px(3), NAVY), (px(3) / 2, LIME)] {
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
        let lines: Vec<_> = scene
            .lines
            .iter()
            .map(|s| Caption::render(s, scale, w - px(16)))
            .collect();
        let radius = px(12);
        for y in 0..h {
            for x in 0..w {
                let dx = x - x.clamp(radius, w - radius);
                let dy = y - y.clamp(radius, h - radius);
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                let line = (y - px(8)).div_euclid(px(20));
                let alpha = lines.get(line as usize).map_or(0, |c| {
                    c.at(x - (w - c.width) / 2, y - px(8) - line * px(20))
                });
                paint(x + l, y + t, blend(scene.background, scene.text, alpha));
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
        let pill = pulse.filter(|_| caption.width > 0).map(|_| {
            let width = (caption.width + px(28)).min(w);
            let x = (cx - width / 2).clamp(0, w - width);
            let y = if target.1 < px(86) {
                cy + px(40)
            } else {
                cy - px(78)
            };
            (x, y, width)
        });
        let radius = pulse.map(|t| (18. + 7. * (t * 7.5).sin()) * scale);
        let half = f64::from(px(PILL)) / 2.;
        let row = (w as usize).div_ceil(32) * 4;
        let mut pixels = vec![0; (w * h * 4) as usize];
        let mut mask = vec![0; row * h as usize];
        for y in 0..h {
            for x in 0..w {
                let mut color = None;
                let (dx, dy) = (f64::from(x - cx), f64::from(y - cy));
                if radius.is_some_and(|r| (dx.hypot(dy) - r).abs() <= 1.5 * scale) {
                    color = Some(LIME);
                }
                if let Some((left, top, width)) = pill {
                    // Distance to the segment between the two rounded ends.
                    let (fx, fy) = (f64::from(x - left) + 0.5, f64::from(y - top) + 0.5);
                    let end = (f64::from(width) - half).max(half);
                    if (fx - fx.clamp(half, end)).hypot(fy - half) <= half {
                        let text = caption.at(
                            x - left - (width - caption.width) / 2,
                            y - top - (px(PILL) - caption.height) / 2,
                        );
                        color = Some(blend(NAVY, WHITE, text));
                    }
                }
                let edge = arrow(dx / scale, dy / scale);
                if edge <= 1. {
                    color = Some(if edge > -1. { NAVY } else { LIME });
                }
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
    let caption = Caption::render(&mark.caption, scale, limit.min(width - 60));

    let blank = Caption {
        width: 0,
        height: 0,
        alpha: Vec::new(),
    };
    let start = conn.query_pointer(screen.root)?.reply()?;
    let start = (i32::from(start.root_x), i32::from(start.root_y));
    let first = Frame::draw(start, width, scale, &blank, None);
    display(&conn, screen, &first, |show| {
        let began = Instant::now();
        let mut acknowledged = false;
        loop {
            let elapsed = began.elapsed().as_secs_f64();
            let t = (elapsed / mark.duration()).min(1.);
            let ease = t * t * (3. - 2. * t);
            let between =
                |a: i32, b: i32| (f64::from(a) * (1. - ease) + f64::from(b) * ease).round() as i32;
            let point = (between(start.0, mark.x), between(start.1, mark.y));
            let pulse = (t >= 1.).then_some(elapsed - mark.duration());
            show(&Frame::draw(point, width, scale, &caption, pulse))?;
            if t >= 1. && !acknowledged {
                arrived()?;
                acknowledged = true;
            }
            if elapsed > mark.duration() + 2.6 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    })
}

pub(crate) fn draw(drawing: Drawing, mut link: Link) -> Result<()> {
    let (conn, index) = x11rb::connect(None).context("An X11 display is required")?;
    let screen = &conn.setup().roots[index];
    let (w, h) = (
        i32::from(screen.width_in_pixels),
        i32::from(screen.height_in_pixels),
    );
    let scale = scale(&conn);
    let scene = drawing.layout(w, h, scale)?;
    let frame = Frame::tutorial(scene, scale, w, h)?;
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

    let show = |frame: &Frame| -> Result<()> {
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
    fn caption_stays_on_screen_and_only_marks_are_opaque() {
        let caption = Caption {
            width: 200,
            height: 20,
            alpha: vec![255; 4000],
        };
        for x in [0, 640, 1279] {
            let frame = Frame::draw((x, 400), 1280, 1., &caption, Some(0.));
            assert!(frame.origin.0 >= 0 && frame.origin.0 + frame.size.0 <= 1280);
            let opaque: u32 = frame.mask.iter().map(|b| b.count_ones()).sum();
            assert!((8_000..12_000).contains(&opaque), "{opaque}");
        }
    }
}
