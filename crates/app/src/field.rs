//! Single-line text editing for tasks and API keys. Uses GPUI's entity input
//! pattern (see gpui 0.3.0 examples/input.rs, copyright 2022–2025 Zed
//! Industries, Inc., Apache-2.0, https://www.apache.org/licenses/LICENSE-2.0).
//! The canvas, scrolling, secret handling and anchor/caret model are local.
use crate::ui::{M, Theme, chord, word};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ShapedLine, Task, TextAlign, TextRun, UTF16Selection, Window, actions, canvas,
    div, fill, point, prelude::*, px, size,
};
use std::{ops::Range, time::Duration};
use unicode_segmentation::UnicodeSegmentation;

actions!(
    skyhand_field,
    [
        Erase,
        EraseWord,
        EraseLine,
        Remove,
        Previous,
        Next,
        PreviousWord,
        NextWord,
        ExtendLeft,
        ExtendRight,
        ExtendWordLeft,
        ExtendWordRight,
        ExtendStart,
        ExtendEnd,
        All,
        Start,
        End,
        Insert,
        CopyText,
        CutText,
        Undo,
        Redo
    ]
);

pub fn bind(cx: &mut App) {
    let context = Some("SkyhandField");
    cx.bind_keys([
        KeyBinding::new("backspace", Erase, context),
        KeyBinding::new("delete", Remove, context),
        KeyBinding::new("left", Previous, context),
        KeyBinding::new("right", Next, context),
        KeyBinding::new("shift-left", ExtendLeft, context),
        KeyBinding::new("shift-right", ExtendRight, context),
        KeyBinding::new("home", Start, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", ExtendStart, context),
        KeyBinding::new("shift-end", ExtendEnd, context),
        KeyBinding::new(chord!("z"), Undo, context),
        KeyBinding::new(chord!("shift-z"), Redo, context),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-left", Start, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("up", Start, context),
            KeyBinding::new("down", End, context),
            KeyBinding::new("cmd-shift-left", ExtendStart, context),
            KeyBinding::new("cmd-shift-right", ExtendEnd, context),
            KeyBinding::new("cmd-backspace", EraseLine, context),
        ]);
    } else {
        cx.bind_keys([KeyBinding::new("ctrl-y", Redo, context)]);
    }
    cx.bind_keys([
        KeyBinding::new(word!("left"), PreviousWord, context),
        KeyBinding::new(word!("right"), NextWord, context),
        KeyBinding::new(word!("shift-left"), ExtendWordLeft, context),
        KeyBinding::new(word!("shift-right"), ExtendWordRight, context),
        KeyBinding::new(word!("backspace"), EraseWord, context),
        KeyBinding::new(chord!("a"), All, context),
        KeyBinding::new(chord!("c"), CopyText, context),
        KeyBinding::new(chord!("v"), Insert, context),
        KeyBinding::new(chord!("x"), CutText, context),
    ]);
}

pub struct Field {
    focus: FocusHandle,
    text: String,
    placeholder: String,
    size: f32,
    secret: bool,
    // Internal indices are byte offsets. Native text services use UTF-16.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    dragging: bool,
    scroll: Pixels,
    layout: Option<(ShapedLine, Point<Pixels>)>,
    /// Earlier texts with their caret. Secrets are never kept here.
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// The last edit typed one character, so the next one extends it.
    typing: bool,
    lit: bool,
    touched: bool,
    blink: Option<Task<()>>,
}

/// Height of the text line inside a field.
const LINE: f32 = M.text + 7.;

fn byte(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (index, ch) in text.char_indices() {
        if count >= units {
            return index;
        }
        count += ch.len_utf16();
    }
    text.len()
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n', '\t'], " ")
        .replace(char::is_control, "")
}

impl Field {
    pub fn prompt(cx: &mut Context<Self>) -> Self {
        let mut field = Self::new("What would you like me to do?", false, cx);
        field.size = 16.;
        field
    }
    pub fn new(placeholder: &str, secret: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.into(),
            size: M.text,
            secret,
            anchor: 0,
            caret: 0,
            marked: None,
            dragging: false,
            scroll: px(0.),
            layout: None,
            undo: vec![],
            redo: vec![],
            typing: false,
            lit: true,
            touched: false,
            blink: None,
        }
    }
    pub fn value(&self) -> String {
        self.text.clone()
    }
    pub fn set(&mut self, text: String, cx: &mut Context<Self>) {
        self.text = single_line(&text);
        self.anchor = self.text.len();
        self.caret = self.anchor;
        self.marked = None;
        self.layout = None;
        self.scroll = px(0.);
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        cx.notify();
    }
    fn shown(&self, s: &str) -> String {
        if self.secret {
            "•".repeat(s.encode_utf16().count())
        } else {
            s.to_owned()
        }
    }
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    fn utf16(&self, index: usize) -> usize {
        self.text[..index].encode_utf16().count()
    }
    fn native(&self, r: Range<usize>) -> Range<usize> {
        self.utf16(r.start)..self.utf16(r.end)
    }
    fn bytes(&self, r: Range<usize>) -> Range<usize> {
        byte(&self.text, r.start)..byte(&self.text, r.end.max(r.start))
    }
    fn shown_index(&self, index: usize) -> usize {
        if self.secret {
            self.utf16(index) * '•'.len_utf8()
        } else {
            index
        }
    }
    fn hit(&self, p: Point<Pixels>) -> usize {
        let Some((line, origin)) = &self.layout else {
            return self.caret;
        };
        let index = line.closest_index_for_x(p.x - origin.x);
        if self.secret {
            byte(&self.text, index / '•'.len_utf8())
        } else {
            self.text.floor_char_boundary(index.min(self.text.len()))
        }
    }
    fn move_to(&mut self, index: usize, extend: bool, w: &Window, cx: &mut Context<Self>) {
        self.caret = index;
        if !extend {
            self.anchor = index;
        }
        self.typing = false;
        self.wake();
        w.notify_text_selection_changed(&self.focus);
        cx.notify()
    }
    fn neighbor(&self, forward: bool) -> usize {
        let mut stops = self.text.grapheme_indices(true).map(|(i, _)| i);
        if forward {
            stops.find(|i| *i > self.caret).unwrap_or(self.text.len())
        } else {
            stops.rfind(|i| *i < self.caret).unwrap_or(0)
        }
    }
    fn step(&mut self, forward: bool, extend: bool, w: &Window, cx: &mut Context<Self>) {
        let selection = self.selection();
        let target = if extend || selection.is_empty() {
            self.neighbor(forward)
        } else if forward {
            selection.end
        } else {
            selection.start
        };
        self.move_to(target, extend, w, cx)
    }
    /// The start of the word before the caret, or the end of the one after it.
    /// Word positions inside a secret would reveal its structure.
    fn word(&self, forward: bool) -> usize {
        if self.secret {
            return if forward { self.text.len() } else { 0 };
        }
        let mut words = self.text.unicode_word_indices();
        if forward {
            words
                .map(|(i, w)| i + w.len())
                .find(|end| *end > self.caret)
                .unwrap_or(self.text.len())
        } else {
            words.rfind(|(i, _)| *i < self.caret).map_or(0, |(i, _)| i)
        }
    }
    fn erase_to(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.anchor == self.caret {
            self.anchor = index;
        }
        self.replace_text_in_range(None, "", w, cx);
    }
    /// Keep the caret visible while it moves, then resume blinking.
    fn wake(&mut self) {
        self.lit = true;
        self.touched = true;
    }
    fn beat(&mut self, focused: bool, cx: &mut Context<Self>) {
        if !focused {
            self.blink = None;
            self.lit = true;
        } else if self.blink.is_none() {
            self.blink = Some(cx.spawn(async move |field, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(530))
                        .await;
                    let next = field.update(cx, |f, cx| {
                        f.lit = std::mem::take(&mut f.touched) || !f.lit;
                        cx.notify();
                    });
                    if next.is_err() {
                        break;
                    }
                }
            }));
        }
    }
    fn restore(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some((text, caret)) = from.pop() else {
            return;
        };
        to.push((std::mem::replace(&mut self.text, text), self.caret));
        self.marked = None;
        self.layout = None;
        self.move_to(caret, false, w, cx);
        w.notify_text_input_changed(&self.focus);
    }
    fn erase(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.anchor == self.caret {
            self.anchor = self.neighbor(forward);
        }
        self.replace_text_in_range(None, "", w, cx);
    }
    fn copy_selection(&self, cx: &mut Context<Self>) {
        if !self.secret && self.anchor != self.caret {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text[self.selection()].to_owned(),
            ));
        }
    }
    fn edit(&mut self, r: Option<Range<usize>>, s: &str) -> Range<usize> {
        let range = r
            .map(|range| self.bytes(range))
            .or(self.marked.take())
            .unwrap_or_else(|| self.selection());
        let insert = single_line(s);
        let typing = range.is_empty() && insert.graphemes(true).count() == 1;
        if !self.secret && !(typing && self.typing) {
            self.undo.push((self.text.clone(), self.caret));
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.typing = typing;
        self.wake();
        self.text.replace_range(range.clone(), &insert);
        self.caret = range.start + insert.len();
        self.anchor = self.caret;
        self.layout = None;
        range.start..self.caret
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Field {
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> gpui::TextInputConfiguration {
        gpui::TextInputConfiguration {
            autocorrect: !self.secret,
            suggestions: !self.secret,
            ..Default::default()
        }
    }
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.bytes(r);
        *actual = Some(self.native(range.clone()));
        Some(self.shown(&self.text[range]))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.native(self.selection()),
            reversed: self.anchor > self.caret,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let range = self.bytes(r);
        self.anchor = range.start;
        self.move_to(range.end, true, w, cx)
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16(self.text.len()))
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.native(r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify()
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Some systems send Enter as text once its key press is handled.
        if matches!(s, "\n" | "\r" | "\r\n") {
            return;
        }
        self.edit(r, s);
        w.notify_text_input_changed(&self.focus);
        cx.notify()
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.edit(r, s);
        if let Some(selection) = selected {
            let part = &self.text[inserted.clone()];
            self.anchor = inserted.start + byte(part, selection.start);
            self.caret = inserted.start + byte(part, selection.end);
        }
        self.marked = (!inserted.is_empty()).then_some(inserted);
        w.notify_text_input_changed(&self.focus);
        cx.notify()
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.layout.as_ref()?;
        let r = self.bytes(r);
        let x = |i| origin.x + line.x_for_index(self.shown_index(i));
        Some(Bounds::from_corners(
            point(x(r.start), b.top()),
            point(x(r.end), b.bottom()),
        ))
    }
    fn selection_bounds_for_range(
        &mut self,
        r: Range<usize>,
        b: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r, b, w, cx).into_iter().collect()
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.utf16(self.hit(p)))
    }
}

impl Field {
    fn paint(&mut self, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let t = Theme::get(cx);
        let empty = self.text.is_empty();
        let text = if empty {
            self.placeholder.clone()
        } else {
            self.shown(&self.text)
        };
        let run = TextRun {
            len: text.len(),
            font: w.text_style().font(),
            color: if empty { t.muted } else { t.ink }.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = w
            .text_system()
            .shape_line(text.into(), px(self.size), &[run], None);
        let caret = line.x_for_index(self.shown_index(self.caret));
        let width = (b.size.width - px(2.)).max(px(0.));
        self.scroll = self
            .scroll
            .max(caret - width)
            .min(caret)
            .min((line.width - width).max(px(0.)));
        let origin = point(b.left() - self.scroll, b.top());
        let highlight = |r: Range<usize>, top: Pixels, height: Pixels| {
            let x1 = line.x_for_index(self.shown_index(r.start));
            let x2 = line.x_for_index(self.shown_index(r.end));
            Bounds::new(
                point(origin.x + x1.min(x2), b.top() + top),
                size(x1.max(x2) - x1.min(x2), height),
            )
        };
        if self.focus.is_focused(w) {
            if self.caret != self.anchor {
                let color = if t.active {
                    t.accent.opacity(0.35)
                } else {
                    t.fill
                };
                w.paint_quad(fill(
                    highlight(self.selection(), px(1.), b.size.height - px(2.)),
                    color,
                ));
            } else if self.lit && t.active {
                let color = if cfg!(target_os = "macos") {
                    t.accent
                } else {
                    t.ink
                };
                w.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + caret, b.top() + px(2.)),
                        size(px(1.5), b.size.height - px(4.)),
                    ),
                    color,
                ));
            }
            if let Some(range) = &self.marked {
                w.paint_quad(fill(
                    highlight(range.clone(), b.size.height - px(2.), px(1.)),
                    t.ink,
                ));
            }
        }
        let _ = line.paint(origin, b.size.height, TextAlign::Left, None, w, cx);
        self.layout = Some((line, origin));
    }
    fn released(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window) && Theme::get(cx).active;
        self.beat(focused, cx);
        let handle = self.focus.clone();
        let field = cx.entity();
        div()
            .key_context("SkyhandField")
            .track_focus(&self.focus)
            .w_full()
            .min_w_0()
            .h(px(LINE))
            .line_height(px(LINE))
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|f, _: &Erase, w, cx| f.erase(false, w, cx)))
            .on_action(cx.listener(|f, _: &Remove, w, cx| f.erase(true, w, cx)))
            .on_action(cx.listener(|f, _: &Previous, w, cx| f.step(false, false, w, cx)))
            .on_action(cx.listener(|f, _: &Next, w, cx| f.step(true, false, w, cx)))
            .on_action(cx.listener(|f, _: &ExtendLeft, w, cx| f.step(false, true, w, cx)))
            .on_action(cx.listener(|f, _: &ExtendRight, w, cx| f.step(true, true, w, cx)))
            .on_action(
                cx.listener(|f, _: &PreviousWord, w, cx| f.move_to(f.word(false), false, w, cx)),
            )
            .on_action(cx.listener(|f, _: &NextWord, w, cx| f.move_to(f.word(true), false, w, cx)))
            .on_action(
                cx.listener(|f, _: &ExtendWordLeft, w, cx| f.move_to(f.word(false), true, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &ExtendWordRight, w, cx| f.move_to(f.word(true), true, w, cx)),
            )
            .on_action(cx.listener(|f, _: &ExtendStart, w, cx| f.move_to(0, true, w, cx)))
            .on_action(cx.listener(|f, _: &ExtendEnd, w, cx| f.move_to(f.text.len(), true, w, cx)))
            .on_action(cx.listener(|f, _: &EraseWord, w, cx| f.erase_to(f.word(false), w, cx)))
            .on_action(cx.listener(|f, _: &EraseLine, w, cx| f.erase_to(0, w, cx)))
            .on_action(cx.listener(|f, _: &Undo, w, cx| f.restore(true, w, cx)))
            .on_action(cx.listener(|f, _: &Redo, w, cx| f.restore(false, w, cx)))
            .on_action(cx.listener(|f, _: &All, w, cx| {
                f.anchor = 0;
                f.move_to(f.text.len(), true, w, cx)
            }))
            .on_action(cx.listener(|f, _: &Start, w, cx| f.move_to(0, false, w, cx)))
            .on_action(cx.listener(|f, _: &End, w, cx| f.move_to(f.text.len(), false, w, cx)))
            .on_action(cx.listener(|f, _: &CopyText, _, cx| f.copy_selection(cx)))
            .on_action(cx.listener(|f, _: &CutText, w, cx| {
                if !f.secret && f.caret != f.anchor {
                    f.copy_selection(cx);
                    f.erase(false, w, cx);
                }
            }))
            .on_action(cx.listener(|f, _: &Insert, w, cx| {
                if let Some(item) = cx.read_from_clipboard() {
                    f.paste(item, w, cx)
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|f, event: &MouseDownEvent, w, cx| {
                    w.focus(&f.focus, cx);
                    w.request_virtual_keyboard();
                    f.dragging = true;
                    cx.stop_propagation();
                    if event.click_count == 2 {
                        f.caret = f.hit(event.position);
                        // Step past the click so that its own word is found.
                        let end = f.word(true);
                        f.caret = end;
                        f.anchor = f.word(false);
                        f.move_to(end, true, w, cx)
                    } else if event.click_count > 2 {
                        f.anchor = 0;
                        f.move_to(f.text.len(), true, w, cx)
                    } else {
                        f.move_to(f.hit(event.position), event.modifiers.shift, w, cx)
                    }
                }),
            )
            .on_mouse_move(cx.listener(|f, event: &MouseMoveEvent, w, cx| {
                if f.dragging {
                    f.move_to(f.hit(event.position), true, w, cx)
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::released))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::released))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), w, cx| {
                        w.handle_input(
                            &handle,
                            ElementInputHandler::new(bounds, field.clone()),
                            cx,
                        );
                        field.update(cx, |f, cx| f.paint(bounds, w, cx));
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn native_input_keeps_graphemes_and_line_boundaries(cx: &mut TestAppContext) {
        let view = cx.add_window(|_, cx| Field::new("Task", false, cx));
        view.update(cx, |f, w, cx| {
            f.set("A👩‍🔬B".into(), cx);
            f.step(false, false, w, cx);
            f.erase(false, w, cx);
            assert_eq!(f.value(), "AB");
            f.paste(ClipboardItem::new_string("X\nY".into()), w, cx);
            assert_eq!(f.value(), "AX YB");
            f.replace_and_mark_text_in_range(Some(1..4), "Æ🙂", Some(1..3), w, cx);
            assert_eq!(f.selected_text_range(false, w, cx).unwrap().range, 2..4);
        })
        .unwrap();
    }
    #[gpui::test]
    fn native_queries_only_see_masked_secrets(cx: &mut TestAppContext) {
        let view = cx.add_window(|_, cx| Field::new("Key", true, cx));
        view.update(cx, |f, w, cx| {
            f.set("test🔑".into(), cx);
            assert_eq!(f.text_for_range(0..99, &mut None, w, cx).unwrap(), "••••••");
            assert_eq!(f.value(), "test🔑");
        })
        .unwrap();
    }
    #[gpui::test]
    fn shortcuts_replace_selection_after_typing(cx: &mut TestAppContext) {
        cx.update(bind);
        let (field, cx) = cx.add_window_view(|_, cx| Field::new("Task", false, cx));
        field.update_in(cx, |f, w, cx| {
            w.focus(&f.focus, cx);
            cx.write_to_clipboard(ClipboardItem::new_string("sample".into()));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a b c shift-left");
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        field.update(cx, |f, _| assert_eq!(f.value(), "absample"));
    }
    #[gpui::test]
    fn undo_restores_whole_words_and_never_keeps_secrets(cx: &mut TestAppContext) {
        cx.update(bind);
        for secret in [false, true] {
            let (field, cx) = cx.add_window_view(|_, cx| Field::new("Task", secret, cx));
            field.update_in(cx, |f, w, cx| w.focus(&f.focus, cx));
            cx.run_until_parked();
            cx.simulate_keystrokes("o n e space t w o");
            let word = if cfg!(target_os = "macos") {
                "alt"
            } else {
                "ctrl"
            };
            cx.simulate_keystrokes(&format!("{word}-backspace"));
            field.update(cx, |f, _| {
                assert_eq!(f.value(), if secret { "" } else { "one " });
                assert!(!secret || f.undo.is_empty());
            });
            cx.simulate_keystrokes("secondary-z");
            field.update(cx, |f, _| {
                assert_eq!(f.value(), if secret { "" } else { "one two" })
            });
            if !secret {
                cx.simulate_keystrokes("secondary-z");
                field.update(cx, |f, _| assert_eq!(f.value(), ""));
                cx.simulate_keystrokes("secondary-shift-z");
                field.update(cx, |f, _| assert_eq!(f.value(), "one two"));
            }
        }
    }
}
