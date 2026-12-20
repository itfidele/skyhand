//! Win32 layered tool window. Only the small sprite area is repainted. No
//! activation, input hooks, capture or real pointer movement is involved.
use super::{Link, Mark, Scene, Visual, arrived};
use anyhow::{Result, ensure};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT, SIZE},
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CLEAR: u32 = 0xff00ff; // COLORREF uses BGR
const NAVY: u32 = 0x251006;
const STYLES: u32 =
    WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW;

struct Surface {
    window: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    clear: HBRUSH,
    lime: HBRUSH,
    navy: HBRUSH,
    edge: HPEN,
    outline: HPEN,
    fine: HPEN,
    click: bool,
    ring: HPEN,
    font: HFONT,
    size: SIZE,
    scale: f64,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: these handles are owned only here on the creating thread.
        // Release the DC before the objects it has selected.
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            for h in [
                self.bitmap,
                self.clear,
                self.lime,
                self.navy,
                self.edge,
                self.outline,
                self.fine,
                self.ring,
                self.font,
            ] {
                if !h.is_null() {
                    DeleteObject(h);
                }
            }
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
        }
    }
}

fn display() -> (SIZE, f64) {
    // SAFETY: This helper sets DPI awareness before creating any windows.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let scale = (GetDpiForSystem() as f64 / 96.).clamp(1., 4.);
        let size = SIZE {
            cx: GetSystemMetrics(SM_CXSCREEN),
            cy: GetSystemMetrics(SM_CYSCREEN),
        };
        (size, scale)
    }
}

impl Surface {
    fn new(screen: SIZE, scale: f64, scene: Option<&Scene>, click: bool) -> Result<Self> {
        // SAFETY: this dedicated thread has no prior windows. STATIC is a
        // system class. The hidden top-level popup has no owner or input.
        unsafe {
            let px = |v: i32| (f64::from(v) * scale).round() as i32;
            let large = scene.is_some();
            let answer = scene.is_some_and(|s| s.background.is_none());
            let size = if large {
                let SIZE { cx, cy } = screen;
                ensure!(
                    cx > 0 && cy > 0 && i64::from(cx) * i64::from(cy) <= 36_000_000,
                    "Unsupported overlay display size"
                );
                screen
            } else {
                SIZE {
                    cx: px(520),
                    cy: px(194),
                }
            };
            let window = CreateWindowExW(
                STYLES,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                size.cx,
                size.cy,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            ensure!(!window.is_null(), "Cannot create overlay");
            let screen = GetDC(null_mut());
            let (dc, bitmap) = if screen.is_null() {
                (null_mut(), null_mut())
            } else {
                let dc = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, size.cx, size.cy);
                ReleaseDC(null_mut(), screen);
                (dc, bitmap)
            };
            let color = |[r, g, b]: [u8; 3]| u32::from_le_bytes([r, g, b, 0]);
            let ink = color(super::INK);
            let accent = color(scene.map_or(super::MINT, |s| s.accent));
            let surface = Self {
                click,
                window,
                dc,
                bitmap,
                size,
                scale,
                clear: CreateSolidBrush(CLEAR),
                lime: CreateSolidBrush(accent),
                navy: CreateSolidBrush(ink),
                edge: CreatePen(PS_SOLID, px(2), 0xffffff),
                outline: CreatePen(PS_SOLID, px(6), NAVY),
                fine: CreatePen(PS_SOLID, px(1), ink),
                ring: CreatePen(PS_SOLID, px(3), accent),
                font: CreateFontW(
                    -scene.map_or_else(|| px(if click { 13 } else { 15 }), |s| s.font_size),
                    0,
                    0,
                    0,
                    if answer { 500 } else { 600 },
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    // Anti-aliasing directly onto the key color leaves a
                    // magenta fringe. Answers have no opaque label behind them.
                    u32::from(if answer {
                        NONANTIALIASED_QUALITY
                    } else {
                        ANTIALIASED_QUALITY
                    }),
                    0,
                    w!("Segoe UI"),
                ),
            };
            ensure!(
                [
                    dc,
                    bitmap,
                    surface.clear,
                    surface.lime,
                    surface.navy,
                    surface.edge,
                    surface.outline,
                    surface.fine,
                    surface.ring,
                    surface.font
                ]
                .into_iter()
                .all(|h| !h.is_null()),
                "Cannot allocate overlay surface"
            );
            let mut affinity = 0;
            ensure!(
                SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) != 0
                    && GetWindowDisplayAffinity(window, &mut affinity) != 0
                    && affinity == WDA_EXCLUDEFROMCAPTURE,
                "Overlay capture exclusion unavailable"
            );
            ensure!(
                !SelectObject(dc, bitmap).is_null() && !SelectObject(dc, surface.font).is_null(),
                "Cannot select overlay surface"
            );
            SetTextColor(dc, 0xffffff);
            SetBkMode(dc, TRANSPARENT as i32);
            Ok(surface)
        }
    }

    fn pointer(&self, x: i32, y: i32) -> Result<()> {
        let dc = self.dc;
        let px = |v: i32| (f64::from(v) * self.scale).round() as i32;
        // SAFETY: the surface owns the DC, brushes and pens, and Polygon
        // consumes each local point array before returning.
        unsafe {
            let point = |(dx, dy)| POINT {
                x: x + px(dx),
                y: y + px(dy),
            };
            SelectObject(dc, self.edge);
            SelectObject(dc, self.navy);
            let arrow = super::ARROW.map(point);
            ensure!(
                Polygon(dc, arrow.as_ptr(), arrow.len() as i32) != 0,
                "Cannot draw pointer"
            );
            SelectObject(dc, self.fine);
            SelectObject(dc, self.lime);
            for (dx, dy, r) in super::STARS {
                let star = super::star(dx, dy, r).map(point);
                ensure!(
                    Polygon(dc, star.as_ptr(), star.len() as i32) != 0,
                    "Cannot draw sparkle"
                );
            }
        }
        Ok(())
    }

    fn paint(&self, target: POINT, width: i32, caption: &[u16], pulse: Option<f64>) -> Result<()> {
        let px = |v: i32| (f64::from(v) * self.scale).round() as i32;
        let center = target.x - self.size.cx / 2;
        let left = if pulse.is_some() {
            center.clamp(0, (width - self.size.cx).max(0))
        } else {
            center
        };
        let x = target.x - left;
        let y = self.size.cy / 2;
        let top = target.y - y;
        let area = RECT {
            left: 0,
            top: 0,
            right: self.size.cx,
            bottom: self.size.cy,
        };
        let dc = self.dc;
        // SAFETY: all GDI handles live through this method, local geometry and
        // UTF-16 buffers are read synchronously. DT_MODIFYSTRING is absent.
        unsafe {
            ensure!(FillRect(dc, &area, self.clear) != 0, "Cannot clear overlay");
            if let Some(t) = pulse {
                let r = px((18. + 7. * (t * 7.5).sin()).round() as i32);
                SelectObject(dc, self.ring);
                SelectObject(dc, GetStockObject(NULL_BRUSH));
                Ellipse(dc, x - r, y - r, x + r, y + r);
                let ch = px(if self.click { 27 } else { 36 });
                let cw = (px(if self.click { 24 } else { 38 }) + px(8) * caption.len() as i32)
                    .min(self.size.cx - px(20))
                    .min(width - px(10));
                let l = (target.x - cw / 2).clamp(0, width - cw) - left;
                let l = l.clamp(0, self.size.cx - cw);
                let b = if target.y < px(86) {
                    y + px(40)
                } else {
                    y - px(40) - ch
                };
                SelectObject(dc, self.edge);
                SelectObject(dc, self.navy);
                RoundRect(dc, l, b, l + cw, b + ch, ch, ch);
                let mut rect = RECT {
                    left: l + px(11),
                    top: b,
                    right: l + cw - px(11),
                    bottom: b + ch,
                };
                DrawTextW(
                    dc,
                    caption.as_ptr(),
                    caption.len() as i32,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            self.pointer(x, y)?;
            let dst = POINT { x: left, y: top };
            ensure!(
                UpdateLayeredWindow(
                    self.window,
                    null_mut(),
                    &dst,
                    &self.size,
                    dc,
                    &POINT::default(),
                    CLEAR,
                    null(),
                    ULW_COLORKEY
                ) != 0,
                "Cannot present overlay"
            );
        }
        Ok(())
    }
}

pub(crate) fn present(mark: Mark) -> Result<()> {
    let (screen, scale) = display();
    let surface = Surface::new(screen, scale, None, mark.click)?;
    let (width, height) = (screen.cx, screen.cy);
    ensure!(
        width >= 320
            && height >= 240
            && (0..width).contains(&mark.x)
            && (0..height).contains(&mark.y),
        "Target outside primary display"
    );
    let mut caption: Vec<u16> = mark.caption.encode_utf16().collect();
    caption.truncate(220);
    let motion = mark.motion(width, height, scale);
    mark.verify_position()?;
    let start = Instant::now();
    let mut visible = false;
    let mut acknowledged = false;
    loop {
        // SAFETY: messages belong to this helper's own thread. No borrowed
        // pointer escapes dispatch. No GPUI window runs on this thread.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                ensure!(msg.message != WM_QUIT, "Overlay closed");
                DispatchMessageW(&msg);
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        let fade = (elapsed - motion.duration - mark.dwell()) / super::FADE;
        if acknowledged && fade > 0. {
            if fade >= 1. {
                return Ok(());
            }
            // SAFETY: setting alpha on our layered popup is the last step.
            // Never call UpdateLayeredWindow again after setting attributes.
            unsafe {
                ensure!(
                    SetLayeredWindowAttributes(
                        surface.window,
                        CLEAR,
                        ((1. - fade) * 255.) as u8,
                        LWA_ALPHA | LWA_COLORKEY
                    ) != 0,
                    "Cannot fade pointer"
                );
            }
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }
        let (x, y) = motion.point(elapsed);
        let point = POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        let pulse = (elapsed >= motion.duration).then_some(elapsed - motion.duration);
        surface.paint(point, width, &caption, pulse)?;
        if !visible {
            // SAFETY: surface owns this popup and has already excluded it from capture.
            unsafe {
                ShowWindow(surface.window, SW_SHOWNOACTIVATE);
            }
            visible = true;
        }
        if pulse.is_some() && !acknowledged {
            arrived()?;
            acknowledged = true;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

pub(crate) fn draw(drawing: Visual, mut link: Link) -> Result<()> {
    let (screen, scale) = display();
    let scene = drawing.layout(screen.cx, screen.cy, scale)?;
    let surface = Surface::new(screen, scale, Some(&scene), false)?;
    let dest = POINT::default();
    let dc = surface.dc;
    let px = |v: i32| (f64::from(v) * surface.scale).round() as i32;
    let bgr = |[r, g, b]: [u8; 3]| {
        let c = u32::from_le_bytes([r, g, b, 0]);
        // Keep user colors distinct from the transparent color key.
        if c == CLEAR { c - 1 } else { c }
    };
    // SAFETY: the dedicated helper owns the non-activating, transparent window
    // and the GDI handles. All point and UTF-16 buffers live through each call.
    unsafe {
        let area = RECT {
            left: 0,
            top: 0,
            right: surface.size.cx,
            bottom: surface.size.cy,
        };
        ensure!(
            FillRect(dc, &area, surface.clear) != 0,
            "Cannot clear overlay"
        );
        for pen in [surface.outline, surface.ring] {
            SelectObject(dc, pen);
            for stroke in &scene.strokes {
                let points: Vec<_> = stroke.iter().map(|&[x, y]| POINT { x, y }).collect();
                ensure!(
                    Polyline(dc, points.as_ptr(), points.len() as i32) != 0,
                    "Cannot draw overlay"
                );
            }
        }
        if let Some([x, y]) = scene.pointer {
            surface.pointer(x, y)?;
        }
        let [x, y, w, h] = scene.label;
        if let Some(background) = scene.background {
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SetDCBrushColor(dc, bgr(background));
            RoundRect(dc, x, y, x + w, y + h, px(24), px(24));
        }
        for (i, line) in scene.lines.iter().enumerate() {
            let line: Vec<_> = line.encode_utf16().collect();
            let count = line.len() as i32;
            let top = y + scene.padding + scene.line_height * i as i32;
            let draw = |dx, dy| {
                let mut text = RECT {
                    left: x + scene.padding + dx,
                    top: top + dy,
                    right: x + w - scene.padding + dx,
                    bottom: top + scene.line_height + dy,
                };
                let align = if scene.background.is_some() {
                    DT_CENTER | DT_END_ELLIPSIS
                } else {
                    DT_LEFT
                };
                DrawTextW(
                    dc,
                    line.as_ptr(),
                    count,
                    &mut text,
                    align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                ) != 0
            };
            if scene.background.is_none() {
                let mut extent = SIZE::default();
                ensure!(
                    GetTextExtentPoint32W(dc, line.as_ptr(), count, &mut extent) != 0
                        && extent.cx <= w
                        && extent.cy <= scene.line_height,
                    "Cannot fit answer text"
                );
                SetTextColor(dc, bgr(super::INK));
                for dy in -px(1)..=px(1) {
                    for dx in -px(1)..=px(1) {
                        draw(dx, dy);
                    }
                }
            }
            SetTextColor(dc, bgr(scene.text));
            ensure!(draw(0, 0), "Cannot draw text");
        }
        ensure!(
            UpdateLayeredWindow(
                surface.window,
                null_mut(),
                &dest,
                &surface.size,
                dc,
                &dest,
                CLEAR,
                null(),
                ULW_COLORKEY
            ) != 0,
            "Cannot present overlay"
        );
        link.verify_position()?;
        ShowWindow(surface.window, SW_SHOWNOACTIVATE);
        arrived()?;
        while link.alive() {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                ensure!(msg.message != WM_QUIT, "Overlay closed");
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(35));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_passive_popup() {
        for style in [
            WS_EX_LAYERED,
            WS_EX_TOOLWINDOW,
            WS_EX_NOACTIVATE,
            WS_EX_TRANSPARENT,
            WS_EX_TOPMOST,
        ] {
            assert_eq!(STYLES & style, style);
        }
    }
}
