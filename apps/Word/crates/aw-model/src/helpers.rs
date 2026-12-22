//! Shared document helpers: built-in styles on demand, style names, outline levels,
//! invariant checks.

use std::sync::Arc;

use crate::doc::{Block, Document, Paragraph, Story};
use crate::resolve::effective_para_style;
use crate::style::{Style, StyleSheet};
use crate::template::{builtin_name_for_id, builtin_style, header_footer_tabs};
use crate::units::Twips;

/// Word's `w:defaultTabStop` when a file does not give a usable one (0.5").
pub const DEFAULT_TAB_STOP: Twips = 720;

impl Document {
    /// Id of the style named `name` (case-insensitive `w:name`, so localised ids are
    /// found), adding the built-in definition on first use. Built-in lookups also accept
    /// Word's English id ("Heading4") and UI name ("Comment Text").
    ///
    /// Adding copies the style sheet only if it is shared (`Arc::make_mut`) and also adds
    /// the styles it refers to (`basedOn`, `next`, `link`, e.g. "Heading 4 Char"), reusing
    /// the document's own styles where they exist. Header and Footer get centre/right tab
    /// stops for this document's text width. A name that is neither present nor built-in
    /// adds nothing and returns `name` with everything but ASCII letters and digits
    /// removed (the id Word would generate).
    pub fn ensure_builtin_style(&mut self, name: &str) -> String {
        if let Some(s) = self.styles.by_name(name.trim()) {
            return s.id.clone();
        }
        let Some(def) = builtin_style(name) else {
            return synthesize_id(name);
        };
        if let Some(s) = self.styles.by_name(&def.name) {
            return s.id.clone();
        }
        let text_width = self.final_section.text_width();
        add_builtin(Arc::make_mut(&mut self.styles), def, text_width, 0)
    }

    /// Display name of the style with id `id` as Word's UI shows it ("Heading 1",
    /// "TOC 2"); the id itself when there is no such style.
    pub fn paragraph_style_name(&self, id: &str) -> String {
        self.styles
            .get(id)
            .map(Style::display_name)
            .unwrap_or_else(|| id.to_owned())
    }

    /// Heading level 1..=9 of a paragraph (outline level + 1) from its direct
    /// `w:outlineLvl` or its paragraph style chain; `None` for body text (including an
    /// explicit outline level 9, as TOC Heading uses).
    pub fn heading_level(&self, para: &Paragraph) -> Option<u8> {
        let lvl = para.props.outline_lvl.or_else(|| {
            let style = effective_para_style(&self.styles, para.props.style.as_deref())?;
            self.styles
                .chain(&style.id)
                .iter()
                .find_map(|s| s.para.outline_lvl)
        })?;
        (lvl < 9).then_some(lvl + 1)
    }

    /// `w:defaultTabStop` in twips (720 when the file's value is missing or not positive).
    pub fn default_tab_stop(&self) -> Twips {
        match self.settings.default_tab_stop {
            t if t > 0 => t,
            _ => DEFAULT_TAB_STOP,
        }
    }

    /// Check the model invariants every crate relies on: each paragraph passes
    /// [`Paragraph::check`], the body is not empty, every table row has cells and every
    /// cell ends with a paragraph. The error names the story and block path.
    pub fn check(&self) -> Result<(), String> {
        if self.body.blocks.is_empty() {
            return Err("body has no blocks".into());
        }
        check_story(&self.body, "body")?;
        for (i, hf) in self.headers_footers.iter().enumerate() {
            check_story(&hf.story, &format!("header/footer {i}"))?;
        }
        for n in &self.footnotes {
            check_story(&n.story, &format!("footnote {}", n.id.0))?;
        }
        for n in &self.endnotes {
            check_story(&n.story, &format!("endnote {}", n.id.0))?;
        }
        Ok(())
    }
}

fn check_blocks<'a>(
    blocks: impl Iterator<Item = &'a Block>,
    path: &mut Vec<u32>,
    story: &str,
) -> Result<(), String> {
    for (i, b) in blocks.enumerate() {
        path.push(i as u32);
        match b {
            Block::Paragraph(p) => p.check().map_err(|e| format!("{story} {path:?}: {e}"))?,
            Block::Table(t) => {
                if t.rows.is_empty() {
                    return Err(format!("{story} {path:?}: table has no rows"));
                }
                for (ri, row) in t.rows.iter().enumerate() {
                    if row.cells.is_empty() {
                        return Err(format!("{story} {path:?}: row {ri} has no cells"));
                    }
                    for (ci, cell) in row.cells.iter().enumerate() {
                        path.extend([ri as u32, ci as u32]);
                        if !matches!(cell.blocks.last(), Some(Block::Paragraph(_))) {
                            return Err(format!(
                                "{story} {path:?}: cell does not end with a paragraph"
                            ));
                        }
                        check_blocks(cell.blocks.iter(), path, story)?;
                        path.truncate(path.len() - 2);
                    }
                }
            }
            Block::Opaque(_) => {}
        }
        path.pop();
    }
    Ok(())
}

fn check_story(story: &Story, name: &str) -> Result<(), String> {
    check_blocks(story.blocks.iter().map(|b| &**b), &mut Vec::new(), name)
}

/// The id Word generates from a style name: ASCII letters and digits only.
fn synthesize_id(name: &str) -> String {
    let id: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    if id.is_empty() {
        "Style".to_owned()
    } else {
        id
    }
}

/// `base`, or `base` + the first number that makes it unique in `sheet`.
fn unique_style_id(sheet: &StyleSheet, base: &str) -> String {
    if sheet.get(base).is_none() {
        return base.to_owned();
    }
    (1u32..)
        .map(|n| format!("{base}{n}"))
        .find(|id| sheet.get(id).is_none())
        .unwrap_or_else(|| base.to_owned())
}

/// Add built-in `def` (and, recursively, the built-ins it refers to) to `sheet`;
/// returns the id it was added under.
fn add_builtin(sheet: &mut StyleSheet, mut def: Style, text_width: Twips, depth: u32) -> String {
    let builtin_id = def.id.clone();
    let id = unique_style_id(sheet, &builtin_id);
    def.id = id.clone();
    if def.is_default && sheet.default_of(def.kind).is_some() {
        def.is_default = false;
    }
    if def.name == "header" || def.name == "footer" {
        def.para.tabs = Some(header_footer_tabs(text_width));
    }
    let refs = [def.based_on.take(), def.next.take(), def.link.take()];
    // Push before resolving references so a link back to this style finds it.
    sheet.styles.push(def);

    let resolve = |sheet: &mut StyleSheet, r: Option<String>| -> Option<String> {
        let r = r?;
        if r == builtin_id {
            return Some(id.clone());
        }
        let name = builtin_name_for_id(&r)?;
        if let Some(s) = sheet.by_name(name) {
            return Some(s.id.clone());
        }
        if depth > 8 {
            return None;
        }
        let dep = builtin_style(name)?;
        Some(add_builtin(sheet, dep, text_width, depth + 1))
    };
    let [based_on, next, link] = refs;
    let based_on = resolve(sheet, based_on);
    let next = resolve(sheet, next);
    let link = resolve(sheet, link);
    if let Some(s) = sheet.get_mut(&id) {
        s.based_on = based_on;
        s.next = next;
        s.link = link;
    }
    id
}
