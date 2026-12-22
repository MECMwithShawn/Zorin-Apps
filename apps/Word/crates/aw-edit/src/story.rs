//! Sections, section breaks, headers/footers, page numbers and switching stories.

use std::sync::Arc;

use aw_model::{
    Block, BlockPath, DocPos, FieldKind, HdrFtrKind, HdrFtrRef, HeaderFooter, HfId, HfType,
    InlineObject, Justify, ParaProps, Paragraph, SectionProps, SectionStart, Selection, Story,
    StoryId,
};

use crate::Editor;
use crate::ops;
use crate::tree::blocks_mut;

/// Where a section's properties live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SectionLoc {
    /// The section-break paragraph at this top-level body index.
    Break(usize),
    /// `Document::final_section`.
    Final,
}

/// Field code Word's page-number gallery writes.
pub(crate) const PAGE_FIELD_INSTR: &str = " PAGE   \\* MERGEFORMAT ";

impl Editor {
    /// The section containing top-level body block `top`.
    pub(crate) fn section_loc(&self, top: usize) -> SectionLoc {
        let sections = self.doc.sections();
        let n = sections.len();
        for (i, (end, _)) in sections.iter().enumerate() {
            if *end >= top && i + 1 < n {
                return SectionLoc::Break(*end);
            }
        }
        SectionLoc::Final
    }

    /// Index into `Document::sections()` of a location.
    fn section_index(&self, loc: SectionLoc) -> usize {
        let sections = self.doc.sections();
        match loc {
            SectionLoc::Final => sections.len() - 1,
            SectionLoc::Break(b) => sections.iter().position(|(e, _)| *e == b).unwrap_or(0),
        }
    }

    pub(crate) fn section_props(&self, loc: SectionLoc) -> SectionProps {
        match loc {
            SectionLoc::Final => self.doc.final_section.clone(),
            SectionLoc::Break(b) => self
                .doc
                .body
                .paragraph(&BlockPath::top(b))
                .and_then(|p| p.props.section.as_deref().cloned())
                .unwrap_or_else(|| self.doc.final_section.clone()),
        }
    }

    pub(crate) fn section_props_mut(&mut self, loc: SectionLoc) -> Option<&mut SectionProps> {
        match loc {
            SectionLoc::Final => Some(&mut self.doc.final_section),
            SectionLoc::Break(b) => {
                let p = self.doc.body.paragraph_mut(&BlockPath::top(b))?;
                p.props.section.as_deref_mut()
            }
        }
    }

    /// The body block a position belongs to (stories other than the body map to the
    /// first section using them, notes to the final section).
    fn body_top_of(&self, pos: &DocPos) -> Option<usize> {
        match pos.story {
            StoryId::Body => Some(pos.path.top_index()),
            StoryId::HeaderFooter(id) => {
                let sections = self.doc.sections();
                sections
                    .iter()
                    .find(|(_, s)| s.headers.iter().chain(s.footers.iter()).any(|r| r.id == id))
                    .map(|(e, _)| *e)
            }
            _ => None,
        }
    }

    /// Section properties at a position.
    pub(crate) fn section_props_at(&self, pos: &DocPos) -> SectionProps {
        match self.body_top_of(pos) {
            Some(top) => self.section_props(self.section_loc(top)),
            None => self.doc.final_section.clone(),
        }
    }

    pub(crate) fn current_section_impl(&self) -> SectionProps {
        let pos = self.clamp_pos(&self.sel.focus);
        self.section_props_at(&pos)
    }

    /// Sections the selection touches.
    fn selected_sections(&self) -> Vec<SectionLoc> {
        let (s, e) = self.range();
        let a = self.body_top_of(&s);
        let b = self.body_top_of(&e);
        match (a, b) {
            (Some(a), Some(b)) => {
                // One pass over the section list (not one per selected block).
                let sections = self.doc.sections();
                let n = sections.len();
                let index_of = |top: usize| {
                    sections[..n - 1]
                        .iter()
                        .position(|(end, _)| *end >= top)
                        .unwrap_or(n - 1)
                };
                (index_of(a.min(b))..=index_of(a.max(b)))
                    .map(|i| {
                        if i + 1 < n {
                            SectionLoc::Break(sections[i].0)
                        } else {
                            SectionLoc::Final
                        }
                    })
                    .collect()
            }
            _ => vec![SectionLoc::Final],
        }
    }

    pub(crate) fn apply_section_props_impl(&mut self, f: &dyn Fn(&mut SectionProps)) {
        self.sanitize_selection();
        let locs = self.selected_sections();
        let count = self.doc.headers_footers.len();
        self.command("Page Setup", |ed| {
            for loc in locs {
                if let Some(s) = ed.section_props_mut(loc) {
                    f(s);
                    // References must keep pointing at existing parts.
                    s.headers.retain(|r| (r.id.0 as usize) < count);
                    s.footers.retain(|r| (r.id.0 as usize) < count);
                }
            }
        });
    }

    /// Layout > Breaks > Section Break at the caret (body text outside tables only).
    pub(crate) fn insert_section_break(&mut self, start: SectionStart) {
        if self.sel.focus.story != StoryId::Body || self.sel.focus.path.table_path().is_some() {
            return;
        }
        self.delete_selection_raw(false);
        let pos = self.sel.focus.clone();
        if pos.path.table_path().is_some() {
            return;
        }
        let top = pos.path.top_index();
        let loc = self.section_loc(top);
        let current = self.section_props(loc);
        let Some(second) = ops::split_paragraph(&mut self.doc.body, &pos.path, pos.offset) else {
            return;
        };
        if let Some(p) = self.para_mut(StoryId::Body, &pos.path) {
            p.props.section = Some(Box::new(current));
        }
        // The section after the new break starts the requested way; its properties stay
        // where they were (one block later when that was a break paragraph).
        let later = match loc {
            SectionLoc::Final => SectionLoc::Final,
            SectionLoc::Break(b) => SectionLoc::Break(b + 1),
        };
        if let Some(s) = self.section_props_mut(later) {
            s.start = start;
        }
        self.sel = Selection::caret(DocPos::new(StoryId::Body, second, 0));
    }

    /// The header/footer of `kind` in effect for the caret's section, creating it (in
    /// the first section, so later sections inherit it) when no section up to the
    /// caret's defines one. Turns on Different First Page / Odd & Even for those kinds.
    fn header_footer_for_caret(&mut self, footer: bool, kind: HdrFtrKind) -> HfId {
        let body_pos = if self.sel.focus.story == StoryId::Body {
            self.sel.focus.clone()
        } else {
            self.st
                .body_sel
                .as_ref()
                .map(|s| s.focus.clone())
                .unwrap_or_else(|| self.doc.start_pos())
        };
        let top = self.body_top_of(&body_pos).unwrap_or(0);
        let loc = self.section_loc(top);
        let k = self.section_index(loc);
        let count = self.doc.headers_footers.len();
        let found = {
            let sections = self.doc.sections();
            (0..=k.min(sections.len() - 1)).rev().find_map(|j| {
                let s = sections[j].1;
                let r = if footer {
                    s.footer_ref(kind)
                } else {
                    s.header_ref(kind)
                };
                r.filter(|id| (id.0 as usize) < count)
            })
        };
        let id = match found {
            Some(id) => id,
            None => {
                let style_name = if footer { "footer" } else { "header" };
                let style = self.doc.ensure_builtin_style(style_name);
                let para = Paragraph::new(ParaProps {
                    style: Some(style),
                    ..ParaProps::default()
                });
                self.doc.headers_footers.push(HeaderFooter {
                    kind: if footer {
                        HfType::Footer
                    } else {
                        HfType::Header
                    },
                    story: Story::from_blocks(vec![Block::Paragraph(para)]),
                    part_name: None,
                    root_attrs: Vec::new(),
                });
                let id = HfId((self.doc.headers_footers.len() - 1) as u32);
                let first_loc = match self.doc.sections().first() {
                    Some((e, _)) if self.doc.sections().len() > 1 => SectionLoc::Break(*e),
                    _ => SectionLoc::Final,
                };
                if let Some(s) = self.section_props_mut(first_loc) {
                    let refs = if footer {
                        &mut s.footers
                    } else {
                        &mut s.headers
                    };
                    refs.retain(|r| r.kind != kind);
                    refs.push(HdrFtrRef { kind, id });
                }
                id
            }
        };
        match kind {
            HdrFtrKind::First => {
                if let Some(s) = self.section_props_mut(loc)
                    && !s.title_page
                {
                    s.title_page = true;
                }
            }
            HdrFtrKind::Even => {
                if !self.doc.settings.even_and_odd_headers {
                    Arc::make_mut(&mut self.doc.settings).even_and_odd_headers = true;
                }
            }
            HdrFtrKind::Default => {}
        }
        id
    }

    pub(crate) fn edit_header_footer_impl(&mut self, footer: bool, kind: HdrFtrKind) -> StoryId {
        self.sanitize_selection();
        let label = if footer { "Footer" } else { "Header" };
        let id = self.command(label, |ed| ed.header_footer_for_caret(footer, kind));
        let story = StoryId::HeaderFooter(id);
        self.enter_story_impl(story);
        story
    }

    pub(crate) fn insert_page_number_impl(&mut self, footer: bool, jc: Justify) {
        self.sanitize_selection();
        // One undo record: creating the header/footer and the page number.
        self.command("Page Number", |ed| {
            if ed.sel.focus.story == StoryId::Body {
                ed.st.body_sel = Some(ed.sel.clone());
            }
            let id = ed.header_footer_for_caret(footer, HdrFtrKind::Default);
            let story = StoryId::HeaderFooter(id);
            let style = ed
                .doc
                .ensure_builtin_style(if footer { "footer" } else { "header" });
            let Some(hf) = ed.doc.headers_footers.get_mut(id.0 as usize) else {
                return;
            };
            let st = &mut hf.story;
            let reuse = st.blocks.len() == 1
                && st
                    .paragraph(&BlockPath::top(0))
                    .is_some_and(Paragraph::is_empty);
            let idx = if reuse {
                0
            } else {
                let at = if footer { st.blocks.len() } else { 0 };
                if let Some(mut b) = blocks_mut(st, &[]) {
                    b.insert(
                        at,
                        Block::Paragraph(Paragraph::new(ParaProps {
                            style: Some(style.clone()),
                            ..ParaProps::default()
                        })),
                    );
                }
                at
            };
            let path = BlockPath::top(idx);
            let mut probe = st
                .paragraph(&path)
                .map(|p| p.props.clone())
                .unwrap_or_default();
            probe.jc = None;
            let base = ed.doc.resolve_para(&probe, None).jc;
            if let Some(p) = ed.para_mut(story, &path) {
                p.props.jc = (base != jc).then_some(jc);
                p.props.jc_raw = None;
            }
            ed.sel = Selection::caret(DocPos::new(story, path.clone(), 0));
            ed.insert_object_here(InlineObject::Field {
                kind: FieldKind::Page,
                instr: PAGE_FIELD_INSTR.to_owned(),
                cached: "1".to_owned(),
                simple: false,
            });
        });
    }

    pub(crate) fn enter_story_impl(&mut self, story: StoryId) {
        self.sanitize_selection();
        if self.doc.story(story).is_none() || story == self.sel.focus.story {
            return;
        }
        self.caret_moved();
        self.st.goal_x = None;
        self.st.unit_anchor = None;
        if self.sel.focus.story == StoryId::Body {
            self.st.body_sel = Some(self.sel.clone());
        }
        if story == StoryId::Body {
            self.sel = self
                .st
                .body_sel
                .take()
                .unwrap_or_else(|| Selection::caret(self.doc.start_pos()));
        } else {
            if let Some(s) = self.doc.story_mut(story)
                && s.blocks.is_empty()
            {
                ops::fix_story(s);
            }
            self.sel = Selection::caret(self.story_start(story));
        }
        self.sanitize_selection();
    }
}
