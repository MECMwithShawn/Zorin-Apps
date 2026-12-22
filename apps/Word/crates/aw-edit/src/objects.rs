//! Inline objects: pictures, hyperlinks and fields.

use std::sync::Arc;

use aw_model::{
    BlockPath, CH_OBJECT, DocPos, FieldKind, Hyperlink, InlineImage, InlineObject, RunProps,
    Selection, pt_to_emu,
};

use crate::Editor;
use crate::core::RepeatCmd;
use crate::ops::{self, SpanAttrs};

/// Largest picture side (22 inches, Word's limit) in points.
const MAX_PICTURE_PT: f32 = 1584.0;

/// Normalised picture extension ("JPG" -> "jpeg").
fn normalize_ext(ext: &str) -> String {
    let e = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        "jpg" | "jpe" | "jfif" => "jpeg".to_owned(),
        "tif" => "tiff".to_owned(),
        _ => e,
    }
}

/// A selection made into a link without the spaces at its end: a word selection
/// (double-click, Ctrl+Shift+Left) carries the space after the word, which Word keeps
/// outside the link (Text to display shows the word alone, and a new display text
/// replaces the word, not its space). A selection of spaces only is kept.
fn trim_trailing_spaces(ed: &Editor, (s, e): (DocPos, DocPos)) -> (DocPos, DocPos) {
    if s.story != e.story || s.path != e.path || e.offset <= s.offset {
        return (s, e);
    }
    let Some(text) = ed
        .doc
        .paragraph(s.story, &s.path)
        .and_then(|p| p.text.get(s.offset as usize..e.offset as usize))
    else {
        return (s, e);
    };
    let kept = text.trim_end_matches(' ').len() as u32;
    if kept == 0 {
        return (s, e);
    }
    let end = s.with_offset(s.offset + kept);
    (s, end)
}

fn clamp_picture(pt: f32) -> f32 {
    if pt.is_finite() {
        pt.clamp(1.0, MAX_PICTURE_PT)
    } else {
        72.0
    }
}

/// Field code written for each field kind.
fn field_instr(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Page => " PAGE ",
        FieldKind::NumPages => " NUMPAGES ",
        FieldKind::SectionPages => " SECTIONPAGES ",
    }
}

impl Editor {
    pub(crate) fn insert_image_impl(
        &mut self,
        bytes: Vec<u8>,
        ext: &str,
        size_pt: (f32, f32),
        name: &str,
    ) {
        if bytes.is_empty() {
            return;
        }
        self.sanitize_selection();
        let ext = normalize_ext(ext);
        let name = name.trim().to_owned();
        self.command("Insert Picture", |ed| {
            let images = Arc::make_mut(&mut ed.doc.images);
            let id = images.add(Arc::from(bytes), &ext);
            let n = images.images.len();
            let name = if name.is_empty() {
                format!("Picture {n}")
            } else {
                name
            };
            let obj = InlineObject::Image(InlineImage {
                image: id,
                cx: pt_to_emu(clamp_picture(size_pt.0)),
                cy: pt_to_emu(clamp_picture(size_pt.1)),
                name,
                descr: None,
                original: None,
            });
            let pos = ed.insert_object_here(obj);
            // Word selects the new picture.
            ed.sel = Selection {
                anchor: pos.clone(),
                focus: pos.with_offset(pos.offset + CH_OBJECT.len_utf8() as u32),
                affinity: Default::default(),
                cells: None,
            };
        });
    }

    /// Offset of the object at or just before `pos`.
    fn object_offset_near(&self, pos: &DocPos) -> Option<u32> {
        let p = self.para_at(pos)?;
        if p.object_index_at(pos.offset).is_some() {
            return Some(pos.offset);
        }
        let before = pos.offset.checked_sub(CH_OBJECT.len_utf8() as u32)?;
        p.object_index_at(before).map(|_| before)
    }

    pub(crate) fn resize_image_impl(&mut self, pos: &DocPos, size_pt: (f32, f32)) {
        self.sanitize_selection();
        let pos = self.clamp_pos(pos);
        let Some(off) = self.object_offset_near(&pos) else {
            return;
        };
        self.command("Picture Size", |ed| {
            if let Some(p) = ed.para_mut(pos.story, &pos.path)
                && let Some(i) = p.object_index_at(off)
                && let Some(InlineObject::Image(img)) = p.objects.get_mut(i)
            {
                img.cx = pt_to_emu(clamp_picture(size_pt.0));
                img.cy = pt_to_emu(clamp_picture(size_pt.1));
            }
        });
    }

    /// The range of the hyperlink at a caret position (inside it, or right after it).
    pub(crate) fn link_range_at(&self, pos: &DocPos) -> Option<(u32, u32, Arc<Hyperlink>)> {
        let p = self.para_at(pos)?;
        let spans: Vec<_> = p
            .spans_with_ranges()
            .map(|(r, s)| (r, s.link.clone()))
            .collect();
        let idx = spans
            .iter()
            .position(|(r, l)| l.is_some() && r.start <= pos.offset && pos.offset < r.end)
            .or_else(|| {
                spans
                    .iter()
                    .position(|(r, l)| l.is_some() && r.start < pos.offset && pos.offset <= r.end)
            })?;
        let link = spans[idx].1.clone()?;
        let mut s = idx;
        while s > 0 && spans[s - 1].1.as_deref() == Some(&*link) {
            s -= 1;
        }
        let mut e = idx;
        while e + 1 < spans.len() && spans[e + 1].1.as_deref() == Some(&*link) {
            e += 1;
        }
        Some((spans[s].0.start, spans[e].0.end, link))
    }

    pub(crate) fn hyperlink_at_impl(&self, pos: &DocPos) -> Option<Hyperlink> {
        let pos = self.clamp_pos(pos);
        let p = self.para_at(&pos)?;
        let at = |o: u32| -> Option<Hyperlink> {
            let i = p.span_index_at(o)?;
            let (r, s) = p.spans_with_ranges().nth(i)?;
            (r.start <= o && o < r.end)
                .then(|| s.link.as_deref().cloned())
                .flatten()
        };
        at(pos.offset).or_else(|| pos.offset.checked_sub(1).and_then(at))
    }

    fn hyperlink_style(&mut self) -> String {
        self.doc.ensure_builtin_style("Hyperlink")
    }

    pub(crate) fn insert_hyperlink_impl(&mut self, url: &str, display: Option<&str>) {
        let url = url.trim().to_owned();
        if url.is_empty() {
            return;
        }
        self.sanitize_selection();
        let link = Arc::new(match url.strip_prefix('#') {
            Some(anchor) => Hyperlink {
                anchor: Some(anchor.to_owned()),
                history: true,
                ..Hyperlink::default()
            },
            None => Hyperlink {
                url: Some(url.clone()),
                history: true,
                ..Hyperlink::default()
            },
        });
        let display = display
            .map(|d| crate::edit::sanitize_inserted(d).replace(['\n', '\u{b}', '\u{c}'], " "));
        self.command("Hyperlink", |ed| {
            let style = ed.hyperlink_style();
            let story = ed.sel.focus.story;
            let with_link = |p: &RunProps| {
                let mut n = p.clone();
                n.style = Some(style.clone());
                n
            };
            // Editing the link under the caret.
            let existing = if ed.sel.is_caret() {
                ed.link_range_at(&ed.sel.focus)
            } else {
                None
            };
            let target: Option<(DocPos, DocPos)> = match existing {
                Some((s, e, _)) => Some((ed.sel.focus.with_offset(s), ed.sel.focus.with_offset(e))),
                None if !ed.sel.is_caret() => Some(trim_trailing_spaces(ed, ed.range())),
                None => None,
            };
            match target {
                None => {
                    let pos = ed.sel.focus.clone();
                    let mut attrs = ed.typing_attrs(&pos);
                    attrs.props = Arc::new(with_link(&attrs.props));
                    attrs.link = Some(link.clone());
                    let text = display.clone().unwrap_or_else(|| url.clone());
                    if let Some(p) = ed.para_mut(story, &pos.path) {
                        let end = ops::insert_text(p, pos.offset, &text, &attrs);
                        ed.sel = Selection::caret(pos.with_offset(end));
                    }
                }
                Some((s, e)) => {
                    ed.sel = Selection {
                        anchor: s.clone(),
                        focus: e.clone(),
                        affinity: Default::default(),
                        cells: None,
                    };
                    let current = ed.selected_text_impl();
                    match &display {
                        Some(d) if *d != current && !d.is_empty() => {
                            let attrs = ed
                                .delete_selection_raw(false)
                                .unwrap_or_else(|| ed.typing_attrs(&s));
                            let pos = ed.sel.focus.clone();
                            let attrs = SpanAttrs {
                                props: Arc::new(with_link(&attrs.props)),
                                link: Some(link.clone()),
                                rev: None,
                            };
                            if let Some(p) = ed.para_mut(story, &pos.path) {
                                let end = ops::insert_text(p, pos.offset, d, &attrs);
                                ed.sel = Selection::caret(pos.with_offset(end));
                            }
                        }
                        _ => {
                            for (path, a, b) in ed.paragraph_ranges(&s, &e) {
                                ed.set_link(story, &path, a, b, Some(link.clone()), &style);
                            }
                            ed.sel = Selection::caret(e);
                        }
                    }
                }
            }
        });
    }

    /// Set (or clear) the link of `a..b` in a paragraph, adding (or removing) the
    /// Hyperlink character style.
    pub(crate) fn set_link(
        &mut self,
        story: aw_model::StoryId,
        path: &BlockPath,
        a: u32,
        b: u32,
        link: Option<Arc<Hyperlink>>,
        style: &str,
    ) {
        let is_link_style: Vec<String> = self
            .doc
            .styles
            .styles
            .iter()
            .filter(|s| {
                s.name.eq_ignore_ascii_case("hyperlink")
                    || s.name.eq_ignore_ascii_case("followedhyperlink")
            })
            .map(|s| s.id.clone())
            .collect();
        if let Some(p) = self.para_mut(story, path) {
            ops::map_spans(p, a, b, |sp| {
                sp.link = link.clone();
                let mut props = (*sp.props).clone();
                if link.is_some() {
                    props.style = Some(style.to_owned());
                } else if props
                    .style
                    .as_ref()
                    .is_some_and(|s| is_link_style.contains(s))
                {
                    props.style = None;
                }
                if props != *sp.props {
                    sp.props = Arc::new(props);
                }
            });
        }
    }

    pub(crate) fn remove_hyperlink_impl(&mut self) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let ranges: Vec<(BlockPath, u32, u32)> = if self.sel.is_caret() {
            match self.link_range_at(&self.sel.focus) {
                Some((s, e, _)) => vec![(self.sel.focus.path.clone(), s, e)],
                None => return,
            }
        } else {
            self.selected_ranges()
        };
        self.command("Remove Hyperlink", |ed| {
            for (path, a, b) in &ranges {
                ed.set_link(story, path, *a, *b, None, "");
            }
        });
    }

    pub(crate) fn insert_field_impl(&mut self, kind: FieldKind) {
        self.sanitize_selection();
        self.repeatable("Insert Field", RepeatCmd::Field(kind), |ed| {
            ed.insert_object_here(InlineObject::Field {
                kind,
                instr: field_instr(kind).to_owned(),
                cached: "1".to_owned(),
                simple: false,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_and_sizes() {
        assert_eq!(normalize_ext(".JPG"), "jpeg");
        assert_eq!(normalize_ext("png"), "png");
        assert_eq!(clamp_picture(0.0), 1.0);
        assert_eq!(clamp_picture(99999.0), MAX_PICTURE_PT);
        assert_eq!(clamp_picture(f32::NAN), 72.0);
        assert_eq!(field_instr(FieldKind::NumPages), " NUMPAGES ");
    }
}
