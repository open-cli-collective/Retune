//! One line of text to type in, also with accents and other input methods.
use crate::{
    art,
    menus::{Copy, Cut, Paste, SelectAll},
    player::{place, Area, SCALE},
};
use gpui::{
    canvas, fill, point, prelude::*, px, rgb, size, App, Bounds, ClipboardItem, Context,
    ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, Render, ShapedLine, SharedString, TextRun,
    UTF16Selection, UnderlineStyle, Window,
};
use std::ops::Range;

pub enum FieldEvent {
    Changed,
    /// The return key. It may only do what a button next to the field does.
    Return,
}

pub struct Field {
    focus: FocusHandle,
    text: String,
    /// In bytes. Empty at the caret when nothing is selected.
    selected: Range<usize>,
    /// What an input method is still working on.
    marked: Option<Range<usize>>,
    color: u32,
    drawn: Option<(ShapedLine, Bounds<Pixels>, Pixels)>,
}

impl EventEmitter<FieldEvent> for Field {}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Field {
    pub fn new(text: String, color: u32, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            selected: text.len()..text.len(),
            text,
            marked: None,
            color,
            drawn: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = one_line(text);
        self.selected = self.text.len()..self.text.len();
        self.marked = None;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace(self.selected.clone(), &text, cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            let text = self.text[self.selected.clone()].to_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        self.copy(cx);
        self.replace(self.selected.clone(), "", cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        cx.notify();
    }

    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let text = one_line(text);
        self.text.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.selected = end..end;
        self.marked = None;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn before(&self, at: usize) -> usize {
        let last = self.text[..at].chars().next_back();
        at - last.map_or(0, char::len_utf8)
    }

    fn after(&self, at: usize) -> usize {
        at + self.text[at..].chars().next().map_or(0, char::len_utf8)
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // An input method uses these keys itself.
        if self.marked.is_some() {
            return;
        }
        let Range { start, end } = self.selected.clone();
        let caret = |at| Some(at..at);
        let mut next = None;
        let command = event.keystroke.modifiers.secondary(cx);
        match event.keystroke.key.as_str() {
            // For a menu.
            _ if command => return,
            "backspace" if start == end => self.replace(self.before(start)..end, "", cx),
            "delete" if start == end => self.replace(start..self.after(end), "", cx),
            "backspace" | "delete" => self.replace(start..end, "", cx),
            "left" if start == end => next = caret(self.before(start)),
            "left" => next = caret(start),
            "right" if start == end => next = caret(self.after(end)),
            "right" => next = caret(end),
            "enter" => cx.emit(FieldEvent::Return),
            // Everything else is text, or not for a field.
            _ => return,
        }
        if let Some(next) = next {
            self.selected = next;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let at = self.at(event.position).unwrap_or(self.text.len());
        self.selected = if event.click_count > 1 {
            0..self.text.len()
        } else {
            at..at
        };
        cx.notify();
    }

    fn at(&self, to: Point<Pixels>) -> Option<usize> {
        let (line, bounds, shift) = self.drawn.as_ref()?;
        let at = line.closest_index_for_x(to.x - bounds.left() + *shift);
        self.text.is_char_boundary(at).then_some(at)
    }

    fn bytes(&self, units: usize) -> usize {
        let mut seen = 0;
        for (at, letter) in self.text.char_indices() {
            if seen >= units {
                return at;
            }
            seen += letter.len_utf16();
        }
        self.text.len()
    }

    fn units(&self, bytes: usize) -> usize {
        self.text[..bytes].encode_utf16().count()
    }

    fn unit_range(&self, range: &Range<usize>) -> Range<usize> {
        self.bytes(range.start)..self.bytes(range.end)
    }

    fn in_units(&self, range: &Range<usize>) -> Range<usize> {
        self.units(range.start)..self.units(range.end)
    }

    /// What the system wants to replace. By default its own unfinished text.
    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|range| self.unit_range(&range))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone())
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.unit_range(&range);
        *adjusted = Some(self.in_units(&range));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.in_units(&self.selected),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.in_units(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.target(range), text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.target(range);
        let start = target.start;
        self.replace(target, text, cx);
        let end = self.selected.end;
        self.marked = (end > start).then_some(start..end);
        if let Some(selected) = selected {
            let first = self.units(start);
            self.selected = self.unit_range(&(first + selected.start..first + selected.end));
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.unit_range(&range);
        let (line, _, shift) = self.drawn.as_ref()?;
        let x = |at| bounds.left() + line.x_for_index(at) - *shift;
        Some(Bounds::from_corners(
            point(x(range.start), bounds.top()),
            point(x(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        to: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.at(to).map(|at| self.units(at))
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        let text = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let this = field.read(cx);
                let focus = this.focus.clone();
                let run = |len, underline| TextRun {
                    len,
                    font: window.text_style().font(),
                    color: rgb(this.color).into(),
                    background_color: None,
                    underline,
                    strikethrough: None,
                };
                let marked = this.marked.clone().unwrap_or(0..0);
                let line = UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                };
                let runs = [
                    run(marked.start, None),
                    run(marked.len(), Some(line)),
                    run(this.text.len() - marked.end, None),
                ];
                let runs: Vec<_> = runs.into_iter().filter(|run| run.len > 0).collect();
                let letters = px(6.5 * SCALE);
                let line = window.text_system().shape_line(
                    SharedString::from(this.text.clone()),
                    letters,
                    &runs,
                    None,
                );
                let caret = line.x_for_index(this.selected.end);
                // The caret stays in view.
                let shift = (caret + px(4. * SCALE) - bounds.size.width).max(px(0.));
                let from = line.x_for_index(this.selected.start);
                let mark = |x: Pixels, width: Pixels, color| {
                    let origin = point(bounds.left() + x - shift, bounds.top() + px(2. * SCALE));
                    let height = bounds.size.height - px(4. * SCALE);
                    fill(Bounds::new(origin, size(width, height)), rgb(color))
                };
                if focus.is_focused(window) {
                    window.paint_quad(match caret > from {
                        true => mark(from, caret - from, art::SELECTED),
                        // A block, or a line that hides no letter.
                        false if this.selected.end == this.text.len() => {
                            mark(caret, px(3. * SCALE), this.color)
                        }
                        false => mark(caret, px(0.5 * SCALE), this.color),
                    });
                }
                let start = point(bounds.left() - shift, bounds.top());
                let painted = line.paint(
                    start,
                    bounds.size.height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                debug_assert!(painted.is_ok());
                window.handle_input(&focus, ElementInputHandler::new(bounds, field.clone()), cx);
                field.update(cx, |this, _| this.drawn = Some((line, bounds, shift)));
            },
        )
        .size_full();
        gpui::div()
            .id("field")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Cut, _, cx| this.cut(cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::click))
            .child(art::bevel(false, art::LCD))
            .child(
                gpui::div()
                    .absolute()
                    .inset_0()
                    .px(px(4. * SCALE))
                    .overflow_hidden()
                    .font_family(crate::player::FONT)
                    .child(text),
            )
    }
}

pub fn field(area: Area, field: &gpui::Entity<Field>) -> gpui::Div {
    place(area).child(field.clone())
}
