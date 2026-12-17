//! Drawing on the screen from a terminal program. A tiny floating, click-through
//! layer (macOS Cocoa through the built-in JavaScript automation runtime) shows
//! labels, boxes, lines, the "working" pill and question cards. Texts are passed
//! as arguments, never pasted into the script.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Marks stay up for 7 s, like the original (main.js:664).
pub const MARK_SECONDS: f64 = 7.0;

const SCRIPT: &str = r#"
ObjC.import('Cocoa');
function run(argv) {
  var mode = argv[0], secs = parseFloat(argv[1]);
  var x = parseFloat(argv[2]), y = parseFloat(argv[3]), w = parseFloat(argv[4]), h = parseFloat(argv[5]);
  var text = argv.length > 6 ? argv[6] : '';
  var app = $.NSApplication.sharedApplication;
  app.setActivationPolicy(1);
  app.finishLaunching;
  var sf = $.NSScreen.mainScreen.frame;
  var W = sf.size.width, H = sf.size.height;
  var win = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(sf, 0, 2, false);
  win.setOpaque(false);
  win.setBackgroundColor($.NSColor.clearColor);
  win.setIgnoresMouseEvents(true);
  win.setLevel(25);
  win.setHasShadow(false);
  win.setCollectionBehavior(1 | 16 | 256);
  win.setSharingType(0);
  var root = win.contentView;
  function rgb(r, g, b, a) { return $.NSColor.colorWithSRGBRedGreenBlueAlpha(r / 255, g / 255, b / 255, a); }
  var blue = rgb(37, 99, 235, 1), cyan = rgb(155, 231, 255, 1), navy = rgb(11, 29, 79, 0.95), white = rgb(255, 255, 255, 1);
  function box(left, top, bw, bh, fill, border, bwidth, radius) {
    var b = $.NSBox.alloc.initWithFrame($.NSMakeRect(left, H - top - bh, bw, bh));
    b.setBoxType(4); b.setTitlePosition(0);
    b.setFillColor(fill); b.setBorderColor(border); b.setBorderWidth(bwidth); b.setCornerRadius(radius);
    root.addSubview(b);
    return b;
  }
  function label(str, size, weight, color, maxW) {
    var t = $.NSTextField.wrappingLabelWithString(str);
    t.setFont($.NSFont.systemFontOfSizeWeight(size, weight));
    t.setTextColor(color);
    t.setPreferredMaxLayoutWidth(maxW);
    var s = t.fittingSize;
    return { view: t, w: Math.min(Math.ceil(s.width), maxW), h: Math.ceil(s.height) };
  }
  function place(t, left, top) {
    t.view.setFrame($.NSMakeRect(left, H - top - t.h, t.w, t.h));
    root.addSubview(t.view);
  }
  function pill(str, left, top) {
    if (!str) return;
    var t = label(str, 14, 0.3, white, 420);
    var pw = t.w + 24, ph = t.h + 12;
    left = Math.max(8, Math.min(left, W - pw - 8)); top = Math.max(8, Math.min(top, H - ph - 8));
    box(left, top, pw, ph, blue, cyan, 1, ph / 2);
    place(t, left + 12, top + 6);
  }
  function dot(cx, cy) { box(cx - 6, cy - 6, 12, 12, blue, white, 2, 6); }
  if (mode === 'label') {
    dot(x, y);
    pill(text, x + 12, y - 12);
  } else if (mode === 'box') {
    box(x, y, w, h, rgb(37, 99, 235, 0.12), blue, 3, 8);
    pill(text, x, y - 38);
  } else if (mode === 'line') {
    var dx = w, dy = h, len = Math.max(1, Math.sqrt(dx * dx + dy * dy));
    var cx = x + dx / 2, cy = y + dy / 2;
    var bar = box(cx - len / 2, cy - 2.5, len, 5, blue, blue, 0, 2.5);
    bar.setFrameCenterRotation(-Math.atan2(dy, dx) * 180 / Math.PI);
    dot(x + dx, y + dy);
    pill(text, x + 12, y - 40);
  } else {
    // Question card or working pill, centred near the top of the screen.
    var question = mode === 'question';
    var maxW = question ? 520 : 420;
    var title = label(question ? 'Skyhand asks' : '', 12, 0.4, cyan, maxW);
    var body = label(text, question ? 17 : 14, question ? 0.23 : 0.3, white, maxW);
    var foot = label(question ? 'Answer in your terminal · Esc stops the task' : '', 12, 0, rgb(172, 184, 205, 1), maxW);
    var pad = question ? 20 : 14;
    var cw = Math.max(title.w, body.w, foot.w) + pad * 2;
    var ch = question ? title.h + body.h + foot.h + 16 + pad * 2 : body.h + 16;
    var left = (W - cw) / 2, top = question ? 70 : 34;
    box(left, top, cw, ch, navy, question ? cyan : blue, question ? 1.5 : 1, question ? 16 : ch / 2);
    if (question) {
      place(title, left + pad, top + pad);
      place(body, left + pad, top + pad + title.h + 8);
      place(foot, left + pad, top + pad + title.h + body.h + 16);
    } else {
      place(body, left + pad, top + 8);
    }
  }
  win.orderFrontRegardless;
  $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(secs));
}
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Mark,
    Question,
    Working,
}

static SHOWN: Mutex<Vec<(Layer, Child)>> = Mutex::new(Vec::new());

/// Draw on screen. Coordinates are screen points from the top-left corner.
fn show(layer: Layer, mode: &str, seconds: f64, area: [f64; 4], text: &str) {
    if !cfg!(target_os = "macos") || std::env::var_os("SKYHAND_NO_OVERLAY").is_some() {
        return;
    }
    clear(layer);
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-l", "JavaScript", "-e", SCRIPT, "--", mode, &seconds.to_string()]);
    for v in area {
        cmd.arg(format!("{v:.1}"));
    }
    cmd.arg(text).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(child) = cmd.spawn() {
        if let Ok(mut shown) = SHOWN.lock() {
            shown.push((layer, child));
        }
    }
}

pub fn mark(mode: &str, area: [f64; 4], text: &str) {
    show(Layer::Mark, mode, MARK_SECONDS, area, text);
}

pub fn question(text: &str) {
    show(Layer::Question, "question", 900.0, [0.0; 4], text);
}

pub fn working(text: &str) {
    show(Layer::Working, "working", 1800.0, [0.0; 4], text);
}

pub fn clear(layer: Layer) {
    if let Ok(mut shown) = SHOWN.lock() {
        shown.retain_mut(|(l, child)| {
            if *l == layer {
                let _ = child.kill();
                let _ = child.wait();
                false
            } else {
                true
            }
        });
    }
}

/// Draw one shape for `seconds` and wait, returning the script's error text if it failed.
pub fn check(mode: &str, seconds: f64) -> Result<(), String> {
    let out = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", SCRIPT, "--", mode, &seconds.to_string(), "600", "300", "240", "120", "Skyhand overlay check — can you see this?"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn clear_all() {
    for l in [Layer::Mark, Layer::Question, Layer::Working] {
        clear(l);
    }
}
