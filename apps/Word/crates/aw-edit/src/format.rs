//! Character and paragraph formatting (research/editing-behaviours.md §4.2, §11).

use std::collections::HashMap;
use std::sync::Arc;

use aw_model::{
    BlockPath, ColorRef, DocPos, Document, FontSpec, Highlight, Justify, ParaProps, Paragraph,
    ResolvedRun, RunProps, StyleKind, ThemeFont, Underline, UnderlineStyle, VertAlign,
};

use crate::core::RepeatCmd;
use crate::ops;
use crate::units::{self, is_terminator, word_around_caret};
use crate::{CaseChange, Editor, Toggle};

/// Word's Font Size list (§11.4).
pub(crate) const SIZE_LIST: [f32; 17] = [
    8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0,
    72.0,
];
/// Font size limits in points.
pub(crate) const MIN_SIZE: f32 = 1.0;
pub(crate) const MAX_SIZE: f32 = 1638.0;
/// Largest indent Increase Indent / Tab produce (22", Word's limit), twips.
pub(crate) const MAX_INDENT: aw_model::Twips = 31680;

/// The next indent stop after `left` (Increase Indent, Tab): the following multiple of
/// `step`, at most [`MAX_INDENT`] (malformed indents never overflow).
pub(crate) fn next_indent_stop(left: aw_model::Twips, step: aw_model::Twips) -> aw_model::Twips {
    let step = step.max(1);
    let left = left.clamp(0, MAX_INDENT);
    (left / step)
        .saturating_add(1)
        .saturating_mul(step)
        .min(MAX_INDENT)
}

/// The previous indent stop before `left` (Decrease Indent, Shift+Tab, Backspace at the
/// start of an indented paragraph): the multiple of `step` below it, at least 0.
pub(crate) fn prev_indent_stop(left: aw_model::Twips, step: aw_model::Twips) -> aw_model::Twips {
    let step = step.max(1);
    if left <= 0 {
        return 0;
    }
    let below = if left % step == 0 {
        left - step
    } else {
        left / step * step
    };
    below.clamp(0, MAX_INDENT)
}

/// A pending format: the run properties the next typed text gets (§4.2).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pending {
    pub props: RunProps,
}

/// Format Painter state (§11.1).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Painter {
    pub run: RunProps,
    pub para: Option<ParaProps>,
    pub sticky: bool,
}

/// Resolution context of one paragraph.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ctx {
    pub para_style: Option<String>,
    pub table_style: Option<String>,
    /// The table-style regions of the cell the paragraph is in (a header row's bold
    /// shows as bold, as in Word).
    pub conds: aw_model::CondSet,
}

impl Ctx {
    pub(crate) fn resolve(&self, doc: &Document, props: &RunProps) -> ResolvedRun {
        doc.resolve_run_in(
            self.para_style.as_deref(),
            props,
            self.table_style.as_deref(),
            self.conds,
        )
    }
}

/// Where a character command applies.
pub(crate) enum CharTarget {
    /// `(paragraph, start, end, include the paragraph mark)`.
    Ranges(Vec<(BlockPath, u32, u32, bool)>),
    /// Collapsed caret outside a word: the pending format.
    Pending,
}

/// A run property transformation (gets the document and paragraph context).
pub(crate) type RunFn<'a> = dyn Fn(&Document, &Ctx, &RunProps) -> RunProps + 'a;

/// Undo label of a toggle.
pub(crate) fn toggle_label(t: Toggle) -> &'static str {
    match t {
        Toggle::Bold => "Bold",
        Toggle::Italic => "Italic",
        Toggle::Underline => "Underline",
        Toggle::DoubleUnderline => "Double Underline",
        Toggle::Strikethrough => "Strikethrough",
        Toggle::DoubleStrikethrough => "Double Strikethrough",
        Toggle::Subscript => "Subscript",
        Toggle::Superscript => "Superscript",
        Toggle::SmallCaps => "Small Caps",
        Toggle::AllCaps => "All Caps",
        Toggle::Hidden => "Hidden",
    }
}

/// Is the toggle on in resolved formatting?
fn toggle_state(t: Toggle, r: &ResolvedRun) -> bool {
    match t {
        Toggle::Bold => r.bold,
        Toggle::Italic => r.italic,
        Toggle::Underline => r.underline != UnderlineStyle::None,
        Toggle::DoubleUnderline => r.underline == UnderlineStyle::Double,
        Toggle::Strikethrough => r.strike,
        Toggle::DoubleStrikethrough => r.dstrike,
        Toggle::Subscript => r.vert_align == VertAlign::Subscript,
        Toggle::Superscript => r.vert_align == VertAlign::Superscript,
        Toggle::SmallCaps => r.small_caps,
        Toggle::AllCaps => r.caps,
        Toggle::Hidden => r.hidden,
    }
}

/// Set a boolean run property so the resolved value is `on`, writing nothing when the
/// style already gives that value.
fn set_bool(
    doc: &Document,
    ctx: &Ctx,
    p: &mut RunProps,
    field: fn(&mut RunProps) -> &mut Option<bool>,
    read: fn(&ResolvedRun) -> bool,
    on: bool,
) {
    let mut probe = p.clone();
    *field(&mut probe) = None;
    let base = read(&ctx.resolve(doc, &probe));
    *field(p) = if base == on { None } else { Some(on) };
}

/// Set the underline so the resolved style is `style` (keeping a colour).
fn set_underline_style(doc: &Document, ctx: &Ctx, p: &mut RunProps, style: UnderlineStyle) {
    let color = p.underline.as_ref().and_then(|u| u.color);
    let mut probe = p.clone();
    probe.underline = None;
    let base = ctx.resolve(doc, &probe).underline;
    p.underline = if base == style && color.is_none() {
        None
    } else {
        Some(Underline { style, color })
    };
}

/// Set the vertical alignment so the resolved value is `v`.
fn set_vert(doc: &Document, ctx: &Ctx, p: &mut RunProps, v: VertAlign) {
    let mut probe = p.clone();
    probe.vert_align = None;
    let base = ctx.resolve(doc, &probe).vert_align;
    p.vert_align = if base == v { None } else { Some(v) };
}

/// Apply a toggle in its absolute form.
pub(crate) fn apply_toggle(
    doc: &Document,
    ctx: &Ctx,
    old: &RunProps,
    t: Toggle,
    on: bool,
) -> RunProps {
    let mut p = old.clone();
    match t {
        Toggle::Bold => {
            set_bool(doc, ctx, &mut p, |p| &mut p.bold, |r| r.bold, on);
            p.bold_cs = p.bold;
        }
        Toggle::Italic => {
            set_bool(doc, ctx, &mut p, |p| &mut p.italic, |r| r.italic, on);
            p.italic_cs = p.italic;
        }
        Toggle::Underline => {
            let s = if on {
                UnderlineStyle::Single
            } else {
                UnderlineStyle::None
            };
            set_underline_style(doc, ctx, &mut p, s);
        }
        Toggle::DoubleUnderline => {
            let s = if on {
                UnderlineStyle::Double
            } else {
                UnderlineStyle::None
            };
            set_underline_style(doc, ctx, &mut p, s);
        }
        Toggle::Strikethrough => {
            set_bool(doc, ctx, &mut p, |p| &mut p.strike, |r| r.strike, on);
            if on {
                set_bool(doc, ctx, &mut p, |p| &mut p.dstrike, |r| r.dstrike, false);
            }
        }
        Toggle::DoubleStrikethrough => {
            set_bool(doc, ctx, &mut p, |p| &mut p.dstrike, |r| r.dstrike, on);
            if on {
                set_bool(doc, ctx, &mut p, |p| &mut p.strike, |r| r.strike, false);
            }
        }
        Toggle::Subscript => set_vert(
            doc,
            ctx,
            &mut p,
            if on {
                VertAlign::Subscript
            } else {
                VertAlign::Baseline
            },
        ),
        Toggle::Superscript => set_vert(
            doc,
            ctx,
            &mut p,
            if on {
                VertAlign::Superscript
            } else {
                VertAlign::Baseline
            },
        ),
        Toggle::SmallCaps => {
            set_bool(
                doc,
                ctx,
                &mut p,
                |p| &mut p.small_caps,
                |r| r.small_caps,
                on,
            );
            if on {
                set_bool(doc, ctx, &mut p, |p| &mut p.caps, |r| r.caps, false);
            }
        }
        Toggle::AllCaps => {
            set_bool(doc, ctx, &mut p, |p| &mut p.caps, |r| r.caps, on);
            if on {
                set_bool(
                    doc,
                    ctx,
                    &mut p,
                    |p| &mut p.small_caps,
                    |r| r.small_caps,
                    false,
                );
            }
        }
        Toggle::Hidden => set_bool(doc, ctx, &mut p, |p| &mut p.hidden, |r| r.hidden, on),
    }
    p
}

/// The next size for Grow/Shrink Font (§11.4), in points.
pub(crate) fn step_size(pt: f32, grow: bool, by_one_point: bool) -> f32 {
    let pt = if pt.is_finite() { pt } else { 11.0 };
    let next = if by_one_point {
        if grow { pt + 1.0 } else { pt - 1.0 }
    } else if grow {
        if pt < SIZE_LIST[0] {
            (pt + 1.0).min(SIZE_LIST[0])
        } else if let Some(&s) = SIZE_LIST.iter().find(|&&s| s > pt + 0.01) {
            s
        } else {
            ((pt / 10.0).floor() + 1.0) * 10.0
        }
    } else if pt <= SIZE_LIST[0] + 0.01 {
        pt - 1.0
    } else if pt > 72.01 {
        let lower = ((pt - 0.01) / 10.0).floor() * 10.0;
        lower.max(72.0)
    } else {
        SIZE_LIST
            .iter()
            .rev()
            .find(|&&s| s < pt - 0.01)
            .copied()
            .unwrap_or(SIZE_LIST[0])
    };
    clamp_size(next)
}

/// Clamp to 1..=1638 pt with half-point precision.
pub(crate) fn clamp_size(pt: f32) -> f32 {
    if !pt.is_finite() {
        return 11.0;
    }
    ((pt.clamp(MIN_SIZE, MAX_SIZE)) * 2.0).round() / 2.0
}

fn set_size_hp(p: &mut RunProps, pt: f32) {
    let hp = (clamp_size(pt) * 2.0).round() as u16;
    p.size = Some(hp);
    p.size_cs = Some(hp);
}

/// Character formatting removed by Ctrl+Space / Clear All Formatting: everything but
/// the language, direction and (for Clear All) highlight.
pub(crate) fn cleared_run(old: &RunProps, keep_highlight: bool) -> RunProps {
    RunProps {
        lang: old.lang.clone(),
        lang_ea: old.lang_ea.clone(),
        lang_bidi: old.lang_bidi.clone(),
        rtl: old.rtl,
        highlight: if keep_highlight { old.highlight } else { None },
        ..RunProps::default()
    }
}

/// Copy every field that differs between `old` and `new` into `target` (Repeat of a
/// Font dialog change).
pub(crate) fn patch_run(target: &mut RunProps, old: &RunProps, new: &RunProps) {
    macro_rules! patch {
        ($($f:ident),*) => { $( if old.$f != new.$f { target.$f = new.$f.clone(); } )* };
    }
    patch!(
        style,
        fonts,
        bold,
        bold_cs,
        italic,
        italic_cs,
        caps,
        small_caps,
        strike,
        dstrike,
        outline,
        shadow,
        emboss,
        imprint,
        hidden,
        color,
        char_spacing,
        scale,
        kern,
        position,
        size,
        size_cs,
        highlight,
        underline,
        shading,
        vert_align,
        rtl,
        no_proof,
        lang,
        lang_ea,
        lang_bidi,
        ligatures,
        contextual_alternates,
        extra
    );
}

/// Paragraph counterpart of [`patch_run`] (the section break is never patched).
pub(crate) fn patch_para(target: &mut ParaProps, old: &ParaProps, new: &ParaProps) {
    macro_rules! patch {
        ($($f:ident),*) => { $( if old.$f != new.$f { target.$f = new.$f.clone(); } )* };
    }
    patch!(
        style,
        keep_next,
        keep_lines,
        page_break_before,
        widow_control,
        numbering,
        suppress_line_numbers,
        borders,
        shading,
        tabs,
        suppress_auto_hyphens,
        space_before,
        space_before_auto,
        space_after,
        space_after_auto,
        line,
        line_rule,
        ind_left,
        ind_right,
        ind_first_line,
        ind_hanging,
        contextual_spacing,
        mirror_indents,
        jc,
        jc_raw,
        outline_lvl,
        bidi,
        extra
    );
}

/// Case of the letters of a string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseState {
    Upper,
    Lower,
    Mixed,
    NoLetters,
}

fn case_state(s: &str) -> CaseState {
    let mut upper = false;
    let mut lower = false;
    for c in s.chars() {
        if c.is_uppercase() {
            upper = true;
        } else if c.is_lowercase() {
            lower = true;
        }
    }
    match (upper, lower) {
        (true, false) => CaseState::Upper,
        (false, true) => CaseState::Lower,
        (true, true) => CaseState::Mixed,
        (false, false) => CaseState::NoLetters,
    }
}

fn upper(c: char) -> String {
    c.to_uppercase().collect()
}

fn lower(c: char) -> String {
    c.to_lowercase().collect()
}

impl Editor {
    // --- targets --------------------------------------------------------------------------

    /// The selection includes a paragraph mark, or covers all of one paragraph's text
    /// ("smart paragraph selection", §3.5).
    pub(crate) fn covers_whole_paragraph(&self, start: &DocPos, end: &DocPos) -> bool {
        start.path != end.path
            || (start.offset == 0
                && self
                    .para_at(end)
                    .is_some_and(|p| end.offset >= p.len() && !p.is_empty()))
    }

    /// Paragraph context for resolution.
    pub(crate) fn ctx_at(&self, story: aw_model::StoryId, path: &BlockPath) -> Ctx {
        Ctx {
            para_style: self
                .doc
                .paragraph(story, path)
                .and_then(|p| p.props.style.clone()),
            table_style: self.table_style_at(story, path),
            conds: self.cell_conds_at(story, path),
        }
    }

    /// Ranges a character command applies to (with paragraph-mark flags), or the
    /// pending format for a caret outside a word (§4.2).
    pub(crate) fn char_target(&self) -> CharTarget {
        if self.sel.is_caret() {
            let pos = &self.sel.focus;
            if let Some(p) = self.para_at(pos)
                && let Some(w) = word_around_caret(&p.text, pos.offset as usize)
            {
                return CharTarget::Ranges(vec![(
                    pos.path.clone(),
                    w.start as u32,
                    w.end as u32,
                    false,
                )]);
            }
            return CharTarget::Pending;
        }
        let ranges = self.selected_ranges();
        let n = ranges.len();
        let story = self.story_of(self.sel.focus.story);
        let cells = self.sel.cells.is_some();
        CharTarget::Ranges(
            ranges
                .into_iter()
                .enumerate()
                .map(|(i, (path, s, e))| {
                    let len = story.paragraph(&path).map_or(0, Paragraph::len);
                    let mark = cells || i + 1 < n || (e >= len && self.includes_final_mark());
                    (path, s, e, mark)
                })
                .collect(),
        )
    }

    /// Current run properties for new text at the caret (pending or inherited).
    pub(crate) fn caret_props(&self) -> RunProps {
        (*self.typing_attrs(&self.sel.focus).props).clone()
    }

    /// Apply `f` to the run properties of every span in `ranges` (and flagged marks).
    pub(crate) fn map_run_props(&mut self, ranges: &[(BlockPath, u32, u32, bool)], f: &RunFn<'_>) {
        let story = self.sel.focus.story;
        for (path, s, e, mark) in ranges {
            let ctx = self.ctx_at(story, path);
            let Some(p) = self.doc.paragraph(story, path) else {
                continue;
            };
            let mut map: HashMap<*const RunProps, Arc<RunProps>> = HashMap::new();
            for (r, span) in p.spans_with_ranges() {
                if r.end > *s && r.start < *e {
                    map.entry(Arc::as_ptr(&span.props)).or_insert_with(|| {
                        let new = f(&self.doc, &ctx, &span.props);
                        if new == *span.props {
                            span.props.clone()
                        } else {
                            Arc::new(new)
                        }
                    });
                }
            }
            let new_mark = mark.then(|| f(&self.doc, &ctx, &p.mark));
            if let Some(p) = self.para_mut(story, path) {
                ops::map_spans(p, *s, *e, |sp| {
                    if let Some(n) = map.get(&Arc::as_ptr(&sp.props)) {
                        sp.props = n.clone();
                    }
                });
                if let Some(m) = new_mark
                    && m != *p.mark
                {
                    p.mark = Arc::new(m);
                }
            }
        }
    }

    /// Run a character command: on the target ranges as an undo record, or on the
    /// pending format (no record; closes typing).
    pub(crate) fn char_command(&mut self, label: &str, cmd: Option<RepeatCmd>, f: &RunFn<'_>) {
        self.sanitize_selection();
        match self.char_target() {
            CharTarget::Pending => {
                let pos = self.sel.focus.clone();
                let ctx = self.ctx_at(pos.story, &pos.path);
                let inherited = (*self.inherited_attrs(&pos).props).clone();
                let current = self.caret_props();
                let new = f(&self.doc, &ctx, &current);
                self.st.pending = (new != inherited).then_some(Pending { props: new });
                self.st.history.close();
                if let Some(c) = cmd {
                    self.st.last_cmd = Some(c);
                }
            }
            CharTarget::Ranges(r) => {
                let run = |ed: &mut Editor| ed.map_run_props(&r, f);
                match cmd {
                    Some(c) => self.repeatable(label, c, run),
                    None => self.command(label, run),
                }
            }
        }
    }

    /// Resolved run formatting of every span (and flagged mark) in the target.
    fn target_resolved(&self) -> Vec<ResolvedRun> {
        let story = self.sel.focus.story;
        match self.char_target() {
            CharTarget::Pending => {
                let ctx = self.ctx_at(story, &self.sel.focus.path);
                vec![ctx.resolve(&self.doc, &self.caret_props())]
            }
            CharTarget::Ranges(ranges) => {
                let mut out = Vec::new();
                for (path, s, e, mark) in ranges {
                    let ctx = self.ctx_at(story, &path);
                    let Some(p) = self.doc.paragraph(story, &path) else {
                        continue;
                    };
                    for (r, span) in p.spans_with_ranges() {
                        if r.end > s && r.start < e {
                            out.push(ctx.resolve(&self.doc, &span.props));
                        }
                    }
                    if mark && (p.is_empty() || s == e) {
                        out.push(ctx.resolve(&self.doc, &p.mark));
                    }
                }
                if out.is_empty() {
                    let ctx = self.ctx_at(story, &self.sel.focus.path);
                    out.push(ctx.resolve(&self.doc, &self.caret_props()));
                }
                out
            }
        }
    }

    // --- character commands -------------------------------------------------------------

    pub(crate) fn toggle_impl(&mut self, t: Toggle) {
        self.sanitize_selection();
        let all_on = self.target_resolved().iter().all(|r| toggle_state(t, r));
        self.set_toggle_state(t, !all_on);
    }

    /// Apply a toggle in its absolute form (also used by Repeat).
    pub(crate) fn set_toggle_state(&mut self, t: Toggle, on: bool) {
        self.char_command(
            toggle_label(t),
            Some(RepeatCmd::Toggle(t, on)),
            &move |doc, ctx, p| apply_toggle(doc, ctx, p, t, on),
        );
    }

    pub(crate) fn set_font_impl(&mut self, family: &str) {
        let family = family.trim().to_owned();
        if family.is_empty() {
            return;
        }
        let spec = match family.as_str() {
            "+Body" => FontSpec {
                ascii_theme: Some(ThemeFont::MinorHAnsi),
                h_ansi_theme: Some(ThemeFont::MinorHAnsi),
                east_asia_theme: Some(ThemeFont::MinorEastAsia),
                cs_theme: Some(ThemeFont::MinorBidi),
                ..FontSpec::default()
            },
            "+Headings" => FontSpec {
                ascii_theme: Some(ThemeFont::MajorHAnsi),
                h_ansi_theme: Some(ThemeFont::MajorHAnsi),
                east_asia_theme: Some(ThemeFont::MajorEastAsia),
                cs_theme: Some(ThemeFont::MajorBidi),
                ..FontSpec::default()
            },
            name => FontSpec::family(name),
        };
        self.char_command(
            "Font",
            Some(RepeatCmd::Font(family.clone())),
            &move |_, _, p| {
                let mut n = p.clone();
                n.fonts = Some(spec.clone());
                n
            },
        );
    }

    pub(crate) fn set_size_impl(&mut self, pt: f32) {
        let pt = clamp_size(pt);
        self.char_command("Font Size", Some(RepeatCmd::Size(pt)), &move |_, _, p| {
            let mut n = p.clone();
            set_size_hp(&mut n, pt);
            n
        });
    }

    pub(crate) fn grow_font_impl(&mut self, grow: bool, by_one_point: bool) {
        let label = if grow { "Grow Font" } else { "Shrink Font" };
        self.char_command(
            label,
            Some(RepeatCmd::Grow(grow, by_one_point)),
            &move |doc, ctx, p| {
                let cur = ctx.resolve(doc, p).size_pt();
                let mut n = p.clone();
                set_size_hp(&mut n, step_size(cur, grow, by_one_point));
                n
            },
        );
    }

    pub(crate) fn set_color_impl(&mut self, color: Option<ColorRef>) {
        self.char_command(
            "Font Color",
            Some(RepeatCmd::Color(color)),
            &move |doc, ctx, p| {
                let mut n = p.clone();
                match color {
                    Some(c) => n.color = Some(c),
                    None => {
                        let mut probe = p.clone();
                        probe.color = None;
                        let base = ctx.resolve(doc, &probe).color;
                        n.color = base.map(|_| ColorRef::AUTO);
                    }
                }
                n
            },
        );
    }

    pub(crate) fn set_highlight_impl(&mut self, h: Option<Highlight>) {
        let h = h.filter(|h| *h != Highlight::None);
        self.char_command(
            "Highlight",
            Some(RepeatCmd::Highlight(h)),
            &move |doc, ctx, p| {
                let mut n = p.clone();
                match h {
                    Some(h) => n.highlight = Some(h),
                    None => {
                        let mut probe = p.clone();
                        probe.highlight = None;
                        let base = ctx.resolve(doc, &probe).highlight;
                        n.highlight = base.map(|_| Highlight::None);
                    }
                }
                n
            },
        );
    }

    pub(crate) fn set_underline_impl(&mut self, style: Option<UnderlineStyle>) {
        let cmd = RepeatCmd::Underline(style.clone());
        self.char_command("Underline", Some(cmd), &move |doc, ctx, p| {
            let mut n = p.clone();
            set_underline_style(
                doc,
                ctx,
                &mut n,
                style.clone().unwrap_or(UnderlineStyle::None),
            );
            n
        });
    }

    pub(crate) fn apply_run_props_impl(&mut self, f: &dyn Fn(&mut RunProps)) {
        self.sanitize_selection();
        // Remember the change of the first affected span for Repeat.
        let first = match self.char_target() {
            CharTarget::Pending => self.caret_props(),
            CharTarget::Ranges(r) => r
                .first()
                .and_then(|(path, s, _, _)| {
                    let p = self.doc.paragraph(self.sel.focus.story, path)?;
                    let i = p.span_index_at(*s)?;
                    Some((*p.spans.get(i)?.props).clone())
                })
                .unwrap_or_else(|| self.caret_props()),
        };
        let mut changed = first.clone();
        f(&mut changed);
        let cmd = RepeatCmd::RunPatch(Box::new((first, changed)));
        self.char_command("Font", Some(cmd), &|_, _, p| {
            let mut n = p.clone();
            f(&mut n);
            n
        });
    }

    pub(crate) fn clear_formatting_impl(&mut self, include_paragraph: bool) {
        let label = if include_paragraph {
            "Clear Formatting"
        } else {
            "Reset Character"
        };
        let cmd = RepeatCmd::ClearFormatting(include_paragraph);
        if !include_paragraph {
            self.char_command(label, Some(cmd), &|_, _, p| cleared_run(p, false));
            return;
        }
        self.sanitize_selection();
        let target = self.char_target();
        let paras = self.selected_paragraphs();
        let pending = matches!(target, CharTarget::Pending);
        self.repeatable(label, cmd, |ed| {
            if let CharTarget::Ranges(r) = &target {
                ed.map_run_props(r, &|_, _, p| cleared_run(p, true));
            }
            let story = ed.sel.focus.story;
            for path in &paras {
                if let Some(p) = ed.para_mut(story, path) {
                    let extra = p
                        .props
                        .extra
                        .iter()
                        .filter(|x| {
                            x.after
                                .as_deref()
                                .is_some_and(|a| a.starts_with(aw_docx::conv::WRAP_PREFIX))
                        })
                        .cloned()
                        .collect();
                    p.props = ParaProps {
                        section: p.props.section.take(),
                        extra,
                        ..ParaProps::default()
                    };
                    let mark = cleared_run(&p.mark, true);
                    if mark != *p.mark {
                        p.mark = Arc::new(mark);
                    }
                }
            }
        });
        if pending {
            let props = cleared_run(&self.caret_props(), true);
            let inherited = (*self.inherited_attrs(&self.sel.focus).props).clone();
            self.st.pending = (props != inherited).then_some(Pending { props });
        }
    }

    // --- case -----------------------------------------------------------------------------

    /// Target of a case change: the selection, or the word at/just before the caret.
    fn case_ranges(&self) -> Vec<(BlockPath, u32, u32)> {
        if !self.sel.is_caret() {
            return self.selected_ranges();
        }
        let pos = &self.sel.focus;
        let Some(p) = self.para_at(pos) else {
            return Vec::new();
        };
        let o = pos.offset as usize;
        let w = word_around_caret(&p.text, o).or_else(|| {
            // The word ending at the caret, else the one starting there.
            let before = units::prev_grapheme(&p.text, o);
            [before, o].into_iter().find_map(|at| {
                units::unit_at(&p.text, at)
                    .filter(|u| p.text[u.clone()].chars().any(units::is_word_char))
            })
        });
        match w {
            Some(w) => {
                let end = w.start
                    + p.text[w.clone()]
                        .trim_end_matches(units::is_space_char)
                        .len();
                vec![(pos.path.clone(), w.start as u32, end as u32)]
            }
            None => Vec::new(),
        }
    }

    pub(crate) fn change_case_impl(&mut self, c: CaseChange) {
        self.sanitize_selection();
        let ranges = self.case_ranges();
        if ranges.is_empty() {
            return;
        }
        let story = self.sel.focus.story;
        let text: String = ranges
            .iter()
            .filter_map(|(path, s, e)| {
                let p = self.doc.paragraph(story, path)?;
                p.text.get(*s as usize..*e as usize).map(str::to_owned)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mode = match c {
            CaseChange::Cycle => match case_state(&text) {
                CaseState::NoLetters => return,
                CaseState::Upper => CaseChange::Lower,
                CaseState::Mixed => CaseChange::Upper,
                CaseState::Lower => {
                    let chars: Vec<char> = text.chars().collect();
                    let sentence = chars
                        .windows(2)
                        .any(|w| is_terminator(w[0]) && w[1].is_whitespace());
                    if sentence {
                        CaseChange::Sentence
                    } else {
                        CaseChange::Title
                    }
                }
            },
            other => other,
        };
        let sel = self.sel.clone();
        self.repeatable("Change Case", RepeatCmd::Case(c), |ed| {
            let mut deltas: Vec<(BlockPath, u32, i64)> = Vec::new();
            for (path, s, e) in &ranges {
                let Some(p) = ed.doc.paragraph(story, path) else {
                    continue;
                };
                let word_starts: Vec<usize> =
                    units::word_units(&p.text).iter().map(|u| u.start).collect();
                let sentence_starts: Vec<usize> = units::sentence_ranges(&p.text)
                    .iter()
                    .map(|r| r.start)
                    .collect();
                let text = p.text.clone();
                let old_len = p.len();
                let first_letter_after = |starts: &[usize], at: usize| -> bool {
                    // `at` is the first letter at or after the nearest unit start before
                    // it (`starts` is sorted; an earlier start cannot qualify when the
                    // nearest one does not, so one check per character is enough).
                    let i = starts.partition_point(|&st| st <= at);
                    i > 0 && {
                        let st = starts[i - 1];
                        text[st..at].chars().all(|ch| !ch.is_alphanumeric())
                    }
                };
                if let Some(p) = ed.para_mut(story, path) {
                    ops::transform_chars(p, *s, *e, |at, ch| match mode {
                        CaseChange::Upper => upper(ch),
                        CaseChange::Lower => lower(ch),
                        CaseChange::Toggle => {
                            if ch.is_uppercase() {
                                lower(ch)
                            } else if ch.is_lowercase() {
                                upper(ch)
                            } else {
                                ch.to_string()
                            }
                        }
                        CaseChange::Title => {
                            if first_letter_after(&word_starts, at) {
                                upper(ch)
                            } else {
                                lower(ch)
                            }
                        }
                        CaseChange::Sentence | CaseChange::Cycle => {
                            if first_letter_after(&sentence_starts, at) {
                                upper(ch)
                            } else {
                                lower(ch)
                            }
                        }
                    });
                    deltas.push((path.clone(), *e, p.len() as i64 - old_len as i64));
                }
            }
            // Keep the selection over the changed text.
            let fix = |pos: &DocPos| -> DocPos {
                match deltas
                    .iter()
                    .find(|(p, e, _)| *p == pos.path && pos.offset >= *e)
                {
                    Some((_, _, d)) => pos.with_offset((pos.offset as i64 + d).max(0) as u32),
                    None => pos.clone(),
                }
            };
            ed.sel.anchor = fix(&sel.anchor);
            ed.sel.focus = fix(&sel.focus);
        });
    }

    // --- styles -------------------------------------------------------------------------

    /// Style id for an id or built-in name (adding the built-in on first use).
    pub(crate) fn resolve_style_id(&mut self, style: &str) -> Option<String> {
        if self.doc.styles.get(style).is_some() {
            return Some(style.to_owned());
        }
        let id = self.doc.ensure_builtin_style(style);
        self.doc.styles.get(&id).map(|s| s.id.clone())
    }

    pub(crate) fn apply_style_impl(&mut self, style: &str) {
        self.sanitize_selection();
        let name = style.to_owned();
        self.repeatable("Style", RepeatCmd::Style(name.clone()), |ed| {
            let Some(id) = ed.resolve_style_id(&name) else {
                return;
            };
            let Some(kind) = ed.doc.styles.get(&id).map(|s| s.kind) else {
                return;
            };
            let story = ed.sel.focus.story;
            match kind {
                StyleKind::Paragraph => {
                    // A partial selection inside one paragraph gets a linked style's
                    // character half.
                    let (s, e) = ed.range();
                    let partial = !ed.sel.is_caret()
                        && s.path == e.path
                        && ed
                            .para_at(&s)
                            .is_some_and(|p| s.offset > 0 || e.offset < p.len());
                    let link = ed
                        .doc
                        .styles
                        .get(&id)
                        .and_then(|st| st.link.clone())
                        .filter(|l| {
                            ed.doc
                                .styles
                                .get(l)
                                .is_some_and(|ls| ls.kind == StyleKind::Character)
                        });
                    if partial && let Some(link) = link {
                        let r = vec![(s.path.clone(), s.offset, e.offset, false)];
                        ed.map_run_props(&r, &|_, _, p| {
                            let mut n = p.clone();
                            n.style = Some(link.clone());
                            n
                        });
                        return;
                    }
                    let normal = ed.doc.styles.normal_id().map(str::to_owned);
                    let value = (Some(&id) != normal.as_ref()).then(|| id.clone());
                    for path in ed.selected_paragraphs() {
                        if let Some(p) = ed.para_mut(story, &path) {
                            p.props.style = value.clone();
                        }
                    }
                }
                StyleKind::Character => {
                    let set = |_: &Document, _: &Ctx, p: &RunProps| {
                        let mut n = p.clone();
                        n.style = Some(id.clone());
                        n
                    };
                    match ed.char_target() {
                        CharTarget::Ranges(r) => ed.map_run_props(&r, &set),
                        CharTarget::Pending => {
                            let props = set(&ed.doc, &Ctx::default(), &ed.caret_props());
                            ed.st.pending = Some(Pending { props });
                        }
                    }
                }
                StyleKind::Table => {
                    if let Some(tp) = ed.sel.focus.path.table_path()
                        && let Some(st) = ed.doc.story_mut(story)
                        && let Some(t) = crate::tree::table_mut(st, &tp)
                    {
                        t.props.style = Some(id.clone());
                    }
                }
                StyleKind::Numbering => {}
            }
        });
    }

    // --- paragraph commands ---------------------------------------------------------------

    /// Apply `f` to the properties of every selected paragraph (section breaks kept).
    pub(crate) fn map_para_props(&mut self, f: &dyn Fn(&Document, &Ctx, &ParaProps) -> ParaProps) {
        let story = self.sel.focus.story;
        for path in self.selected_paragraphs() {
            let ctx = self.ctx_at(story, &path);
            let Some(p) = self.doc.paragraph(story, &path) else {
                continue;
            };
            let mut new = f(&self.doc, &ctx, &p.props);
            new.section = p.props.section.clone();
            if new != p.props
                && let Some(p) = self.para_mut(story, &path)
            {
                p.props = new;
            }
        }
    }

    pub(crate) fn set_alignment_impl(&mut self, jc: Justify) {
        self.sanitize_selection();
        self.repeatable("Paragraph Formatting", RepeatCmd::Align(jc), |ed| {
            ed.map_para_props(&|doc, ctx, p| {
                let mut probe = p.clone();
                probe.jc = None;
                probe.jc_raw = None;
                let base = doc.resolve_para(&probe, ctx.table_style.as_deref()).jc;
                let mut n = p.clone();
                n.jc_raw = None;
                n.jc = (base != jc).then_some(jc);
                n
            });
        });
    }

    pub(crate) fn apply_para_props_impl(&mut self, f: &dyn Fn(&mut ParaProps)) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let first = self
            .selected_paragraphs()
            .first()
            .and_then(|p| self.doc.paragraph(story, p))
            .map(|p| p.props.clone())
            .unwrap_or_default();
        let mut changed = first.clone();
        f(&mut changed);
        let cmd = RepeatCmd::ParaPatch(Box::new((first, changed)));
        self.repeatable("Paragraph Formatting", cmd, |ed| {
            ed.map_para_props(&|_, _, p| {
                let mut n = p.clone();
                f(&mut n);
                n
            });
        });
    }

    pub(crate) fn indent_impl(&mut self, increase: bool) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let paras = self.selected_paragraphs();
        let lists: Vec<BlockPath> = paras
            .iter()
            .filter(|p| self.list_numbering(story, p).is_some())
            .cloned()
            .collect();
        let step = self.doc.default_tab_stop().max(1);
        let label = if increase {
            "Increase Indent"
        } else {
            "Decrease Indent"
        };
        self.repeatable(label, RepeatCmd::Indent(increase), |ed| {
            ed.shift_levels(story, &lists, if increase { 1 } else { -1 });
            for path in paras.iter().filter(|p| !lists.contains(p)) {
                let ctx = ed.ctx_at(story, path);
                let Some(p) = ed.doc.paragraph(story, path) else {
                    continue;
                };
                let left = ed
                    .doc
                    .resolve_para(&p.props, ctx.table_style.as_deref())
                    .ind_left;
                let new = if increase {
                    next_indent_stop(left, step)
                } else if left <= 0 {
                    continue;
                } else {
                    prev_indent_stop(left, step)
                };
                if let Some(p) = ed.para_mut(story, path) {
                    p.props.ind_left = Some(new);
                }
            }
        });
    }

    // --- format painter ---------------------------------------------------------------------

    pub(crate) fn copy_format_impl(&mut self, sticky: bool) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let (start, end) = self.range();
        let (run, para) = if self.sel.is_caret() {
            let run = (*self.inherited_attrs(&start).props).clone();
            let para = self.para_at(&start).map(|p| p.props.clone());
            (run, para)
        } else {
            let p = self.para_at(&start);
            let run = p
                .and_then(|p| {
                    if start.offset >= p.len() {
                        return Some((*p.mark).clone());
                    }
                    let i = p.span_index_at(start.offset)?;
                    Some((*p.spans.get(i)?.props).clone())
                })
                .unwrap_or_default();
            let para = self
                .covers_whole_paragraph(&start, &end)
                .then(|| p.map(|p| p.props.clone()))
                .flatten();
            (run, para)
        };
        let para = para.map(|mut p| {
            p.section = None;
            p
        });
        let _ = story;
        self.st.painter = Some(Painter { run, para, sticky });
    }

    pub(crate) fn paste_format_impl(&mut self) -> bool {
        let Some(painter) = self.st.painter.clone() else {
            return false;
        };
        self.sanitize_selection();
        let (start, end) = self.range();
        let whole_paragraphs = !self.sel.is_caret() && self.covers_whole_paragraph(&start, &end);
        let run = painter.run.clone();
        let para = painter.para.clone();
        let target = self.char_target();
        let story = self.sel.focus.story;
        self.command("Format Painter", |ed| {
            match &target {
                CharTarget::Ranges(r) => ed.map_run_props(r, &|_, _, _| run.clone()),
                CharTarget::Pending => ed.st.pending = Some(Pending { props: run.clone() }),
            }
            if let Some(pp) = &para
                && whole_paragraphs
            {
                for path in ed.selected_paragraphs() {
                    if let Some(p) = ed.para_mut(story, &path) {
                        let section = p.props.section.take();
                        p.props = pp.clone();
                        p.props.section = section;
                    }
                }
            }
        });
        if !painter.sticky {
            self.st.painter = None;
        }
        self.st.painter.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grow_and_shrink_steps() {
        let grow = |pt| step_size(pt, true, false);
        let shrink = |pt| step_size(pt, false, false);
        assert_eq!(grow(11.0), 12.0);
        assert_eq!(grow(12.0), 14.0);
        assert_eq!(grow(10.0), 10.5);
        assert_eq!(grow(10.5), 11.0);
        assert_eq!(grow(11.5), 12.0);
        assert_eq!(grow(72.0), 80.0);
        assert_eq!(grow(80.0), 90.0);
        assert_eq!(grow(75.0), 80.0);
        assert_eq!(grow(5.0), 6.0);
        assert_eq!(grow(7.5), 8.0);
        assert_eq!(grow(1638.0), 1638.0);
        assert_eq!(grow(1635.0), 1638.0);
        assert_eq!(shrink(12.0), 11.0);
        assert_eq!(shrink(11.0), 10.5);
        assert_eq!(shrink(8.0), 7.0);
        assert_eq!(shrink(1.0), 1.0);
        assert_eq!(shrink(80.0), 72.0);
        assert_eq!(shrink(75.0), 72.0);
        assert_eq!(shrink(90.0), 80.0);
        assert_eq!(shrink(13.0), 12.0);
        assert_eq!(step_size(11.0, true, true), 12.0);
        assert_eq!(step_size(1.0, false, true), 1.0);
        assert_eq!(step_size(f32::NAN, true, false), 12.0);
        assert_eq!(clamp_size(10.3), 10.5);
        assert_eq!(clamp_size(99999.0), 1638.0);
    }

    #[test]
    fn case_states() {
        assert_eq!(case_state("hello world"), CaseState::Lower);
        assert_eq!(case_state("HELLO"), CaseState::Upper);
        assert_eq!(case_state("Hello"), CaseState::Mixed);
        assert_eq!(case_state("123"), CaseState::NoLetters);
    }

    #[test]
    fn cleared_run_keeps_language_and_highlight() {
        let p = RunProps {
            bold: Some(true),
            lang: Some("de-DE".into()),
            highlight: Some(Highlight::Yellow),
            style: Some("Strong".into()),
            ..RunProps::default()
        };
        let c = cleared_run(&p, true);
        assert_eq!(c.lang.as_deref(), Some("de-DE"));
        assert_eq!(c.highlight, Some(Highlight::Yellow));
        assert!(c.bold.is_none() && c.style.is_none());
        assert!(cleared_run(&p, false).highlight.is_none());
    }

    #[test]
    fn patches_copy_changed_fields_only() {
        let old = RunProps::default();
        let new = RunProps {
            italic: Some(true),
            ..RunProps::default()
        };
        let mut t = RunProps {
            bold: Some(true),
            ..RunProps::default()
        };
        patch_run(&mut t, &old, &new);
        assert_eq!((t.bold, t.italic), (Some(true), Some(true)));
        let mut pp = ParaProps::default();
        patch_para(
            &mut pp,
            &ParaProps::default(),
            &ParaProps {
                jc: Some(Justify::Center),
                ..ParaProps::default()
            },
        );
        assert_eq!(pp.jc, Some(Justify::Center));
    }
}
