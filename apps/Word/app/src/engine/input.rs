//! Keyboard, IME and mouse input on the document canvas.
//!
//! Shortcuts are the shell's (`keymap`); they arrive as commands through `apply`, and
//! the events they consumed are gone before the canvas runs. The canvas handles what is
//! left: text, IME pre-edit/commit, Enter/Backspace/Delete, caret movement, Tab, and the
//! mouse (click counting on press, drags by character/word/paragraph/line, the selection
//! bar, header/footer double-clicks, pictures and their resize handles, links, the
//! context menu, dropped image files).

use aw_edit::{BreakKind, DeleteKind, Move, SelectUnit};
use aw_layout::{Hit, HitScope, LayoutDoc, Rect as LRect};
use aw_model::{Affinity, DocPos, Selection, StoryId};
use eframe::egui::{self, CursorIcon, Event, Id, Key, Modifiers, Pos2, vec2};

use super::canvas::{Geometry, picture_handle_rects};
use super::host::EditorHost;
use super::proofing::Flag;
use crate::command::{AppCommand, PasteMode};
use crate::host::ViewState;

/// Presses farther apart than this (logical points) start a new click sequence.
pub const CLICK_SLOP: f32 = 4.0;

/// Counts presses into single/double/triple clicks (research/editing-behaviours §3.2):
/// on press, within the system double-click time and 4 px of the previous press; capped
/// at 3, the 4th press counts as 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClickCounter {
    last_time: f64,
    last_pos: Pos2,
    count: u8,
}

impl ClickCounter {
    /// Register a press at `time` (seconds) and `pos`; returns 1, 2 or 3.
    pub fn press(&mut self, time: f64, pos: Pos2, interval: f64) -> u8 {
        let near = (pos - self.last_pos).length() <= CLICK_SLOP;
        let quick = self.count > 0 && time - self.last_time <= interval && time >= self.last_time;
        self.count = if near && quick && self.count < 3 {
            self.count + 1
        } else {
            1
        };
        self.last_time = time;
        self.last_pos = pos;
        self.count
    }
}

/// How a mouse drag extends the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragUnit {
    Char,
    Word,
    Paragraph,
    Line,
}

/// A selection drag in progress.
#[derive(Clone, Debug)]
pub struct Drag {
    pub unit: DragUnit,
    pub start: Pos2,
    pub moved: bool,
}

/// A picture resize in progress (corner handles keep the aspect ratio).
#[derive(Clone, Debug)]
pub struct ImageDrag {
    pub page: usize,
    pub pos: DocPos,
    /// 0..8, in `picture_handle_rects` order.
    pub handle: usize,
    pub original: LRect,
    pub preview: LRect,
}

/// What a right-click was on.
#[derive(Clone, Debug)]
pub struct ContextTarget {
    pub pos: Pos2,
    pub flag: Option<(DocPos, Flag)>,
    pub link: Option<aw_model::Hyperlink>,
}

/// The hit-test scope for the current editing mode.
/// The hit-test scope: whatever is under the point; [`effective_hit`] then maps it to
/// the story the current editing mode may enter.
fn scope(_host: &EditorHost) -> HitScope {
    HitScope::Any
}

/// Hit-test a screen point.
fn hit_at(
    host: &EditorHost,
    layout: &LayoutDoc,
    geo: &Geometry,
    p: Pos2,
) -> Option<(usize, Hit, f32, f32)> {
    let (page, x, y) = geo.to_page(p)?;
    let h = layout.hit_test(page, x, y, scope(host))?;
    Some((page, h, x, y))
}

/// Resolve a click to the story it should edit: body text in body mode (a single click in
/// a header area maps to the body), header/footer text in header/footer mode, notes when
/// clicked.
fn effective_hit(
    host: &EditorHost,
    layout: &LayoutDoc,
    page: usize,
    x: f32,
    y: f32,
    hit: Hit,
) -> Hit {
    let cur = host.editor.sel.focus.story;
    match (cur, hit.pos.story) {
        (StoryId::HeaderFooter(_), StoryId::HeaderFooter(_)) => hit,
        (StoryId::HeaderFooter(s), _) => layout
            .hit_test(page, x, y, HitScope::Story(StoryId::HeaderFooter(s)))
            .unwrap_or(hit),
        (_, StoryId::HeaderFooter(_)) => layout.hit_test(page, x, y, HitScope::Body).unwrap_or(hit),
        _ => hit,
    }
}

/// Type text through the editor (AutoCorrect runs on delimiters). With Options >
/// Advanced "Typing replaces selected text" off, the text goes in front of the
/// selection instead of replacing it (Word).
pub fn type_text(host: &mut EditorHost, text: &str) {
    if text.chars().any(|c| !c.is_control() || c == '\t') {
        keep_selection_for_typing(host);
        keep_trailing_space_for_typing(host, text);
    }
    replace_with_typing(host, text);
}

/// Word's "Use smart cut and paste" (Options > Advanced): typing over a selection that
/// ends with the space after a word (what a double-click or Ctrl+Shift+Right selects)
/// replaces the word but keeps one space, so the new word does not run into the next
/// one ("Visit our site today": double-click "site", type "home" -> "Visit our home
/// today"). Text that starts with closing punctuation also keeps the space after it and
/// takes the space before the word, so it closes up to the word in front ("identified
/// several opportunities": double-click "several", type ", many" -> "identified, many
/// opportunities"). Deleting such a selection still takes the space (the editor's smart
/// seam).
fn keep_trailing_space_for_typing(host: &mut EditorHost, text: &str) {
    let ed = &host.editor;
    if !ed.options.smart_cut_paste
        || host.extras.read_only
        || ed.sel.is_caret()
        || ed.sel.cells.is_some()
    {
        return;
    }
    // A space typed over the selection replaces all of it.
    let Some(first) = text.chars().find(|c| !c.is_control()) else {
        return;
    };
    if first.is_whitespace() {
        return;
    }
    let closing = matches!(first, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}');
    let (start, end) = ed.doc.ordered(&ed.sel);
    if start.story != end.story || start.path != end.path || end.offset == 0 {
        return;
    }
    let Some(para) = ed.doc.paragraph_at(&end) else {
        return;
    };
    let Some(selected) = para.text.get(start.offset as usize..end.offset as usize) else {
        return;
    };
    if !selected.ends_with(' ') || selected.trim_end_matches(' ').is_empty() {
        return;
    }
    // Closing punctuation closes up to the word before the selection.
    let before = para.text[..start.offset as usize].chars().next_back();
    let anchor = if closing && before == Some(' ') {
        start.with_offset(start.offset - 1)
    } else {
        start
    };
    let focus = end.with_offset(end.offset - 1);
    host.editor.sel = Selection {
        anchor,
        focus,
        affinity: Affinity::Downstream,
        cells: None,
    };
}

/// With Options > Advanced "Typing replaces selected text" off, typed input (text, a
/// paragraph mark, a tab, a line or page break) goes in front of the selection instead
/// of replacing it (Word).
pub(crate) fn keep_selection_for_typing(host: &mut EditorHost) {
    if !host.cfg.typing_replaces_selection
        && !host.extras.read_only
        && !host.editor.sel.is_caret()
        && host.editor.sel.cells.is_none()
    {
        let (start, _) = host.editor.doc.ordered(&host.editor.sel);
        host.editor.sel = Selection::caret(start);
    }
}

/// Type text over the selection (a spelling suggestion replaces the word).
fn replace_with_typing(host: &mut EditorHost, text: &str) {
    if host.extras.read_only {
        host.say("This document is open for viewing. Switch to Editing to make changes.");
        return;
    }
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    if clean.is_empty() {
        return;
    }
    host.editor.type_text(&clean);
    host.canvas.reveal_caret = true;
    host.canvas.caret_moved();
}

/// The layout for visual caret moves: current when layout runs on the UI thread.
fn layout_now(host: &mut EditorHost) -> std::sync::Arc<LayoutDoc> {
    host.refresh();
    host.layout.current().clone()
}

/// Apply one key press that the keymap did not take. Returns true when handled.
pub fn key(host: &mut EditorHost, key: Key, m: Modifiers) -> bool {
    let ctrl = m.command || m.ctrl;
    let shift = m.shift;
    if m.alt && !ctrl {
        return false;
    }
    let editing = !host.extras.read_only;
    let mv = |host: &mut EditorHost, mv: Move| {
        let layout = layout_now(host);
        host.editor.move_caret(mv, shift, &layout);
    };
    match key {
        Key::ArrowLeft => mv(host, if ctrl { Move::WordLeft } else { Move::Left }),
        Key::ArrowRight => mv(host, if ctrl { Move::WordRight } else { Move::Right }),
        Key::ArrowUp => mv(host, if ctrl { Move::ParagraphUp } else { Move::Up }),
        Key::ArrowDown => mv(
            host,
            if ctrl {
                Move::ParagraphDown
            } else {
                Move::Down
            },
        ),
        Key::Home if ctrl => {
            mv(host, Move::DocStart);
            // Word scrolls to the top of the first page (header area included), not
            // just far enough to show the first line.
            if host.editor.sel.focus.story == StoryId::Body {
                host.canvas.reveal_point = Some((0, 0.0));
            }
        }
        Key::Home => mv(host, Move::LineStart),
        Key::End => mv(host, if ctrl { Move::DocEnd } else { Move::LineEnd }),
        Key::PageUp | Key::PageDown if ctrl => {
            let layout = layout_now(host);
            let sel = &host.editor.sel;
            let page = layout.caret(&sel.focus, sel.affinity).map_or(0, |c| c.page);
            let target = if key == Key::PageUp {
                page.checked_sub(1)
            } else {
                (page + 1 < layout.pages.len()).then_some(page + 1)
            };
            if let Some(t) = target
                && let Some(l) = layout.pages[t]
                    .lines
                    .iter()
                    .find(|l| l.story == sel.focus.story)
            {
                let pos = DocPos::new(l.story, l.path.clone(), l.start);
                host.editor.set_caret(pos, Affinity::Downstream, shift);
                host.canvas.reveal_point = Some((t, 0.0));
            }
        }
        Key::PageUp => mv(host, Move::PageUp),
        Key::PageDown => mv(host, Move::PageDown),
        Key::Enter if editing && !ctrl && !shift => {
            keep_selection_for_typing(host);
            host.editor.insert_break(BreakKind::Paragraph);
        }
        Key::Backspace if editing => host.editor.delete(if ctrl {
            DeleteKind::WordBackward
        } else {
            DeleteKind::Backward
        }),
        Key::Delete if editing && !shift => host.editor.delete(if ctrl {
            DeleteKind::WordForward
        } else {
            DeleteKind::Forward
        }),
        Key::Tab if editing && !ctrl => {
            // Tab on a selection of several paragraphs indents them (or changes their
            // list level): only a selection within one paragraph is typed over.
            let sel = &host.editor.sel;
            if sel.anchor.story == sel.focus.story && sel.anchor.path == sel.focus.path {
                keep_selection_for_typing(host);
            }
            host.editor.tab(shift);
        }
        Key::Enter | Key::Backspace | Key::Delete | Key::Tab => {
            host.say("This document is open for viewing. Switch to Editing to make changes.");
        }
        _ => return false,
    }
    host.canvas.reveal_caret = true;
    host.canvas.caret_moved();
    true
}

/// Keyboard and IME events for the focused canvas.
pub fn keyboard(host: &mut EditorHost, events: &[Event]) {
    for ev in events {
        match ev {
            Event::Text(t) => {
                if host.canvas.preedit.is_none() {
                    type_text(host, t);
                }
            }
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                host.canvas.preedit = (!text.is_empty()).then(|| text.clone());
            }
            Event::Ime(egui::ImeEvent::Commit(t)) => {
                host.canvas.preedit = None;
                type_text(host, t);
            }
            Event::Key {
                key: k,
                pressed: true,
                modifiers,
                ..
            } if host.canvas.preedit.is_none() => {
                key(host, *k, *modifiers);
            }
            _ => {}
        }
    }
}

/// Everything the canvas does with input this frame.
pub fn handle(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    geo: &Geometry,
    view: &ViewState,
) {
    let ctx = ui.ctx().clone();
    let id = resp.id;
    host.canvas.focus_id = id;
    // Also behind any egui modal the shell doesn't report (the canvas could never keep
    // focus there, and asking for it every frame keeps the window repainting).
    // (egui reports last frame's modal layer: right after the shell's dialog closed
    // that is stale, and the keys typed meanwhile are the document's.)
    let behind_modal =
        !view.modal_just_closed && !ctx.memory(|m| m.allows_interaction(ui.layer_id()));
    // An open drop-down (a ribbon menu, the right-click menu, a combo box) has the
    // keyboard too: letters, arrows and Enter are the menu's, never the text behind it.
    let menu_open = egui::Popup::is_any_open(&ctx);
    if view.modal || behind_modal || menu_open {
        // A modal dialog owns the keyboard (Word): give focus up so the dialog's fields
        // can take it, and read no keys behind the backdrop. Not re-requesting focus here
        // every frame also keeps egui from restarting IME and repainting non-stop.
        ctx.memory_mut(|m| m.surrender_focus(id));
        pointer(host, ui, resp, geo, view);
        return;
    }
    // Focus: the document has the keyboard at startup and gets it back after ribbon
    // clicks (which leave nothing focused), but not from dialogs and windows.
    let focused_now = ctx.memory(|m| m.focused());
    if focused_now.is_none() {
        let from_window = host.canvas.last_press_order == Some(egui::Order::Middle);
        if !host.canvas.focused_once || !from_window {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        host.canvas.focused_once = true;
    }
    // Keys go to the document only when it already had the keyboard as this frame
    // began. A single-line field (font name, size, indent, search) gives focus up on the
    // Enter that commits it, and the document takes focus back in that same frame: that
    // Enter belongs to the field, not to the text behind it.
    if resp.has_focus() && keys_are_for_canvas(&ctx, id, view.focus_at_start) {
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        let events = ctx.input(|i| i.events.clone());
        keyboard(host, &events);
    }
    pointer(host, ui, resp, geo, view);
    dropped_files(host, &ctx, geo);
}

/// Whether this frame's key events are the canvas's: it has focus now, and when the
/// frame began it had the keyboard or nothing had (after a dialog or menu closed, or a
/// ribbon click). Focus taken back mid-frame from a text field that gave it up on this
/// frame's Enter does not count: that Enter was the field's.
pub fn keys_are_for_canvas(ctx: &egui::Context, id: Id, focus_at_start: Option<Id>) -> bool {
    ctx.memory(|m| {
        m.has_focus(id) && (m.had_focus_last_frame(id) || focus_at_start.is_none_or(|f| f == id))
    })
}

fn pointer(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    geo: &Geometry,
    view: &ViewState,
) {
    let ctx = ui.ctx().clone();
    let layout = host.layout.current().clone();
    let (events, time, mods, hover) =
        ctx.input(|i| (i.events.clone(), i.time, i.modifiers, i.pointer.hover_pos()));
    let my_layer = ui.layer_id();
    for ev in &events {
        let Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        } = ev
        else {
            continue;
        };
        if *pressed {
            host.canvas.last_press_order = ctx.layer_id_at(*pos).map(|l| l.order);
        }
        let on_canvas = geo.viewport.contains(*pos) && ctx.layer_id_at(*pos) == Some(my_layer);
        match (button, pressed) {
            (egui::PointerButton::Primary, true) if on_canvas => {
                ctx.memory_mut(|m| m.request_focus(resp.id));
                host.canvas.caret_moved();
                press(host, &layout, geo, *pos, *modifiers, time, view);
            }
            (egui::PointerButton::Primary, false) => release(host, &layout, geo),
            (egui::PointerButton::Secondary, true) if on_canvas => {
                ctx.memory_mut(|m| m.request_focus(resp.id));
                right_press(host, &layout, geo, *pos);
            }
            _ => {}
        }
    }
    // Dragging.
    if ctx.input(|i| i.pointer.primary_down())
        && let Some(p) = ctx.input(|i| i.pointer.interact_pos())
    {
        if let Some(d) = host.canvas.image_drag.clone() {
            drag_image(host, geo, d, p, mods.shift);
        } else if let Some(d) = host.canvas.drag.clone()
            && (d.moved || (p - d.start).length() > CLICK_SLOP)
        {
            if let Some(x) = host.canvas.drag.as_mut() {
                x.moved = true;
            }
            extend_drag(host, &layout, geo, p, d.unit);
            autoscroll(host, geo, p, &ctx);
        }
    }
    // Hover: cursor and link tooltip.
    if let Some(p) = hover
        && geo.viewport.contains(p)
        && resp.hovered()
        && host.canvas.drag.as_ref().is_none_or(|d| !d.moved)
    {
        hover_feedback(host, &layout, geo, p, mods, resp, &ctx);
    }
}

#[allow(clippy::too_many_arguments)]
fn press(
    host: &mut EditorHost,
    layout: &LayoutDoc,
    geo: &Geometry,
    p: Pos2,
    m: Modifiers,
    time: f64,
    view: &ViewState,
) {
    let count = host
        .canvas
        .clicks
        .press(time, p, view.double_click.as_secs_f64().max(0.1));
    // Picture resize handles of the selected picture (not while only viewing).
    if !host.extras.read_only
        && let Some((pos, _)) = super::state::selected_picture(&host.editor.doc, &host.editor)
    {
        for (pi, page) in layout.pages.iter().enumerate() {
            let Some(obj) = page
                .objects
                .iter()
                .find(|o| o.story == pos.story && o.path == pos.path && o.offset == pos.offset)
            else {
                continue;
            };
            let Some(sr) = geo.rect_to_screen(pi, &obj.rect) else {
                continue;
            };
            if let Some(h) = picture_handle_rects(sr)
                .iter()
                .position(|r| r.expand(2.0).contains(p))
            {
                host.canvas.image_drag = Some(ImageDrag {
                    page: pi,
                    pos: pos.clone(),
                    handle: h,
                    original: obj.rect,
                    preview: obj.rect,
                });
                return;
            }
        }
    }
    let Some((page, hit, x, y)) = hit_at(host, layout, geo, p) else {
        return;
    };
    let ctrl = m.command || m.ctrl;
    let pg = &layout.pages[page];
    let in_hf_area = pg.header.contains(x, y) || pg.footer.contains(x, y);
    let hf_mode = matches!(host.editor.sel.focus.story, StoryId::HeaderFooter(_));
    // Double-click in the header/footer area enters it; in the body leaves it.
    if count == 2 && !hf_mode && in_hf_area && !pg.body.contains(x, y) {
        if let Some(b) = layout.hit_test(page, x, y, HitScope::Body) {
            host.editor.set_caret(b.pos, b.affinity, false);
        }
        let footer = pg.footer.contains(x, y);
        host.enter_header_footer(footer);
        host.refresh();
        let layout = host.layout.current().clone();
        if let Some(h) = layout.hit_test(page, x, y, HitScope::Story(host.editor.sel.focus.story)) {
            host.editor.set_caret(h.pos, h.affinity, false);
        }
        host.canvas.drag = None;
        return;
    }
    if count == 2 && hf_mode && !in_hf_area {
        host.editor.enter_story(StoryId::Body);
        if let Some(b) = layout.hit_test(page, x, y, HitScope::Body) {
            host.editor.set_caret(b.pos, b.affinity, false);
        }
        host.canvas.drag = None;
        return;
    }
    let hit = effective_hit(host, layout, page, x, y, hit);
    // Moving into or out of a note story by clicking.
    let target_story = hit.pos.story;
    if target_story != host.editor.sel.focus.story
        && !matches!(target_story, StoryId::HeaderFooter(_))
        && !hf_mode
    {
        if target_story == StoryId::Body {
            host.editor.enter_story(StoryId::Body);
        } else {
            host.editor.enter_story(target_story);
        }
    }
    // A picture: select it.
    if let Some(off) = hit.object
        && count == 1
        && !m.shift
    {
        let is_picture = host
            .editor
            .doc
            .paragraph(hit.pos.story, &hit.pos.path)
            .and_then(|para| para.objects.get(para.object_index_at(off)?).cloned())
            .is_some_and(|o| {
                matches!(
                    o,
                    aw_model::InlineObject::Image(_)
                        | aw_model::InlineObject::Opaque {
                            fallback_image: Some(_),
                            ..
                        }
                )
            });
        if is_picture {
            let pos = hit.pos.with_offset(off);
            host.editor.sel = Selection {
                anchor: pos.clone(),
                focus: pos.with_offset(off + aw_model::CH_OBJECT.len_utf8() as u32),
                affinity: Affinity::Downstream,
                cells: None,
            };
            host.canvas.drag = None;
            return;
        }
    }
    let unit;
    if hit.in_selection_bar {
        match count {
            1 if ctrl => {
                host.editor.select_all();
                unit = DragUnit::Line;
            }
            1 => {
                host.editor.select_line(layout, hit.line, m.shift);
                unit = DragUnit::Line;
            }
            2 => {
                host.editor.select_paragraph_at(&hit.pos);
                unit = DragUnit::Paragraph;
            }
            _ => {
                host.editor.select_all();
                unit = DragUnit::Line;
            }
        }
    } else if m.shift {
        host.editor.set_caret(hit.pos.clone(), hit.affinity, true);
        unit = DragUnit::Char;
    } else {
        match count {
            1 => {
                if ctrl {
                    if let Some(link) = host.editor.hyperlink_at(&hit.pos)
                        && host.cfg.ctrl_click_follows_hyperlink
                    {
                        let out = host.follow_link(&link);
                        if let crate::host::CommandOutcome::Unavailable(msg) = out {
                            host.say(msg);
                        }
                        host.canvas.drag = None;
                        return;
                    }
                    host.editor.select_sentence_at(&hit.pos);
                    unit = DragUnit::Word;
                } else {
                    host.editor.set_caret(hit.pos.clone(), hit.affinity, false);
                    unit = DragUnit::Char;
                }
            }
            2 => {
                host.editor.select_word_at(&hit.pos);
                unit = DragUnit::Word;
            }
            _ => {
                host.editor.select_paragraph_at(&hit.pos);
                unit = DragUnit::Paragraph;
            }
        }
    }
    host.canvas.drag = Some(Drag {
        unit,
        start: p,
        moved: false,
    });
}

fn extend_drag(host: &mut EditorHost, layout: &LayoutDoc, geo: &Geometry, p: Pos2, unit: DragUnit) {
    let Some((page, hit, x, y)) = hit_at(host, layout, geo, p) else {
        return;
    };
    let hit = effective_hit(host, layout, page, x, y, hit);
    if hit.pos.story != host.editor.sel.anchor.story {
        return;
    }
    match unit {
        DragUnit::Char => host.editor.set_caret(hit.pos, hit.affinity, true),
        DragUnit::Word => host.editor.extend_by_unit(&hit.pos, SelectUnit::Word),
        DragUnit::Paragraph => host.editor.extend_by_unit(&hit.pos, SelectUnit::Paragraph),
        DragUnit::Line => host.editor.select_line(layout, hit.line, true),
    }
}

fn autoscroll(host: &mut EditorHost, geo: &Geometry, p: Pos2, ctx: &egui::Context) {
    let v = geo.viewport;
    let dy = if p.y < v.top() {
        p.y - v.top()
    } else if p.y > v.bottom() {
        p.y - v.bottom()
    } else {
        0.0
    };
    if dy != 0.0 {
        let o = host.canvas.scroll_offset;
        host.canvas.pending_offset = Some(vec2(o.x, (o.y + dy * 0.5).max(0.0)));
        ctx.request_repaint();
    }
}

fn release(host: &mut EditorHost, _layout: &LayoutDoc, geo: &Geometry) {
    if let Some(d) = host.canvas.image_drag.take() {
        if d.preview != d.original && !host.extras.read_only {
            let size = (d.preview.w.max(1.0), d.preview.h.max(1.0));
            host.editor.resize_image(&d.pos, size);
            // Keep the picture selected.
            host.editor.sel = Selection {
                anchor: d.pos.clone(),
                focus: d
                    .pos
                    .with_offset(d.pos.offset + aw_model::CH_OBJECT.len_utf8() as u32),
                affinity: Affinity::Downstream,
                cells: None,
            };
        }
        let _ = geo;
        return;
    }
    if host.canvas.drag.take().is_some()
        && host.editor.format_painter_armed()
        && !host.painter_keyboard
    {
        if host.extras.read_only {
            host.editor.cancel_format_painter();
            host.extras.painter_sticky = false;
            host.invalidate_ribbon();
            host.say("This document is open for viewing. Switch to Editing to make changes.");
            return;
        }
        let still = host.editor.paste_format();
        if !still {
            host.extras.painter_sticky = false;
        }
        host.invalidate_ribbon();
    }
}

/// New picture rectangle for a handle drag. Corners (0, 2, 4, 6) keep the aspect ratio;
/// edge handles change one dimension. The top-left corner stays put (inline pictures grow
/// from their baseline position).
pub fn resized(original: LRect, handle: usize, dx: f32, dy: f32) -> LRect {
    let (w0, h0) = (original.w.max(1.0), original.h.max(1.0));
    let sx = match handle {
        2..=4 => 1.0,
        0 | 6 | 7 => -1.0,
        _ => 0.0,
    };
    let sy = match handle {
        4..=6 => 1.0,
        0..=2 => -1.0,
        _ => 0.0,
    };
    let mut w = (w0 + sx * dx).max(4.0);
    let mut h = (h0 + sy * dy).max(4.0);
    if matches!(handle, 0 | 2 | 4 | 6) {
        let k = (w / w0).max(h / h0);
        w = (w0 * k).max(4.0);
        h = (h0 * k).max(4.0);
    }
    LRect::new(original.x, original.y, w.min(1584.0), h.min(1584.0))
}

fn drag_image(host: &mut EditorHost, geo: &Geometry, mut d: ImageDrag, p: Pos2, _shift: bool) {
    let Some(sr) = geo.rect_to_screen(d.page, &d.original) else {
        return;
    };
    let corner = picture_handle_rects(sr)[d.handle].center();
    let px = geo.px.max(0.01);
    let (dx, dy) = ((p.x - corner.x) / px, (p.y - corner.y) / px);
    d.preview = resized(d.original, d.handle, dx, dy);
    host.canvas.image_drag = Some(d);
}

fn right_press(host: &mut EditorHost, layout: &LayoutDoc, geo: &Geometry, p: Pos2) {
    let Some((page, hit, x, y)) = hit_at(host, layout, geo, p) else {
        return;
    };
    let hit = effective_hit(host, layout, page, x, y, hit);
    let (a, b) = host.editor.doc.ordered(&host.editor.sel);
    let inside = !host.editor.sel.is_caret()
        && hit.pos.story == a.story
        && host.editor.doc.cmp_pos(&a, &hit.pos).is_le()
        && host.editor.doc.cmp_pos(&hit.pos, &b).is_le();
    if !inside {
        if hit.pos.story != host.editor.sel.focus.story
            && !matches!(hit.pos.story, StoryId::HeaderFooter(_))
        {
            host.editor.enter_story(hit.pos.story);
        }
        host.editor.set_caret(hit.pos.clone(), hit.affinity, false);
    }
    let flag = host
        .proof
        .flag_at(&host.editor.doc, &hit.pos)
        .map(|f| (hit.pos.with_offset(f.range.start), f));
    if let Some((_, f)) = &flag
        && f.issue == aw_spell::Issue::Misspelled
    {
        host.proof.request_suggestions(&f.word);
    }
    let link = host.editor.hyperlink_at(&hit.pos);
    host.canvas.context = Some(ContextTarget { pos: p, flag, link });
    host.canvas.context_new = true;
}

fn hover_feedback(
    host: &mut EditorHost,
    layout: &LayoutDoc,
    geo: &Geometry,
    p: Pos2,
    m: Modifiers,
    resp: &egui::Response,
    ctx: &egui::Context,
) {
    // Picture handles.
    if !host.extras.read_only
        && let Some((pos, _)) = super::state::selected_picture(&host.editor.doc, &host.editor)
    {
        for (pi, page) in layout.pages.iter().enumerate() {
            if let Some(obj) = page
                .objects
                .iter()
                .find(|o| o.story == pos.story && o.path == pos.path && o.offset == pos.offset)
                && let Some(sr) = geo.rect_to_screen(pi, &obj.rect)
                && let Some(h) = picture_handle_rects(sr)
                    .iter()
                    .position(|r| r.expand(2.0).contains(p))
            {
                ctx.set_cursor_icon(match h {
                    0 | 4 => CursorIcon::ResizeNwSe,
                    2 | 6 => CursorIcon::ResizeNeSw,
                    1 | 5 => CursorIcon::ResizeVertical,
                    _ => CursorIcon::ResizeHorizontal,
                });
                return;
            }
        }
    }
    let Some((page, hit, x, _y)) = hit_at(host, layout, geo, p) else {
        return;
    };
    if hit.in_selection_bar {
        // egui has no mirrored arrow; Word's selection-bar arrow points right.
        ctx.set_cursor_icon(CursorIcon::Default);
        return;
    }
    if hit.object.is_some() {
        ctx.set_cursor_icon(CursorIcon::Default);
        return;
    }
    // Only over text (not past the end of a line).
    let over_text = layout
        .pages
        .get(page)
        .and_then(|pg| pg.lines.get(hit.line.line as usize))
        .is_some_and(|l| {
            let last = l.carets.last().map_or(l.rect.x, |c| c.1);
            let first = l.carets.first().map_or(l.rect.x, |c| c.1);
            x >= first - 1.0 && x <= last + 1.0
        });
    if over_text && let Some(link) = host.editor.hyperlink_at(&hit.pos) {
        let ctrl = m.command || m.ctrl;
        if ctrl && host.cfg.ctrl_click_follows_hyperlink {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let target = link
            .url
            .clone()
            .or_else(|| link.anchor.as_ref().map(|a| format!("#{a}")))
            .unwrap_or_default();
        let tip = link.tooltip.clone().unwrap_or(target);
        let follow = if host.cfg.ctrl_click_follows_hyperlink {
            "Ctrl+Click to follow link"
        } else {
            "Click to follow link"
        };
        resp.clone()
            .on_hover_text_at_pointer(format!("{tip}\n{follow}"));
    }
}

fn dropped_files(host: &mut EditorHost, ctx: &egui::Context, geo: &Geometry) {
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    if dropped.is_empty() {
        return;
    }
    let layout = host.layout.current().clone();
    if let Some(p) = ctx.input(|i| i.pointer.hover_pos())
        && let Some((page, hit, x, y)) = hit_at(host, &layout, geo, p)
    {
        let hit = effective_hit(host, &layout, page, x, y, hit);
        host.editor.set_caret(hit.pos, hit.affinity, false);
    }
    for path in dropped {
        if opens_as_document(&path) {
            super::request_shell(AppCommand::OpenPath(path));
            continue;
        }
        let out = crate::host::DocumentHost::apply(host, &AppCommand::InsertPictureFile(path));
        if let crate::host::CommandOutcome::Unavailable(msg) = out {
            host.say(msg);
        }
    }
}

/// Whether a file dropped on the page is opened (a document Word opens) rather than
/// inserted as a picture.
fn opens_as_document(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "docx" | "dotx" | "docm" | "dotm" | "txt"
        )
    })
}

/// The right-click menu.
pub fn context_menu(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    _view: &ViewState,
) {
    let ctx = ui.ctx().clone();
    let id = Id::new("axentra-word.context-menu");
    let mut open_cmd = None;
    // Opened on the right-button press itself (Word opens the menu on press).
    let _ = resp;
    if std::mem::take(&mut host.canvas.context_new) && host.canvas.context.is_some() {
        open_cmd = Some(egui::SetOpenCommand::Bool(true));
    }
    if std::mem::take(&mut host.canvas.open_context_at_caret) {
        // Shift+F10: at the caret.
        let layout = host.layout.current().clone();
        let sel = &host.editor.sel;
        let pos = layout
            .caret(&sel.focus, sel.affinity)
            .and_then(|c| {
                host.canvas
                    .geometry
                    .to_screen(c.page, c.x, c.top + c.height)
            })
            .unwrap_or(host.canvas.geometry.viewport.center());
        let flag = host
            .proof
            .flag_at(&host.editor.doc, &sel.focus)
            .map(|f| (sel.focus.with_offset(f.range.start), f));
        if let Some((_, f)) = &flag {
            host.proof.request_suggestions(&f.word);
        }
        let link = host.editor.hyperlink_at(&sel.focus.clone());
        host.canvas.context = Some(ContextTarget { pos, flag, link });
        open_cmd = Some(egui::SetOpenCommand::Bool(true));
    }
    let Some(target) = host.canvas.context.clone() else {
        return;
    };
    host.proof.poll();
    let mut chosen: Vec<AppCommand> = Vec::new();
    let mut replace: Option<String> = None;
    let mut ignore = false;
    let mut add = false;
    let mut delete_repeat = false;
    let has_sel = !host.editor.sel.is_caret();
    let read_only = host.extras.read_only;
    let suggestions = target
        .flag
        .as_ref()
        .and_then(|(_, f)| host.proof.suggestions(&f.word).map(<[String]>::to_vec));
    let shown = egui::Popup::new(
        id,
        ctx.clone(),
        egui::PopupAnchor::Position(target.pos),
        ui.layer_id(),
    )
    .kind(egui::PopupKind::Menu)
    .layout(egui::Layout::top_down_justified(egui::Align::Min))
    .style(egui::containers::menu::menu_style)
    .open_memory(open_cmd)
    .show(|ui| {
        ui.set_min_width(220.0);
        // One menu item; the arrows move between the ones that can run (Word).
        let item = |ui: &mut egui::Ui, enabled: bool, button: egui::Button| {
            let r = ui.add_enabled(enabled, button);
            crate::ui_kit::menu_item(ui, &r);
            r.clicked()
        };
        // Word shows the spelling suggestions (and Delete Repeated Word) in bold; egui's
        // `strong` only brightens the colour.
        let bold = |text: &str, ui: &egui::Ui| {
            let size = egui::TextStyle::Button.resolve(ui.style()).size;
            egui::RichText::new(text).font(crate::fonts::bold(size))
        };
        if let Some((_, f)) = &target.flag {
            match f.issue {
                aw_spell::Issue::Misspelled => match &suggestions {
                    None => {
                        ui.add_enabled(false, egui::Button::new("Looking for suggestions..."));
                    }
                    Some(list) if list.is_empty() => {
                        ui.add_enabled(false, egui::Button::new("(No Spelling Suggestions)"));
                    }
                    Some(list) => {
                        for s in list.iter().take(super::proofing::MAX_SUGGESTIONS) {
                            let b = egui::Button::new(bold(s, ui));
                            if item(ui, !read_only, b) {
                                replace = Some(s.clone());
                                ui.close();
                            }
                        }
                    }
                },
                aw_spell::Issue::RepeatedWord => {
                    let b = egui::Button::new(bold("Delete Repeated Word", ui));
                    if item(ui, !read_only, b) {
                        delete_repeat = true;
                        ui.close();
                    }
                }
            }
            let ignore_label = if f.issue == aw_spell::Issue::RepeatedWord {
                "Ignore"
            } else {
                "Ignore All"
            };
            if item(ui, true, egui::Button::new(ignore_label)) {
                ignore = true;
                ui.close();
            }
            if f.issue == aw_spell::Issue::Misspelled
                && item(ui, true, egui::Button::new("Add to Dictionary"))
            {
                add = true;
                ui.close();
            }
            ui.separator();
        }
        if item(ui, has_sel && !read_only, egui::Button::new("Cut")) {
            chosen.push(AppCommand::Cut);
            ui.close();
        }
        if item(ui, has_sel, egui::Button::new("Copy")) {
            chosen.push(AppCommand::Copy);
            ui.close();
        }
        if item(ui, !read_only, egui::Button::new("Paste")) {
            chosen.push(AppCommand::Paste {
                mode: PasteMode::KeepSource,
                text: None,
            });
            ui.close();
        }
        if item(ui, !read_only, egui::Button::new("Paste (Keep Text Only)")) {
            chosen.push(AppCommand::Paste {
                mode: PasteMode::TextOnly,
                text: None,
            });
            ui.close();
        }
        ui.separator();
        // Formatting dialogs change the document: not while only viewing.
        if item(ui, !read_only, egui::Button::new("Font...")) {
            chosen.push(AppCommand::FontDialog);
            ui.close();
        }
        if item(ui, !read_only, egui::Button::new("Paragraph...")) {
            chosen.push(AppCommand::ParagraphDialog);
            ui.close();
        }
        ui.separator();
        if target.link.is_some() {
            if item(ui, true, egui::Button::new("Edit Link...")) {
                chosen.push(AppCommand::InsertLink);
                ui.close();
            }
            if item(ui, true, egui::Button::new("Open Link")) {
                chosen.push(AppCommand::OpenLink);
                ui.close();
            }
            if item(ui, !read_only, egui::Button::new("Remove Link")) {
                chosen.push(AppCommand::RemoveLink);
                ui.close();
            }
        } else if item(ui, !read_only, egui::Button::new("Link...")) {
            chosen.push(AppCommand::InsertLink);
            ui.close();
        }
    });
    if shown.is_none() && !egui::Popup::is_id_open(&ctx, id) {
        host.canvas.context = None;
    }
    if let Some((start, f)) = &target.flag {
        let range_sel = Selection {
            anchor: start.clone(),
            focus: start.with_offset(f.range.end),
            affinity: Affinity::Downstream,
            cells: None,
        };
        if let Some(word) = replace.filter(|_| !read_only) {
            host.editor.sel = range_sel.clone();
            replace_with_typing(host, &word);
        }
        if delete_repeat && !read_only {
            // The repeated word and the space before it.
            let begin = host
                .editor
                .doc
                .paragraph_at(start)
                .map(|p| {
                    let pre = &p.text[..(start.offset as usize).min(p.text.len())];
                    let trimmed = pre.trim_end_matches([' ', '\u{a0}']);
                    trimmed.len() as u32
                })
                .unwrap_or(start.offset);
            host.editor.sel = Selection {
                anchor: start.with_offset(begin),
                focus: start.with_offset(f.range.end),
                affinity: Affinity::Downstream,
                cells: None,
            };
            host.editor.delete(DeleteKind::Backward);
        }
        if ignore {
            let doc = host.editor.doc.clone();
            host.proof.ignore_all(&doc, &f.word);
        }
        if add {
            let doc = host.editor.doc.clone();
            host.proof.add_to_dictionary(&doc, &f.word);
        }
    }
    for c in chosen {
        match super::commands::classify(&c) {
            super::commands::Kind::Shell => super::request_shell(c),
            _ => {
                let out = crate::host::DocumentHost::apply(host, &c);
                if let crate::host::CommandOutcome::Unavailable(msg) = out {
                    host.say(msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn click_counting_follows_time_and_distance() {
        let mut c = ClickCounter::default();
        let p = pos2(100.0, 100.0);
        assert_eq!(c.press(1.0, p, 0.4), 1);
        assert_eq!(c.press(1.2, p, 0.4), 2);
        assert_eq!(c.press(1.4, pos2(103.0, 101.0), 0.4), 3);
        // A 4th press acts as 1.
        assert_eq!(c.press(1.5, p, 0.4), 1);
        // Too slow.
        assert_eq!(c.press(2.5, p, 0.4), 1);
        // Too far (more than 4 px).
        assert_eq!(c.press(2.6, pos2(106.0, 100.0), 0.4), 1);
        assert_eq!(c.press(2.7, pos2(106.0, 100.0), 0.4), 2);
        // Clock going backwards never counts as quick.
        assert_eq!(c.press(1.0, pos2(106.0, 100.0), 0.4), 1);
    }

    /// A frame of the canvas alone at 1200x800.
    fn frame(ctx: &egui::Context, host: &mut EditorHost, events: Vec<Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let view = ViewState::default();
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                crate::host::DocumentHost::ui_canvas(host, ui, &view)
            });
        });
        out.textures_delta.clear();
    }

    #[test]
    fn show_document_text_comes_back_when_the_header_closes() {
        use crate::host::DocumentHost;
        let mut host = test_host("show-doc-text");
        let ctx = egui::Context::default();
        type_text(&mut host, "Body text");
        host.apply(&AppCommand::EditHeader);
        frame(&ctx, &mut host, vec![]);
        assert!(host.ribbon_state().header_footer.show_document_text);
        // Unchecked while the header is open: the body is hidden ...
        host.apply(&AppCommand::ShowDocumentText);
        frame(&ctx, &mut host, vec![]);
        assert!(!host.ribbon_state().header_footer.show_document_text);
        // ... until the header and footer close (Word's box is checked again).
        host.apply(&AppCommand::CloseHeaderFooter);
        frame(&ctx, &mut host, vec![]);
        assert!(host.ribbon_state().header_footer.show_document_text);
    }

    /// A frame of the canvas with `view`, and an open drop-down when `menu`.
    fn frame_with(
        ctx: &egui::Context,
        host: &mut EditorHost,
        events: Vec<Event>,
        view: &ViewState,
        menu: bool,
    ) {
        frame_full(ctx, host, events, view, menu, false);
    }

    /// Also with a modal dialog over the canvas when `dialog`.
    fn frame_full(
        ctx: &egui::Context,
        host: &mut EditorHost,
        events: Vec<Event>,
        view: &ViewState,
        menu: bool,
        dialog: bool,
    ) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            if menu {
                egui::Popup::new(
                    Id::new("test.menu"),
                    ui.ctx().clone(),
                    egui::PopupAnchor::Position(pos2(50.0, 50.0)),
                    ui.layer_id(),
                )
                .open_memory(Some(egui::SetOpenCommand::Bool(true)))
                .show(|ui| ui.label("Borders"));
            }
            egui::CentralPanel::default().show(ui, |ui| {
                crate::host::DocumentHost::ui_canvas(host, ui, view)
            });
            if dialog {
                egui::Modal::new(Id::new("test.dialog")).show(ui.ctx(), |ui| ui.label("Font"));
            }
        });
        out.textures_delta.clear();
    }

    fn test_host(name: &str) -> EditorHost {
        static FONTS: std::sync::OnceLock<std::sync::Arc<aw_text::FontSystem>> =
            std::sync::OnceLock::new();
        let fonts = FONTS
            .get_or_init(|| std::sync::Arc::new(aw_text::FontSystem::new()))
            .clone();
        let dir = crate::test_support::temp_dir(name);
        EditorHost::with_fonts(super::super::HostConfig::headless(dir), fonts)
    }

    fn text_of(host: &EditorHost) -> String {
        host.editor.doc.plain_text().trim_end().to_owned()
    }

    #[test]
    fn dropped_word_files_open_and_pictures_go_in() {
        use std::path::Path;
        for f in ["a.docx", "b.DOTX", "macro.docm", "macro.dotm", "notes.txt"] {
            assert!(opens_as_document(Path::new(f)), "{f}");
        }
        for f in ["photo.png", "scan.JPG", "README"] {
            assert!(!opens_as_document(Path::new(f)), "{f}");
        }
    }

    #[test]
    fn keys_typed_with_a_menu_open_stay_out_of_the_document() {
        let mut host = test_host("menu-keys");
        let ctx = egui::Context::default();
        let view = ViewState::default();
        frame_with(&ctx, &mut host, vec![], &view, false);
        frame_with(
            &ctx,
            &mut host,
            vec![Event::Text("Hello".into())],
            &view,
            false,
        );
        assert_eq!(text_of(&host), "Hello");
        // A ribbon drop-down or the right-click menu is open: letters, arrows and Enter
        // are the menu's.
        for _ in 0..2 {
            frame_with(&ctx, &mut host, vec![], &view, true);
        }
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame_with(
            &ctx,
            &mut host,
            vec![Event::Text("qq".into()), enter],
            &view,
            true,
        );
        assert_eq!(text_of(&host), "Hello");
        assert_eq!(host.editor.doc.body.blocks.len(), 1, "no paragraph split");
        // Closed again (an item was chosen): the document has the keyboard, at once.
        egui::Popup::close_id(&ctx, Id::new("test.menu"));
        frame_with(&ctx, &mut host, vec![Event::Text("!".into())], &view, false);
        assert_eq!(text_of(&host), "Hello!");
    }

    #[test]
    fn type_ahead_after_a_dialog_is_kept_but_a_fields_enter_is_not() {
        let mut host = test_host("type-ahead");
        let ctx = egui::Context::default();
        let mut view = ViewState::default();
        // Nothing had the keyboard as the frame began (a dialog just closed): the keys
        // typed in that very frame are the document's.
        frame_with(
            &ctx,
            &mut host,
            vec![Event::Text("Hi".into())],
            &view,
            false,
        );
        assert_eq!(text_of(&host), "Hi");
        // A ribbon box had the keyboard as the frame began and gave it up on Enter: that
        // frame's keys were the box's.
        let field = Id::new("ribbon.font_size");
        ctx.memory_mut(|m| m.request_focus(field));
        view.focus_at_start = Some(field);
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        ctx.memory_mut(|m| m.surrender_focus(field));
        frame_with(&ctx, &mut host, vec![enter], &view, false);
        assert_eq!(
            host.editor.doc.body.blocks.len(),
            1,
            "Enter stayed with the box"
        );
        view.focus_at_start = None;
        frame_with(&ctx, &mut host, vec![Event::Text("!".into())], &view, false);
        assert_eq!(text_of(&host), "Hi!");
        // A dialog over the document: its keys are not the document's ...
        view.modal = true;
        for _ in 0..2 {
            frame_full(
                &ctx,
                &mut host,
                vec![Event::Text("x".into())],
                &view,
                false,
                true,
            );
        }
        assert_eq!(text_of(&host), "Hi!");
        // ... but once it closed (OK on Enter), what is typed next is, at once.
        view.modal = false;
        view.modal_just_closed = true;
        frame_with(&ctx, &mut host, vec![Event::Text("A".into())], &view, false);
        view.modal_just_closed = false;
        frame_with(&ctx, &mut host, vec![Event::Text("B".into())], &view, false);
        assert_eq!(text_of(&host), "Hi!AB");
    }

    #[test]
    fn ctrl_home_scrolls_to_the_top_of_the_first_page() {
        static FONTS: std::sync::OnceLock<std::sync::Arc<aw_text::FontSystem>> =
            std::sync::OnceLock::new();
        let fonts = FONTS
            .get_or_init(|| std::sync::Arc::new(aw_text::FontSystem::new()))
            .clone();
        let dir = crate::test_support::temp_dir("ctrl-home");
        let mut host = EditorHost::with_fonts(super::super::HostConfig::headless(dir), fonts);
        for i in 0..80 {
            type_text(
                &mut host,
                &format!("Paragraph number {i} with a few words."),
            );
            host.editor.insert_break(BreakKind::Paragraph);
        }
        host.refresh();
        let ctx = egui::Context::default();
        for _ in 0..3 {
            frame(&ctx, &mut host, vec![]);
        }
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        assert!(key(&mut host, Key::End, ctrl));
        for _ in 0..4 {
            frame(&ctx, &mut host, vec![]);
        }
        assert!(host.canvas.scroll_offset.y > 500.0, "at the end");
        // Ctrl+Home: the page top (and its header area) is in view, not just line 1.
        assert!(key(&mut host, Key::Home, ctrl));
        for _ in 0..4 {
            frame(&ctx, &mut host, vec![]);
        }
        assert_eq!(host.canvas.scroll_offset.y, 0.0);
        assert_eq!(host.editor.sel.focus, host.editor.doc.start_pos());
    }

    #[test]
    fn corner_handles_keep_the_aspect_ratio() {
        let r = LRect::new(10.0, 10.0, 200.0, 100.0);
        let bigger = resized(r, 4, 100.0, 0.0);
        assert_eq!((bigger.w, bigger.h), (300.0, 150.0));
        let smaller = resized(r, 4, -100.0, -10.0);
        assert!((smaller.w / smaller.h - 2.0).abs() < 1e-4);
        let wide = resized(r, 3, 50.0, 80.0);
        assert_eq!((wide.w, wide.h), (250.0, 100.0));
        let tall = resized(r, 5, 50.0, 20.0);
        assert_eq!((tall.w, tall.h), (200.0, 120.0));
        let tiny = resized(r, 4, -1000.0, -1000.0);
        assert!(tiny.w >= 4.0 && tiny.h >= 4.0);
        assert_eq!((tiny.x, tiny.y), (10.0, 10.0));
    }
}
