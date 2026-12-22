//! Clipboard fragments (research/editing-behaviours.md §10, GAPS.md §2.9).
//!
//! A [`Fragment`] is a small self-contained document: the copied blocks plus the styles
//! (with their `basedOn`/`link`/`next` chains and the defaults), numbering definitions,
//! images, notes and package relationships they use. Pasting maps all of that into the
//! destination: styles by name ("use destination styles" on conflict), lists by
//! definition (same-document copies continue their list), images and notes re-added
//! with new ids.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use std::collections::BTreeMap;

use aw_docx::package as docx_pkg;
use aw_model::{
    Block, BlockPath, CoreProps, DocPos, Document, HdrFtrRef, HeaderFooter, HfId, ImageId,
    ImageStore, InlineObject, LevelSuffix, ListCounters, MarkerKind, Note, NoteId, Num, NumFmt,
    NumRef, Numbering, OpaqueXml, Package, Paragraph, Row, RunProps, Selection, Settings, Story,
    StoryId, Style, StyleSheet, Table, UnderlineStyle, VertAlign,
};

use crate::anchors;
use base64::Engine as _;

use crate::caret::cells_in_range;
use crate::core::RepeatCmd;
use crate::edit::sanitize_inserted;
use crate::ops::{self, Piece};
use crate::tree::{
    blocks_mut, cell_paragraph_paths, common_container_len, container_of, path_in, row_grid,
    table_at,
};
use crate::units::is_word_char;
use crate::{Editor, Fragment, PasteMode};

/// Document variable marking an open-ended fragment in its .docx form.
const OPEN_END_VAR: &str = "AxentraWord.OpenEnd";
/// Document variable marking a fragment that ends with its story's final paragraph mark
/// (Select All): pasted into an empty last paragraph it replaces that paragraph, as in
/// Word, instead of leaving an extra empty paragraph after it.
const FINAL_MARK_VAR: &str = "AxentraWord.FinalMark";

fn doc_var(name: &str) -> OpaqueXml {
    OpaqueXml {
        xml: format!(r#"<w:docVars><w:docVar w:name="{name}" w:val="1"/></w:docVars>"#),
        ns: vec![("w".into(), aw_model::template::W_NS.into())],
        after: Some("w:compat".into()),
        rel_ids: Vec::new(),
    }
}

/// True when the fragment ends with its story's final paragraph mark.
fn has_final_mark(frag: &Fragment) -> bool {
    !frag.open_end
        && frag
            .doc
            .settings
            .extra
            .iter()
            .any(|x| x.xml.contains(FINAL_MARK_VAR))
}

/// Plain-text form of a list label's bullet characters (Symbol/Wingdings code points).
fn bullet_text(label: &str) -> String {
    label
        .chars()
        .map(|c| match c {
            '\u{F0B7}' => '\u{2022}',
            '\u{F0A7}' => '\u{25AA}',
            '\u{F0D8}' => '\u{27A2}',
            '\u{F076}' => '\u{2756}',
            '\u{F0FC}' => '\u{2713}',
            '\u{F0A8}' => '\u{25A1}',
            c if ('\u{F000}'..='\u{F0FF}').contains(&c) => '\u{2022}',
            c => c,
        })
        .collect()
}

/// List label text of every paragraph of a story (with its suffix), keyed by path.
fn story_labels(doc: &Document, story: StoryId) -> HashMap<BlockPath, String> {
    let mut out = HashMap::new();
    let Some(st) = doc.story(story) else {
        return out;
    };
    let mut counters = ListCounters::new();
    for path in st.paragraph_paths() {
        let Some(p) = st.paragraph(&path) else {
            continue;
        };
        let ts = path
            .table_path()
            .and_then(|tp| st.block(&tp)?.as_table()?.props.style.clone());
        let Some(n) = doc.resolve_para(&p.props, ts.as_deref()).numbering else {
            continue;
        };
        if let Some(l) = counters.next_label(&doc.numbering, n.num_id, n.ilvl) {
            let suffix = match l.suffix {
                LevelSuffix::Tab => "\t",
                LevelSuffix::Space => " ",
                LevelSuffix::Nothing => "",
            };
            out.insert(path, format!("{}{}", bullet_text(&l.text), suffix));
        }
    }
    out
}

/// Plain text being written, with what each U+FFFD and each line end of it was in the
/// plain-text file the document came from ([`crate::MarkedPlainText`]).
#[derive(Default)]
struct PlainOut {
    text: String,
    raw: Vec<Option<Arc<aw_model::RawBytes>>>,
    ends: Vec<Option<aw_model::TextLineEnd>>,
}

impl PlainOut {
    /// Text that is not a text file's own (labels, a span's characters).
    fn push_str(&mut self, s: &str) {
        for c in s.chars() {
            match c {
                '\u{FFFD}' => self.raw.push(None),
                '\n' => self.ends.push(None),
                _ => {}
            }
        }
        self.text.push_str(s);
    }

    /// A U+FFFD standing for bytes of a text file.
    fn push_raw(&mut self, raw: &Arc<aw_model::RawBytes>) {
        self.text.push('\u{FFFD}');
        self.raw.push(Some(raw.clone()));
    }

    /// The end of a paragraph's line.
    fn push_end(&mut self, end: Option<aw_model::TextLineEnd>) {
        self.text.push('\n');
        self.ends.push(end);
    }

    fn append(&mut self, other: PlainOut) {
        self.text.push_str(&other.text);
        self.raw.extend(other.raw);
        self.ends.extend(other.ends);
    }

    fn trim_end_newlines(&mut self) {
        while self.text.ends_with('\n') {
            self.text.pop();
            self.ends.pop();
        }
    }
}

/// The text of `p` as the final view shows it: tracked deletions and moved-from text
/// are left out, and so is hidden (`w:vanish`) text unless `opts.show_hidden`. Special
/// characters become plain text as `opts` says (by default as in
/// [`Paragraph::plain_text`]). A U+FFFD keeps the bytes it stands for.
fn visible_plain_text(
    doc: &Document,
    p: &Paragraph,
    table_style: Option<&str>,
    opts: &crate::PlainTextOptions,
    out: &mut PlainOut,
) {
    let show_hidden = opts.show_hidden;
    let styles_hide = !show_hidden
        && (doc.styles.default_run.hidden == Some(true)
            || doc.styles.styles.iter().any(|s| s.run.hidden == Some(true)));
    for (r, span) in p.spans_with_ranges() {
        let deleted = span
            .rev
            .as_ref()
            .is_some_and(|rv| rv.kind == aw_model::RevisionKind::Delete);
        let hidden = !show_hidden
            && (span.props.hidden == Some(true)
                || (span.props.hidden.is_none()
                    && styles_hide
                    && doc
                        .resolve_run(p.props.style.as_deref(), &span.props, table_style)
                        .hidden));
        if deleted || hidden {
            continue;
        }
        let text = p.text.get(r.start as usize..r.end as usize).unwrap_or("");
        match &span.raw {
            Some(raw) if text == aw_model::RAW_CHAR => out.push_raw(raw),
            _ => out.push_str(&plain_chars(text, opts)),
        }
    }
}

/// Paragraph text with its special characters as plain text: objects left out, breaks
/// as line ends (or as the control characters `opts` asks for), tabs kept.
fn plain_chars(text: &str, opts: &crate::PlainTextOptions) -> String {
    use aw_model::{
        CH_COLUMN_BREAK, CH_LINE_BREAK, CH_NB_HYPHEN, CH_OBJECT, CH_PAGE_BREAK, CH_SOFT_HYPHEN,
    };
    text.chars()
        .filter_map(|c| match c {
            CH_OBJECT => None,
            CH_PAGE_BREAK if opts.page_breaks_as_form_feeds => Some(CH_PAGE_BREAK),
            CH_LINE_BREAK if opts.line_breaks_as_vertical_tabs => Some(CH_LINE_BREAK),
            CH_LINE_BREAK | CH_PAGE_BREAK | CH_COLUMN_BREAK => Some('\n'),
            CH_SOFT_HYPHEN if opts.keep_soft_hyphens => Some(c),
            CH_SOFT_HYPHEN => None,
            CH_NB_HYPHEN if opts.keep_non_breaking_hyphens => Some(c),
            CH_NB_HYPHEN => Some('-'),
            c => Some(c),
        })
        .collect()
}

/// [`crate::document_plain_text`].
pub(crate) fn document_plain_text(doc: &Document, opts: &crate::PlainTextOptions) -> String {
    plain_text_with(doc, false, &own_labels(doc), opts).text
}

/// [`crate::document_plain_text_marked`].
pub(crate) fn document_plain_text_marked(
    doc: &Document,
    opts: &crate::PlainTextOptions,
) -> crate::MarkedPlainText {
    let out = plain_text_with(doc, false, &own_labels(doc), opts);
    crate::MarkedPlainText {
        text: out.text,
        raw: out.raw,
        ends: out.ends,
    }
}

/// Plain text of a document's body: paragraphs end with '\n' (except an open last one),
/// table cells are separated by tabs and rows by '\n'. `labels` gives each paragraph's
/// list label in document order. Text the final view hides (tracked deletions,
/// moved-from text, hidden text unless `show_hidden`) is left out, as Word leaves it
/// out of the text clipboard and of a Keep Text Only paste.
fn plain_text(
    doc: &Document,
    open_end: bool,
    labels: &[Option<String>],
    show_hidden: bool,
) -> String {
    plain_text_marked(doc, open_end, labels, show_hidden).text
}

/// [`plain_text`], with what each U+FFFD and line end was in a text file.
fn plain_text_marked(
    doc: &Document,
    open_end: bool,
    labels: &[Option<String>],
    show_hidden: bool,
) -> PlainOut {
    let opts = crate::PlainTextOptions {
        show_hidden,
        ..crate::PlainTextOptions::default()
    };
    plain_text_with(doc, open_end, labels, &opts)
}

/// [`plain_text`] with the special characters written as `opts` says.
fn plain_text_with(
    doc: &Document,
    open_end: bool,
    labels: &[Option<String>],
    opts: &crate::PlainTextOptions,
) -> PlainOut {
    struct Cx<'a> {
        doc: &'a Document,
        labels: &'a [Option<String>],
        opts: &'a crate::PlainTextOptions,
    }
    fn walk(
        cx: &Cx<'_>,
        blocks: &[&Block],
        table_style: Option<&str>,
        idx: &mut usize,
        out: &mut PlainOut,
        open_last: bool,
    ) {
        let n = blocks.len();
        for (bi, b) in blocks.iter().enumerate() {
            match b {
                Block::Paragraph(p) => {
                    if let Some(Some(l)) = cx.labels.get(*idx) {
                        out.push_str(l);
                    }
                    *idx += 1;
                    visible_plain_text(cx.doc, p, table_style, cx.opts, out);
                    // A deleted paragraph mark joins the paragraph to the next one.
                    let mark_deleted = p
                        .mark_rev
                        .as_ref()
                        .is_some_and(|rv| rv.kind == aw_model::RevisionKind::Delete);
                    if !(open_last && bi + 1 == n) && !(mark_deleted && bi + 1 < n) {
                        out.push_end(p.line_end);
                    }
                }
                Block::Table(t) => {
                    let ts = t.props.style.as_deref();
                    for r in &t.rows {
                        for (ci, c) in r.cells.iter().enumerate() {
                            if ci > 0 {
                                out.push_str("\t");
                            }
                            let mut s = PlainOut::default();
                            let inner: Vec<&Block> = c.blocks.iter().collect();
                            walk(cx, &inner, ts, idx, &mut s, false);
                            s.trim_end_newlines();
                            out.append(s);
                        }
                        out.push_end(None);
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    let blocks: Vec<&Block> = doc.body.blocks.iter().map(|b| &**b).collect();
    let mut out = PlainOut::default();
    let cx = Cx { doc, labels, opts };
    walk(&cx, &blocks, None, &mut 0, &mut out, open_end);
    out
}

/// Labels of a document's own body paragraphs in order.
fn own_labels(doc: &Document) -> Vec<Option<String>> {
    let map = story_labels(doc, StoryId::Body);
    doc.body
        .paragraph_paths()
        .into_iter()
        .map(|p| map.get(&p).cloned())
        .collect()
}

// --- collecting what blocks use ------------------------------------------------------------

#[derive(Default)]
struct Uses {
    styles: BTreeSet<String>,
    nums: BTreeSet<u32>,
    images: BTreeSet<u32>,
    footnotes: BTreeSet<i32>,
    endnotes: BTreeSet<i32>,
    rel_ids: BTreeSet<String>,
}

fn collect_run(r: &RunProps, u: &mut Uses) {
    if let Some(s) = &r.style {
        u.styles.insert(s.clone());
    }
    for x in &r.extra {
        u.rel_ids.extend(x.rel_ids.iter().cloned());
    }
}

fn collect_blocks<'a>(blocks: impl Iterator<Item = &'a Block>, u: &mut Uses) {
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                if let Some(s) = &p.props.style {
                    u.styles.insert(s.clone());
                }
                if let Some(n) = p.props.numbering.filter(|n| n.num_id != 0) {
                    u.nums.insert(n.num_id);
                }
                collect_run(&p.mark, u);
                for s in &p.spans {
                    collect_run(&s.props, u);
                }
                for o in &p.objects {
                    match o {
                        InlineObject::Image(img) => {
                            u.images.insert(img.image.0);
                            if let Some(x) = &img.original {
                                u.rel_ids.extend(x.rel_ids.iter().cloned());
                            }
                        }
                        InlineObject::Opaque {
                            xml,
                            fallback_image,
                            drawing,
                            ..
                        } => {
                            u.rel_ids.extend(xml.rel_ids.iter().cloned());
                            if let Some((id, _, _)) = fallback_image {
                                u.images.insert(id.0);
                            }
                            // Pictures the drawing draws (a group can hold several).
                            u.images.extend(drawing.images().into_iter().map(|id| id.0));
                        }
                        InlineObject::FootnoteRef(id) => {
                            u.footnotes.insert(id.0);
                        }
                        InlineObject::EndnoteRef(id) => {
                            u.endnotes.insert(id.0);
                        }
                        _ => {}
                    }
                }
                for m in &p.markers {
                    if let MarkerKind::Opaque(x) = &m.kind {
                        u.rel_ids.extend(x.rel_ids.iter().cloned());
                    }
                }
            }
            Block::Table(t) => {
                if let Some(s) = &t.props.style {
                    u.styles.insert(s.clone());
                }
                for r in &t.rows {
                    for c in &r.cells {
                        collect_blocks(c.blocks.iter(), u);
                    }
                }
            }
            Block::Opaque(x) => u.rel_ids.extend(x.rel_ids.iter().cloned()),
        }
    }
}

/// Style ids used plus their `basedOn`/`link`/`next` chains and the default styles.
fn style_closure(
    sheet: &StyleSheet,
    used: &BTreeSet<String>,
    numbering: &Numbering,
    nums: &BTreeSet<u32>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut todo: Vec<String> = used.iter().cloned().collect();
    for s in &sheet.styles {
        if s.is_default {
            todo.push(s.id.clone());
        }
    }
    // List styles linked from the numbering definitions.
    for &n in nums {
        if let Some(a) = numbering
            .num(n)
            .and_then(|x| numbering.abstract_num(x.abstract_id))
        {
            if let Some(l) = &a.num_style_link {
                todo.extend(
                    sheet
                        .styles
                        .iter()
                        .filter(|s| &s.id == l)
                        .map(|s| s.id.clone()),
                );
            }
            for lvl in &a.levels {
                todo.extend(lvl.p_style.clone());
            }
        }
    }
    while let Some(id) = todo.pop() {
        let Some(s) = sheet.get(&id) else { continue };
        if !out.insert(id) {
            continue;
        }
        todo.extend(
            [s.based_on.clone(), s.link.clone(), s.next.clone()]
                .into_iter()
                .flatten(),
        );
    }
    out
}

/// Number ids used by the content and by the styles kept.
fn num_closure(
    sheet: &StyleSheet,
    styles: &BTreeSet<String>,
    used: &BTreeSet<u32>,
) -> BTreeSet<u32> {
    let mut out = used.clone();
    for id in styles {
        if let Some(n) = sheet
            .get(id)
            .and_then(|s| s.para.numbering)
            .filter(|n| n.num_id != 0)
        {
            out.insert(n.num_id);
        }
    }
    out
}

/// Rewrite ids inside blocks.
#[derive(Default)]
struct Remap {
    styles: HashMap<String, Option<String>>,
    nums: HashMap<u32, u32>,
    images: HashMap<u32, u32>,
    footnotes: HashMap<i32, i32>,
    endnotes: HashMap<i32, i32>,
    strip_sections: bool,
    strip_comments: bool,
    /// Header/footer ids of section breaks (`None`: drop the references).
    hf: Option<HashMap<u32, u32>>,
}

impl Remap {
    fn style(&self, s: &mut Option<String>) {
        if let Some(id) = s.as_ref()
            && let Some(m) = self.styles.get(id)
        {
            *s = m.clone();
        }
    }

    fn run(&self, r: &Arc<RunProps>) -> Arc<RunProps> {
        match r.style.as_ref().and_then(|id| self.styles.get(id)) {
            Some(m) if m.as_ref() != r.style.as_ref() => {
                let mut n = (**r).clone();
                n.style = m.clone();
                Arc::new(n)
            }
            _ => r.clone(),
        }
    }

    fn paragraph(&self, p: &mut Paragraph) {
        self.style(&mut p.props.style);
        if let Some(n) = &mut p.props.numbering
            && n.num_id != 0
        {
            match self.nums.get(&n.num_id) {
                Some(&m) => n.num_id = m,
                None => p.props.numbering = None,
            }
        }
        if self.strip_sections {
            p.props.section = None;
        } else if let Some(s) = &mut p.props.section {
            match &self.hf {
                Some(map) => {
                    let m = |refs: &mut Vec<HdrFtrRef>| {
                        refs.retain_mut(|r| match map.get(&r.id.0) {
                            Some(&n) => {
                                r.id = HfId(n);
                                true
                            }
                            None => false,
                        })
                    };
                    m(&mut s.headers);
                    m(&mut s.footers);
                }
                None => {
                    s.headers.clear();
                    s.footers.clear();
                }
            }
        }
        p.mark = self.run(&p.mark);
        for s in &mut p.spans {
            s.props = self.run(&s.props);
        }
        for o in &mut p.objects {
            match o {
                InlineObject::Image(img) => {
                    if let Some(&m) = self.images.get(&img.image.0) {
                        img.image = ImageId(m);
                    }
                }
                InlineObject::Opaque {
                    fallback_image,
                    drawing,
                    ..
                } => {
                    if let Some((id, _, _)) = fallback_image
                        && let Some(&m) = self.images.get(&id.0)
                    {
                        *id = ImageId(m);
                    }
                    // The drawing's pictures move to the same new ids, or a floating
                    // picture would show whichever image has its old id here.
                    let images = &self.images;
                    drawing.map_images(|id| images.get(&id.0).map_or(id, |&m| ImageId(m)));
                }
                InlineObject::FootnoteRef(id) => {
                    if let Some(&m) = self.footnotes.get(&id.0) {
                        *id = NoteId(m);
                    }
                }
                InlineObject::EndnoteRef(id) => {
                    if let Some(&m) = self.endnotes.get(&id.0) {
                        *id = NoteId(m);
                    }
                }
                _ => {}
            }
        }
        if self.strip_comments {
            p.markers.retain(|m| {
                !matches!(
                    m.kind,
                    MarkerKind::CommentStart { .. }
                        | MarkerKind::CommentEnd { .. }
                        | MarkerKind::CommentRef { .. }
                )
            });
        }
    }

    fn blocks(&self, blocks: &mut [Block]) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => self.paragraph(p),
                Block::Table(t) => {
                    self.style(&mut t.props.style);
                    for r in &mut t.rows {
                        for c in &mut r.cells {
                            let strip = Remap {
                                strip_sections: true,
                                ..self.shallow()
                            };
                            strip.blocks(&mut c.blocks);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }

    fn shallow(&self) -> Remap {
        Remap {
            styles: self.styles.clone(),
            nums: self.nums.clone(),
            images: self.images.clone(),
            footnotes: self.footnotes.clone(),
            endnotes: self.endnotes.clone(),
            strip_sections: self.strip_sections,
            strip_comments: self.strip_comments,
            hf: self.hf.clone(),
        }
    }
}

/// Header/footer ids referenced by the section breaks of top-level blocks, in order of
/// first use (ids that exist in `doc` only).
fn section_hf_ids(doc: &Document, blocks: &[Block]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for b in blocks {
        if let Block::Paragraph(p) = b
            && let Some(s) = &p.props.section
        {
            for r in s.headers.iter().chain(s.footers.iter()) {
                if !out.contains(&r.id.0) && doc.headers_footers.get(r.id.0 as usize).is_some() {
                    out.push(r.id.0);
                }
            }
        }
    }
    out
}

/// Header/footer ids any section of `doc` refers to.
fn referenced_hf_ids(doc: &Document) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for (_, s) in doc.sections() {
        for r in s.headers.iter().chain(s.footers.iter()) {
            out.insert(r.id.0);
        }
    }
    out
}

/// Blocks of a story as owned blocks.
fn owned_blocks(st: &Story) -> Vec<Block> {
    st.blocks.iter().map(|b| (**b).clone()).collect()
}

/// The same header/footer: equal content, or (after a clipboard round trip, which may
/// normalise markup) the same part with the same text.
fn same_header_footer(a: &HeaderFooter, b: &HeaderFooter) -> bool {
    if a.kind != b.kind {
        return false;
    }
    if a.story == b.story {
        return true;
    }
    let text = |h: &HeaderFooter| {
        h.story
            .paragraph_paths()
            .iter()
            .filter_map(|p| h.story.paragraph(p).map(Paragraph::plain_text))
            .collect::<Vec<_>>()
    };
    a.part_name.is_some() && a.part_name == b.part_name && text(a) == text(b)
}

/// Build a self-contained fragment document from blocks of `src`. Comment anchors of
/// `comments` travel with their comment bodies; section breaks keep their headers and
/// footers (Word's clipboard carries them).
fn fragment_doc(src: &Document, mut blocks: Vec<Block>, comments: &BTreeSet<i64>) -> Document {
    anchors::retain_comments(&mut blocks, comments);
    let hf_ids = section_hf_ids(src, &blocks);
    let mut hf_list: Vec<HeaderFooter> = hf_ids
        .iter()
        .filter_map(|&id| src.headers_footers.get(id as usize).cloned())
        .collect();
    let mut u = Uses::default();
    collect_blocks(blocks.iter(), &mut u);
    for hf in &hf_list {
        collect_blocks(hf.story.blocks.iter().map(|b| &**b), &mut u);
    }
    let styles = style_closure(&src.styles, &u.styles, &src.numbering, &u.nums);
    let nums = num_closure(&src.styles, &styles, &u.nums);
    // Numbering subset (with the abstracts each num uses, after numStyleLink).
    let mut numbering = Numbering {
        extra: src.numbering.extra.clone(),
        ..Numbering::default()
    };
    let mut abstracts = BTreeSet::new();
    for &n in &nums {
        if let Some(num) = src.numbering.num(n) {
            numbering.nums.push(num.clone());
            abstracts.insert(num.abstract_id);
            if let Some(a) = src.numbering.resolve_abstract(num.abstract_id) {
                abstracts.insert(a.id);
            }
        }
    }
    numbering.abstracts = src
        .numbering
        .abstracts
        .iter()
        .filter(|a| abstracts.contains(&a.id))
        .cloned()
        .collect();
    // Images, renumbered densely.
    let mut images = ImageStore::default();
    let mut remap = Remap {
        hf: Some(
            hf_ids
                .iter()
                .enumerate()
                .map(|(i, &id)| (id, i as u32))
                .collect(),
        ),
        ..Remap::default()
    };
    for &id in &u.images {
        if let Some(e) = src.images.get(ImageId(id)) {
            let new = images.add(e.bytes.clone(), &e.ext);
            remap.images.insert(id, new.0);
        }
    }
    // Numbering keeps its ids inside the fragment.
    remap.nums = numbering.nums.iter().map(|n| (n.id, n.id)).collect();
    remap.blocks(&mut blocks);
    for hf in &mut hf_list {
        let mut b = owned_blocks(&hf.story);
        remap.blocks(&mut b);
        hf.story = Story::from_blocks(b);
    }
    let notes = |list: &[Note], ids: &BTreeSet<i32>| -> Vec<Note> {
        list.iter()
            .filter(|n| ids.contains(&n.id.0) || n.special.is_some())
            .cloned()
            .collect()
    };
    let doc_rels: Vec<_> = src
        .package
        .doc_rels
        .iter()
        .filter(|r| u.rel_ids.contains(&r.id))
        .cloned()
        .collect();
    let mut part_names: BTreeSet<String> = doc_rels
        .iter()
        .filter(|r| !r.external)
        .map(|r| {
            format!(
                "word/{}",
                r.target.trim_start_matches('/').trim_start_matches("word/")
            )
        })
        .collect();
    // What the copied headers and footers refer to (pictures in verbatim XML).
    for hf in &hf_list {
        if let Some(n) = &hf.part_name {
            part_names.insert(n.clone());
            part_names.extend(docx_pkg::related_parts(src, n));
        }
    }
    let package = Package {
        parts: src
            .package
            .parts
            .iter()
            .filter(|p| part_names.contains(&p.name))
            .cloned()
            .collect(),
        doc_rels,
        part_rels: src
            .package
            .part_rels
            .iter()
            .filter(|(k, _)| part_names.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        ..Package::default()
    };
    let mut final_section = src.final_section.clone();
    final_section.headers.clear();
    final_section.footers.clear();
    let mut body = Story::from_blocks(blocks);
    ops::fix_story(&mut body);
    let mut out = Document {
        body,
        final_section,
        headers_footers: hf_list,
        footnotes: notes(&src.footnotes, &u.footnotes),
        endnotes: notes(&src.endnotes, &u.endnotes),
        styles: Arc::new(StyleSheet {
            default_run: src.styles.default_run.clone(),
            default_para: src.styles.default_para.clone(),
            styles: src
                .styles
                .styles
                .iter()
                .filter(|s| styles.contains(&s.id))
                .cloned()
                .collect(),
            latent: None,
            extra: Vec::new(),
        }),
        numbering: Arc::new(numbering),
        settings: Arc::new(Settings {
            default_tab_stop: src.settings.default_tab_stop,
            ..Settings::default()
        }),
        theme: src.theme.clone(),
        images: Arc::new(images),
        core: Arc::new(CoreProps::default()),
        package: Arc::new(package),
    };
    // The bodies of the comments that travel.
    let mut used = BTreeSet::new();
    anchors::comments_in_blocks(out.body.blocks.iter().map(|b| &**b), &mut used);
    let used: BTreeSet<i64> = used.intersection(comments).copied().collect();
    if !used.is_empty() {
        let bodies = docx_pkg::comment_bodies(src, Some(&used));
        docx_pkg::add_comments(&mut out, &bodies);
        // Reply links (within what travels) and resolved state go with them.
        let states: BTreeMap<i64, docx_pkg::CommentState> = docx_pkg::comment_states(src)
            .into_iter()
            .filter(|(id, _)| used.contains(id))
            .map(|(id, mut st)| {
                st.parent = st.parent.filter(|p| used.contains(p));
                (id, st)
            })
            .collect();
        docx_pkg::add_comment_states(&mut out, &states);
    }
    out
}

/// `(row, index in Row::extra)` of the row-wrapper marks of `t` whose start and end both
/// lie in `rows` (paired by nesting, in document order).
fn whole_row_wrappers(
    t: &Table,
    rows: &std::ops::RangeInclusive<usize>,
) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (r, row) in t.rows.iter().enumerate() {
        for (k, x) in row.extra.iter().enumerate() {
            match x.after.as_deref() {
                Some(a) if a == aw_docx::conv::WRAP_ROW => stack.push((r, k)),
                Some(a) if a == aw_docx::conv::WRAP_ROW_END => {
                    if let Some(open) = stack.pop()
                        && rows.contains(&open.0)
                        && rows.contains(&r)
                    {
                        out.insert(open);
                        out.insert((r, k));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// A table holding rows `rows` and the cells of grid columns `cols` of `t`.
fn sub_table(
    t: &Table,
    rows: std::ops::RangeInclusive<usize>,
    cols: Option<(usize, usize)>,
) -> Table {
    let mut out = Table {
        props: t.props.clone(),
        grid: t.grid.clone(),
        rows: Vec::new(),
    };
    // Row-level wrappers (a repeating section around rows) whose first and last rows are
    // both copied travel with them; others do not (a partial copy would leave one half).
    let kept_wrappers = if cols.is_none() {
        whole_row_wrappers(t, &rows)
    } else {
        BTreeSet::new()
    };
    for r in rows {
        let Some(row) = t.rows.get(r) else { continue };
        // Row-level table exceptions travel.
        let mut nr = Row {
            props: row.props.clone(),
            cells: Vec::new(),
            extra: row
                .extra
                .iter()
                .enumerate()
                .filter(|(k, x)| {
                    !x.after
                        .as_deref()
                        .is_some_and(|a| a.starts_with(aw_docx::conv::WRAP_PREFIX))
                        || kept_wrappers.contains(&(r, *k))
                })
                .map(|(_, x)| x.clone())
                .collect(),
            attrs: row.attrs.clone(),
        };
        match cols {
            None => nr.cells = row.cells.clone(),
            Some((c0, c1)) => {
                nr.props.grid_before = None;
                nr.props.grid_after = None;
                for (cell, (s, n)) in row.cells.iter().zip(row_grid(row)) {
                    let e = s + n - 1;
                    if s <= c1 && e >= c0 {
                        let mut c = cell.clone();
                        let span = e.min(c1) + 1 - s.max(c0);
                        c.props.grid_span = (span > 1).then_some(span as u16);
                        nr.cells.push(c);
                    }
                }
            }
        }
        if !nr.cells.is_empty() {
            out.rows.push(nr);
        }
    }
    if let Some((c0, c1)) = cols {
        let end = (c1 + 1).min(out.grid.len());
        out.grid = out
            .grid
            .get(c0.min(end)..end)
            .map(<[_]>::to_vec)
            .unwrap_or_default();
    }
    ops::fix_vmerge(&mut out);
    out
}

impl Editor {
    /// Blocks covered by the selection, the source paragraph path of every paragraph in
    /// them (for list labels; `None` = no label), and whether the end is open.
    fn selection_blocks(&self) -> Option<(Vec<Block>, Vec<Option<BlockPath>>, bool)> {
        let sel = self.clamped_sel();
        let story = sel.focus.story;
        let st = self.story_of(story);
        let mut sources: Vec<Option<BlockPath>> = Vec::new();
        let table_sources = |tp: &BlockPath,
                             rows: std::ops::RangeInclusive<usize>,
                             cells: Option<&Vec<(usize, usize)>>,
                             out: &mut Vec<Option<BlockPath>>| {
            let Some(t) = table_at(st, tp) else { return };
            for r in rows {
                for c in 0..t.rows.get(r).map_or(0, |x| x.cells.len()) {
                    if cells.is_none_or(|cs| cs.contains(&(r, c))) {
                        out.extend(cell_paragraph_paths(st, tp, r, c).into_iter().map(Some));
                    }
                }
            }
        };
        let (start, end) = self.doc.ordered(&sel);
        let cells = sel
            .cells
            .clone()
            .or_else(|| crate::caret::cell_range_between(st, &start, &end));
        if let Some(c) = &cells {
            let t = table_at(st, &c.table)?;
            let cells = cells_in_range(st, c);
            table_sources(
                &c.table,
                c.first_row..=c.last_row,
                Some(&cells),
                &mut sources,
            );
            let sub = sub_table(t, c.first_row..=c.last_row, Some((c.first_col, c.last_col)));
            if sub.rows.is_empty() {
                // The range covers no cell (malformed rows): nothing to copy.
                return None;
            }
            return Some((
                vec![Block::Table(sub), Block::Paragraph(Paragraph::default())],
                sources,
                true,
            ));
        }
        if sel.is_caret() {
            return None;
        }
        let final_mark = self.st.final_mark_sel.as_ref() == Some(&sel);
        let whole_story = |pos: &DocPos| {
            final_mark
                && st
                    .paragraph(&pos.path)
                    .is_some_and(|p| pos.offset >= p.len())
        };
        if start.path == end.path {
            let p = st.paragraph(&start.path)?;
            let piece = ops::copy_piece(p, start.offset, end.offset);
            let mut np = p.clone();
            np.text = piece.text;
            np.spans = piece.spans;
            np.objects = piece.objects;
            np.markers = piece.markers;
            np.attrs = Vec::new();
            sources.push((start.offset == 0).then(|| start.path.clone()));
            let closed = whole_story(&end);
            return Some((vec![Block::Paragraph(np)], sources, !closed));
        }
        let k = common_container_len(&start.path, &end.path);
        let prefix: Vec<u32> = start.path.0[..k].to_vec();
        let si = start.path.0[k] as usize;
        let ei = end.path.0[k] as usize;
        let mut blocks = Vec::new();
        let mut open_end = false;
        for i in si..=ei {
            let path = path_in(&prefix, i);
            let Some(b) = st.block(&path) else { continue };
            match b {
                Block::Paragraph(p) => {
                    let s = if path == start.path { start.offset } else { 0 };
                    let e = if path == end.path {
                        end.offset
                    } else {
                        p.len()
                    };
                    if path == end.path && e == 0 && i > si && !whole_story(&end) {
                        // The selection ends at the start of this paragraph: the
                        // previous paragraph's mark is included, nothing of this one
                        // (unless it is an empty last paragraph whose mark the
                        // selection includes, as Select All does).
                        break;
                    }
                    let piece = ops::copy_piece(p, s, e);
                    let mut np = p.clone();
                    np.text = piece.text;
                    np.spans = piece.spans;
                    np.objects = piece.objects;
                    np.markers = piece.markers;
                    np.attrs = Vec::new();
                    sources.push((s == 0).then(|| path.clone()));
                    if path == end.path {
                        open_end = !whole_story(&end);
                    }
                    blocks.push(Block::Paragraph(np));
                }
                Block::Table(t) => {
                    let (r0, r1) = if path.0.len() < start.path.0.len()
                        && start.path.0[..=k] == path.0[..]
                        && i == si
                    {
                        (start.path.0[k + 1] as usize, t.rows.len().saturating_sub(1))
                    } else if i == ei && end.path.0.len() > k + 1 {
                        (0, end.path.0[k + 1] as usize)
                    } else {
                        (0, t.rows.len().saturating_sub(1))
                    };
                    let sub = sub_table(t, r0..=r1, None);
                    // A table without rows is never copied (it would be invalid).
                    if !sub.rows.is_empty() {
                        table_sources(&path, r0..=r1, None, &mut sources);
                        blocks.push(Block::Table(sub));
                    }
                    if i == ei {
                        blocks.push(Block::Paragraph(Paragraph::default()));
                        sources.push(None);
                        open_end = true;
                    }
                }
                Block::Opaque(_) => blocks.push(b.clone()),
            }
        }
        if blocks.is_empty() {
            return None;
        }
        Some((blocks, sources, open_end))
    }

    /// Comments the selection wholly contains (they travel with a copy or cut).
    fn selection_comments(&self) -> BTreeSet<i64> {
        let sel = self.clamped_sel();
        let (s, e) = self.doc.ordered(&sel);
        if s.story != e.story {
            return BTreeSet::new();
        }
        let mut ids = anchors::range_anchors(self.story_of(s.story), &s, &e).contained_comments;
        self.thread_comments(&mut ids, false);
        ids
    }

    /// The selection ends with the final paragraph mark of a story's top level.
    fn selection_has_story_final_mark(&self) -> bool {
        let sel = self.clamped_sel();
        if !self.includes_final_mark() || sel.cells.is_some() {
            return false;
        }
        let (_, end) = self.doc.ordered(&sel);
        let st = self.story_of(end.story);
        end.path.0.len() == 1
            && end.path.0[0] as usize + 1 == st.blocks.len()
            && st
                .paragraph(&end.path)
                .is_some_and(|p| end.offset >= p.len())
    }

    pub(crate) fn copy_impl(&self) -> Option<Fragment> {
        let (blocks, sources, open_end) = self.selection_blocks()?;
        let comments = self.selection_comments();
        let mut doc = fragment_doc(&self.doc, blocks, &comments);
        if !open_end && self.selection_has_story_final_mark() {
            Arc::make_mut(&mut doc.settings)
                .extra
                .push(doc_var(FINAL_MARK_VAR));
        }
        let labels_map = story_labels(&self.doc, self.clamped_sel().focus.story);
        let labels: Vec<Option<String>> = sources
            .iter()
            .map(|s| s.as_ref().and_then(|p| labels_map.get(p).cloned()))
            .collect();
        let plain_text = plain_text(&doc, open_end, &labels, self.options.show_hidden_text);
        Some(Fragment {
            doc,
            open_end,
            plain_text,
        })
    }

    pub(crate) fn cut_impl(&mut self) -> Option<Fragment> {
        self.sanitize_selection();
        let frag = self.copy_impl()?;
        self.command("Cut", |ed| {
            ed.delete_selection_raw(true);
        });
        Some(frag)
    }

    pub(crate) fn paste_text_impl(&mut self, text: &str) {
        self.paste_text_marked(&sanitize_inserted(text), &[], None);
    }

    /// [`Editor::paste_text_impl`], giving the k-th U+FFFD of `text` the bytes `marks[k]`
    /// and, with `ends`, the line that the k-th line end of `text` ends the line end
    /// `ends[k]` (Keep Text Only of a copy of a text file's lines: the characters keep
    /// what they stand for and each whole line its own line end, as with any other paste
    /// of them). `text` is already sanitized.
    fn paste_text_marked(
        &mut self,
        text: &str,
        marks: &[Option<Arc<aw_model::RawBytes>>],
        ends: Option<&[Option<aw_model::TextLineEnd>]>,
    ) {
        let text = text.to_owned();
        let marks: Vec<Option<Arc<aw_model::RawBytes>>> = if marks.iter().any(Option::is_some)
            && text.matches('\u{FFFD}').count() == marks.len()
        {
            marks.to_vec()
        } else {
            Vec::new()
        };
        // (A line without one of its own gets none, as a Keep Source paste gives it.)
        let ends: Option<Vec<Option<aw_model::TextLineEnd>>> = ends
            .filter(|e| text.matches('\n').count() == e.len())
            .map(<[_]>::to_vec);
        self.sanitize_selection();
        let t = text.clone();
        self.repeatable("Paste", RepeatCmd::PasteText(text.clone()), |ed| {
            let replaced = ed.delete_selection_raw(true);
            let pos = ed.sel.focus.clone();
            let mut attrs = replaced.unwrap_or_else(|| ed.typing_attrs(&pos));
            // Pasted text is never part of a link (Keep Text Only drops hyperlinks), so
            // it does not keep the link's character style either.
            if attrs.link.take().is_some()
                && attrs
                    .props
                    .style
                    .as_deref()
                    .is_some_and(|s| ed.is_style_named(s, &["hyperlink", "followedhyperlink"]))
            {
                let mut props = (*attrs.props).clone();
                props.style = None;
                attrs.props = Arc::new(props);
            }
            ed.st.pending = None;
            let from = ed.clamp_pos(&pos);
            let end = ed.insert_plain(&pos, &t, &attrs);
            ed.mark_inserted(&from, &end, &marks, ends.as_deref());
            ed.sel = Selection::caret(end);
        });
    }

    /// Give the U+FFFDs of the text just inserted from `from` to `to` (paragraphs of one
    /// container) the bytes `marks` says, in order, and with `ends` each paragraph that
    /// an inserted line end ends that line end (`ends[k]` for the k-th), as a paste of
    /// whole paragraphs gives them their own.
    pub(crate) fn mark_inserted(
        &mut self,
        from: &DocPos,
        to: &DocPos,
        marks: &[Option<Arc<aw_model::RawBytes>>],
        ends: Option<&[Option<aw_model::TextLineEnd>]>,
    ) {
        if (marks.iter().all(Option::is_none) && ends.is_none())
            || from.story != to.story
            || container_of(&from.path) != container_of(&to.path)
        {
            return;
        }
        let prefix = container_of(&from.path).to_vec();
        let mut k = 0usize;
        for (j, i) in (from.path.last()..=to.path.last()).enumerate() {
            let path = path_in(&prefix, i);
            let Some(p) = self.para_mut(from.story, &path) else {
                continue;
            };
            let a = if i == from.path.last() {
                from.offset
            } else {
                0
            };
            let b = if i == to.path.last() {
                to.offset
            } else {
                p.len()
            };
            // One pass over the paragraph's spans for all of its U+FFFDs.
            let mut set: Vec<(u32, Arc<aw_model::RawBytes>)> = Vec::new();
            for (o, _) in p
                .text
                .get(a as usize..b as usize)
                .unwrap_or("")
                .match_indices('\u{FFFD}')
            {
                if let Some(Some(raw)) = marks.get(k) {
                    set.push((a + o as u32, raw.clone()));
                }
                k += 1;
            }
            p.set_raws(set);
            if i < to.path.last()
                && let Some(e) = ends.and_then(|e| e.get(j))
            {
                p.line_end = *e;
            }
        }
    }

    pub(crate) fn paste_impl(&mut self, frag: &Fragment, mode: PasteMode) {
        if mode == PasteMode::TextOnly {
            let text = frag.plain_text.clone();
            // The fragment's text with what its U+FFFDs stand for (as it was copied).
            let marked = [
                self.options.show_hidden_text,
                !self.options.show_hidden_text,
            ]
            .into_iter()
            .map(|hidden| {
                plain_text_marked(&frag.doc, frag.open_end, &own_labels(&frag.doc), hidden)
            })
            .find(|m| m.text == text);
            let (marks, ends) = marked.map(|m| (m.raw, m.ends)).unwrap_or_default();
            let text = crate::edit::sanitize_document_text(&text);
            self.paste_text_marked(&text, &marks, Some(&ends));
            self.st.last_cmd = Some(RepeatCmd::Paste(Box::new(frag.clone()), mode));
            return;
        }
        self.sanitize_selection();
        let cmd = RepeatCmd::Paste(Box::new(frag.clone()), mode);
        self.repeatable("Paste", cmd, |ed| {
            ed.delete_selection_raw(true);
            ed.st.pending = None;
            let pos = ed.sel.focus.clone();
            let in_body_top = pos.story == StoryId::Body && pos.path.table_path().is_none();
            let blocks = ed.import_fragment(frag, mode, &pos, !in_body_top);
            let replaces_final = has_final_mark(frag) && ed.is_empty_story_end(&pos);
            let end = ed.insert_blocks_at(&pos, blocks, frag.open_end, mode);
            let end = if replaces_final {
                ed.drop_empty_final_paragraph(&end)
            } else {
                end
            };
            ed.sel = Selection::caret(end);
        });
    }

    /// Map a fragment's styles, lists, images and notes into this document and return
    /// its body blocks ready to insert.
    fn import_fragment(
        &mut self,
        frag: &Fragment,
        mode: PasteMode,
        pos: &DocPos,
        strip_sections: bool,
    ) -> Vec<Block> {
        let src = &frag.doc;
        let mut blocks: Vec<Block> = src.body.blocks.iter().map(|b| (**b).clone()).collect();
        // Fragments can come from anywhere (another window, the app): never insert
        // malformed structure (tables without rows, cells without paragraphs...).
        crate::core::repair_blocks(&mut blocks);
        // Word keeps notes and comments out of headers and footers, and notes out of
        // notes: a pasted reference there is dropped (a footnote reference in a header
        // part, or one note inside another, makes a file other programs refuse).
        let in_hf = matches!(pos.story, StoryId::HeaderFooter(_));
        let in_note = matches!(pos.story, StoryId::Footnote(_) | StoryId::Endnote(_));
        if in_hf || in_note {
            strip_story_content(&mut blocks, true, in_hf);
        }
        let mut remap = Remap {
            strip_sections,
            strip_comments: in_hf,
            ..Remap::default()
        };
        // Headers and footers of pasted section breaks.
        let frag_hfs = if strip_sections {
            Vec::new()
        } else {
            section_hf_ids(src, &blocks)
        };
        let mut u = Uses::default();
        collect_blocks(blocks.iter(), &mut u);
        for &id in &frag_hfs {
            if let Some(hf) = src.headers_footers.get(id as usize) {
                collect_blocks(hf.story.blocks.iter().map(|b| &**b), &mut u);
            }
        }
        if mode == PasteMode::KeepSource {
            for id in &u.styles {
                // A style the fragment does not define (a dangling reference in the
                // source) keeps its id, as a plain save would.
                if let Some(mapped) = self.import_style(src, id, 0) {
                    remap.styles.insert(id.clone(), Some(mapped));
                }
            }
            for &n in &u.nums {
                if let Some(m) = self.import_num(src, n) {
                    remap.nums.insert(n, m);
                }
            }
        }
        for &id in &u.images {
            if let Some(e) = src.images.get(ImageId(id)) {
                // A picture this document already has keeps one media part.
                let new = Arc::make_mut(&mut self.doc.images).find_or_add(e.bytes.clone(), &e.ext);
                remap.images.insert(id, new.0);
            }
        }
        let (ref_foot, ref_end) = note_references(&self.doc);
        for (ids, foot) in [(&u.footnotes, true), (&u.endnotes, false)] {
            for &id in ids {
                let list = if foot { &src.footnotes } else { &src.endnotes };
                let Some(note) = list.iter().find(|n| n.id.0 == id) else {
                    continue;
                };
                let referenced = if foot { &ref_foot } else { &ref_end };
                let dest = if foot {
                    &mut self.doc.footnotes
                } else {
                    &mut self.doc.endnotes
                };
                // A note whose reference was cut here comes back under its own id.
                let moved = !referenced.contains(&id)
                    && dest
                        .iter()
                        .any(|n| n.id.0 == id && n.special.is_none() && same_note(n, note));
                let new_id = if moved {
                    id
                } else {
                    let Some(new_id) = unused_note_id(dest) else {
                        continue;
                    };
                    let mut n = note.clone();
                    n.id = NoteId(new_id);
                    dest.push(n);
                    new_id
                };
                if foot {
                    remap.footnotes.insert(id, new_id);
                } else {
                    remap.endnotes.insert(id, new_id);
                }
            }
        }
        // Package parts and relationships opaque content refers to.
        let mut wanted: BTreeSet<String> = BTreeSet::new();
        if !src.package.doc_rels.is_empty() {
            let pkg = Arc::make_mut(&mut self.doc.package);
            for r in &src.package.doc_rels {
                if u.rel_ids.contains(&r.id) {
                    if !r.external {
                        let target = docx_pkg::document_target(&r.target);
                        wanted.extend(docx_pkg::related_parts(src, &target));
                        wanted.insert(target);
                    }
                    if !pkg.doc_rels.iter().any(|x| x.id == r.id) {
                        pkg.doc_rels.push(r.clone());
                    }
                }
            }
        }
        // Headers and footers: one this document has and no section uses any more (the
        // text was cut here) is used again; otherwise the pasted one is added.
        let mut hf_map: HashMap<u32, u32> = HashMap::new();
        if !frag_hfs.is_empty() {
            self.relink_landing_section(src, &blocks, pos);
            let referenced = referenced_hf_ids(&self.doc);
            for &id in &frag_hfs {
                let Some(fh) = src.headers_footers.get(id as usize) else {
                    continue;
                };
                let reuse = self
                    .doc
                    .headers_footers
                    .iter()
                    .enumerate()
                    .position(|(i, h)| {
                        let i = i as u32;
                        !referenced.contains(&i)
                            && !hf_map.values().any(|&v| v == i)
                            && same_header_footer(h, fh)
                    });
                let new_id = match reuse {
                    Some(i) => i as u32,
                    None => {
                        let mut h = fh.clone();
                        let mut b = owned_blocks(&h.story);
                        remap.blocks(&mut b);
                        h.story = Story::from_blocks(b);
                        // A part name of its own, so its kept relationships go with it.
                        let name = self.fresh_hf_part_name(h.kind);
                        if let Some(old) = &fh.part_name {
                            if let Some(rels) = src.package.part_rels.get(old) {
                                Arc::make_mut(&mut self.doc.package)
                                    .part_rels
                                    .insert(name.clone(), rels.clone());
                            }
                            wanted.extend(docx_pkg::related_parts(src, old));
                        }
                        h.part_name = Some(name);
                        self.doc.headers_footers.push(h);
                        (self.doc.headers_footers.len() - 1) as u32
                    }
                };
                hf_map.insert(id, new_id);
            }
        }
        remap.hf = Some(hf_map);
        if !wanted.is_empty() {
            let pkg = Arc::make_mut(&mut self.doc.package);
            for p in src
                .package
                .parts
                .iter()
                .filter(|p| wanted.contains(&p.name))
            {
                if !pkg
                    .parts
                    .iter()
                    .any(|x| x.name.eq_ignore_ascii_case(&p.name))
                {
                    pkg.parts.push(p.clone());
                    if let Some(r) = src.package.part_rels.get(&p.name) {
                        pkg.part_rels.insert(p.name.clone(), r.clone());
                    }
                }
            }
        }
        remap.blocks(&mut blocks);
        self.import_comments(src, &mut blocks);
        if mode == PasteMode::Merge {
            self.merge_formatting(src, &mut blocks, pos);
        }
        // Bookmarks whose names already exist here are not duplicated.
        let names: BTreeSet<String> = self
            .doc
            .body
            .paragraph_paths()
            .iter()
            .filter_map(|p| self.doc.body.paragraph(p))
            .flat_map(|p| p.markers.iter())
            .filter_map(|m| match &m.kind {
                MarkerKind::BookmarkStart { name, .. } => Some(name.clone()),
                // Column bookmarks and others kept verbatim.
                MarkerKind::Opaque(op) => match docx_pkg::opaque_bookmark(op) {
                    Some((true, _, name)) => name,
                    _ => None,
                },
                _ => None,
            })
            .collect();
        if !names.is_empty() {
            strip_bookmarks(&mut blocks, &names);
        }
        blocks
    }

    /// Pasted section breaks end in front of the section at `pos`. Where that section
    /// has a header or footer of its own that shows the same as what the pasted breaks
    /// pass on for that type (the last of them that has one; it took it over when the
    /// breaks were cut), it links to the previous section again: what it shows is
    /// unchanged, and cutting section breaks and pasting them back gives back the
    /// original sections.
    fn relink_landing_section(&mut self, src: &Document, blocks: &[Block], pos: &DocPos) {
        if pos.story != StoryId::Body {
            return;
        }
        let breaks: Vec<&aw_model::SectionProps> = blocks
            .iter()
            .filter_map(|b| b.as_paragraph())
            .filter_map(|p| p.props.section.as_deref())
            .collect();
        if breaks.is_empty() {
            return;
        }
        let loc = self.section_loc(pos.path.top_index());
        let current = self.section_props(loc);
        let passed_on = |kind: aw_model::HdrFtrKind, footer: bool| {
            breaks.iter().rev().find_map(|s| {
                let refs = if footer { &s.footers } else { &s.headers };
                refs.iter().find(|r| r.kind == kind).copied()
            })
        };
        let linked = &self.st.linked_hf;
        let same = |own: &HdrFtrRef, footer: bool| {
            // Only a reference the section took over when breaks were deleted (a header
            // of its own stays its own, as in Word).
            linked.contains(&(footer, *own))
                && passed_on(own.kind, footer).is_some_and(|p| {
                    match (self.doc.header_footer(own.id), src.header_footer(p.id)) {
                        (Some(a), Some(b)) => a.kind == b.kind && same_header_footer(a, b),
                        _ => false,
                    }
                })
        };
        let headers: Vec<HdrFtrRef> = current
            .headers
            .iter()
            .filter(|r| same(r, false))
            .copied()
            .collect();
        let footers: Vec<HdrFtrRef> = current
            .footers
            .iter()
            .filter(|r| same(r, true))
            .copied()
            .collect();
        if headers.is_empty() && footers.is_empty() {
            return;
        }
        self.st
            .linked_hf
            .retain(|(footer, r)| !(if *footer { &footers } else { &headers }).contains(r));
        if let Some(s) = self.section_props_mut(loc) {
            s.headers.retain(|r| !headers.contains(r));
            s.footers.retain(|r| !footers.contains(r));
        }
    }

    /// A header/footer part name no part of this document uses.
    fn fresh_hf_part_name(&self, kind: aw_model::HfType) -> String {
        let base = match kind {
            aw_model::HfType::Header => "header",
            aw_model::HfType::Footer => "footer",
        };
        let pkg = &self.doc.package;
        (1..)
            .map(|i| format!("word/{base}{i}.xml"))
            .find(|n| {
                !self.doc.headers_footers.iter().any(|h| {
                    h.part_name
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(n))
                }) && !pkg.parts.iter().any(|p| p.name.eq_ignore_ascii_case(n))
                    && !pkg.part_rels.keys().any(|k| k.eq_ignore_ascii_case(n))
            })
            .unwrap_or_default()
    }

    /// Anchor the fragment's comments here (Word moves a cut comment with its text and
    /// copies a copied one): a comment this document has with the same body and no
    /// anchor left (its text was cut) keeps its id; any other gets a new id and its body
    /// is added to the comments part. Anchors without a body are dropped.
    fn import_comments(&mut self, src: &Document, blocks: &mut [Block]) {
        let mut used = BTreeSet::new();
        anchors::comments_in_blocks(blocks.iter(), &mut used);
        if used.is_empty() {
            return;
        }
        let frag: BTreeMap<i64, docx_pkg::CommentBody> = docx_pkg::comment_bodies(src, Some(&used))
            .into_iter()
            .map(|b| (b.id, b))
            .collect();
        let dest_ids = docx_pkg::comment_ids(&self.doc);
        let anchored = anchors::anchored_comments(&self.doc);
        let dest: BTreeMap<i64, docx_pkg::CommentBody> =
            docx_pkg::comment_bodies(&self.doc, Some(&used))
                .into_iter()
                .map(|b| (b.id, b))
                .collect();
        let mut next = dest_ids
            .iter()
            .chain(anchored.iter())
            .max()
            .map_or(0, |m| m.saturating_add(1));
        let mut map: BTreeMap<i64, Option<i64>> = BTreeMap::new();
        let mut add = Vec::new();
        let mut deleted = docx_pkg::deleted_comments(&self.doc);
        let deleted_before = deleted.len();
        // A copy's paragraphs get paragraph ids no comment here or in the fragment uses.
        let mut taken = docx_pkg::comment_para_ids(&self.doc);
        taken.extend(docx_pkg::comment_para_ids(src));
        let mut seed: u32 = 0x1A00_0000 ^ ((next as u32).wrapping_mul(0x9E37_79B9) & 0x0FFF_FFFF);
        let mut fresh = |_: &str| loop {
            seed = seed.wrapping_add(0x0001_0F07) & 0x7FFF_FFFF;
            let v = format!("{:08X}", seed.max(1));
            if taken.insert(v.clone()) {
                break v;
            }
        };
        let mut moved_ids = BTreeSet::new();
        for &id in &used {
            let Some(body) = frag.get(&id) else {
                map.insert(id, None);
                continue;
            };
            let moved = !anchored.contains(&id) && dest.get(&id).is_some_and(|d| d.xml == body.xml);
            if moved {
                deleted.remove(&id);
                moved_ids.insert(id);
            } else {
                add.push(body.renumbered_with_para_ids(next, &mut fresh));
                map.insert(id, Some(next));
                next = next.saturating_add(1);
            }
        }
        if deleted.len() != deleted_before {
            docx_pkg::set_deleted_comments(&mut self.doc, &deleted);
        }
        docx_pkg::add_comments(&mut self.doc, &add);
        // A copied thread stays a thread (replies point at the copied parent) and keeps
        // its resolved state; a moved comment kept its own.
        let states: BTreeMap<i64, docx_pkg::CommentState> = docx_pkg::comment_states(src)
            .into_iter()
            .filter_map(|(id, st)| {
                let new = (*map.get(&id)?)?;
                let parent = st.parent.and_then(|p| match map.get(&p) {
                    Some(Some(np)) => Some(*np),
                    _ => moved_ids.contains(&p).then_some(p),
                });
                Some((new, docx_pkg::CommentState { parent, ..st }))
            })
            .collect();
        docx_pkg::add_comment_states(&mut self.doc, &states);
        anchors::remap_comments(blocks, &map);
    }

    /// The destination id for fragment style `id` (by name; added when missing).
    fn import_style(&mut self, src: &Document, id: &str, depth: u32) -> Option<String> {
        let s = src.styles.get(id)?;
        if let Some(d) = self.doc.styles.by_name(&s.name) {
            return Some(d.id.clone());
        }
        if depth > 16 {
            return None;
        }
        let mut new: Style = s.clone();
        new.is_default = false;
        let mut new_id = new.id.clone();
        let mut n = 1;
        while self.doc.styles.get(&new_id).is_some() {
            new_id = format!("{}{}", s.id, n);
            n += 1;
        }
        new.id = new_id.clone();
        let refs = [new.based_on.take(), new.link.take(), new.next.take()];
        Arc::make_mut(&mut self.doc.styles).styles.push(new);
        let mapped: Vec<Option<String>> = refs
            .into_iter()
            .map(|r| match r {
                Some(r) if r == id => Some(new_id.clone()),
                Some(r) => self.import_style(src, &r, depth + 1),
                None => None,
            })
            .collect();
        if let Some(st) = Arc::make_mut(&mut self.doc.styles).get_mut(&new_id) {
            st.based_on = mapped[0].clone();
            st.link = mapped[1].clone();
            st.next = mapped[2].clone();
        }
        // A style's own list (List Bullet, list styles) points at fragment numbering.
        let style_num = self
            .doc
            .styles
            .get(&new_id)
            .and_then(|st| st.para.numbering)
            .filter(|n| n.num_id != 0);
        if let Some(n) = style_num {
            let mapped = self.import_num(src, n.num_id);
            if let Some(st) = Arc::make_mut(&mut self.doc.styles).get_mut(&new_id) {
                st.para.numbering = mapped.map(|num_id| NumRef {
                    num_id,
                    ilvl: n.ilvl,
                });
            }
        }
        Some(new_id)
    }

    /// The destination num for fragment num `n`: the same list when this document has
    /// an identical definition (same-document copies continue their list), else a copy.
    fn import_num(&mut self, src: &Document, n: u32) -> Option<u32> {
        let num = src.numbering.num(n)?;
        let abs = src.numbering.abstract_num(num.abstract_id)?;
        let same_abs = self
            .doc
            .numbering
            .abstracts
            .iter()
            .find(|a| a.nsid == abs.nsid && a.levels == abs.levels)
            .map(|a| a.id);
        if let Some(a) = same_abs {
            if let Some(existing) = self
                .doc
                .numbering
                .nums
                .iter()
                .find(|x| x.id == n && x.abstract_id == a && x.overrides == num.overrides)
                .or_else(|| {
                    self.doc
                        .numbering
                        .nums
                        .iter()
                        .find(|x| x.abstract_id == a && x.overrides == num.overrides)
                })
            {
                return Some(existing.id);
            }
            let numbering = Arc::make_mut(&mut self.doc.numbering);
            let id = numbering.next_num_id();
            numbering.nums.push(Num {
                id,
                abstract_id: a,
                overrides: num.overrides.clone(),
                extra: Vec::new(),
            });
            return Some(id);
        }
        let numbering = Arc::make_mut(&mut self.doc.numbering);
        let new_abs = numbering.next_abstract_id();
        let mut a = abs.clone();
        a.id = new_abs;
        if numbering.abstracts.iter().any(|x| x.nsid == a.nsid) {
            a.nsid = Some(format!("{:08X}", 0x4157_0000u32.wrapping_add(new_abs)));
        }
        numbering.abstracts.push(a);
        let id = numbering.next_num_id();
        numbering.nums.push(Num {
            id,
            abstract_id: new_abs,
            overrides: num.overrides.clone(),
            extra: Vec::new(),
        });
        Some(id)
    }

    /// Merge Formatting (§10.2): destination paragraph formatting and the formatting at
    /// the paste point; bold/italic/underline kept where they cover part of the text.
    fn merge_formatting(&self, src: &Document, blocks: &mut [Block], pos: &DocPos) {
        let dest_props = self.para_at(pos).map(|p| {
            let mut props = p.props.clone();
            props.section = None;
            props.numbering = None;
            props
        });
        let insertion = (*self.typing_attrs(pos).props).clone();
        // Resolved b/i/u of every span, to know what covers only part of the text.
        let mut flags: Vec<(bool, bool, bool)> = Vec::new();
        fn spans_of<'a>(
            blocks: &'a [Block],
            out: &mut Vec<(&'a Paragraph, Option<String>)>,
            ts: Option<String>,
        ) {
            for b in blocks {
                match b {
                    Block::Paragraph(p) => out.push((p, ts.clone())),
                    Block::Table(t) => {
                        for r in &t.rows {
                            for c in &r.cells {
                                spans_of(&c.blocks, out, t.props.style.clone());
                            }
                        }
                    }
                    Block::Opaque(_) => {}
                }
            }
        }
        let mut paras = Vec::new();
        spans_of(blocks, &mut paras, None);
        for (p, ts) in &paras {
            for s in &p.spans {
                let r = src.resolve_run(p.props.style.as_deref(), &s.props, ts.as_deref());
                flags.push((r.bold, r.italic, r.underline != UnderlineStyle::None));
            }
        }
        let all = |f: fn(&(bool, bool, bool)) -> bool| !flags.is_empty() && flags.iter().all(f);
        let keep_b = !all(|x| x.0);
        let keep_i = !all(|x| x.1);
        let keep_u = !all(|x| x.2);
        let mut it = flags.into_iter();
        fn apply(
            blocks: &mut [Block],
            it: &mut std::vec::IntoIter<(bool, bool, bool)>,
            dest: &Option<aw_model::ParaProps>,
            insertion: &RunProps,
            keep: (bool, bool, bool),
        ) {
            for b in blocks {
                match b {
                    Block::Paragraph(p) => {
                        if let Some(d) = dest {
                            let section = p.props.section.take();
                            p.props = d.clone();
                            p.props.section = section;
                        }
                        p.mark = Arc::new(insertion.clone());
                        for s in &mut p.spans {
                            let (b, i, u) = it.next().unwrap_or((false, false, false));
                            let mut n = insertion.clone();
                            if keep.0 && b {
                                n.bold = Some(true);
                            }
                            if keep.1 && i {
                                n.italic = Some(true);
                            }
                            if keep.2 && u {
                                n.underline = Some(aw_model::Underline {
                                    style: UnderlineStyle::Single,
                                    color: None,
                                });
                            }
                            s.props = Arc::new(n);
                        }
                        p.normalize();
                    }
                    Block::Table(t) => {
                        for r in &mut t.rows {
                            for c in &mut r.cells {
                                apply(&mut c.blocks, it, &None, insertion, keep);
                            }
                        }
                    }
                    Block::Opaque(_) => {}
                }
            }
        }
        apply(
            blocks,
            &mut it,
            &dest_props,
            &insertion,
            (keep_b, keep_i, keep_u),
        );
    }

    /// `pos` is offset 0 of an empty last top-level paragraph of its story.
    fn is_empty_story_end(&self, pos: &DocPos) -> bool {
        let st = self.story_of(pos.story);
        pos.offset == 0
            && pos.path.0.len() == 1
            && pos.path.0[0] as usize + 1 == st.blocks.len()
            && st.paragraph(&pos.path).is_some_and(Paragraph::is_empty)
    }

    /// After pasting a fragment that ends with a final paragraph mark into an empty last
    /// paragraph (`caret` is the start of that paragraph, now after the pasted blocks):
    /// the pasted last paragraph takes its place. Its markers move along. Returns the
    /// caret (end of the pasted text).
    fn drop_empty_final_paragraph(&mut self, caret: &DocPos) -> DocPos {
        let story = caret.story;
        let i = caret.path.0.first().copied().unwrap_or(0) as usize;
        if caret.path.0.len() != 1 || i == 0 {
            return caret.clone();
        }
        let ok = {
            let st = self.story_of(story);
            i + 1 == st.blocks.len()
                && st
                    .paragraph(&caret.path)
                    .is_some_and(|p| p.is_empty() && p.props.section.is_none())
                && st.paragraph(&BlockPath::top(i - 1)).is_some()
        };
        if !ok {
            return caret.clone();
        }
        let Some(mut blocks) = self.doc.story_mut(story).and_then(|st| blocks_mut(st, &[])) else {
            return caret.clone();
        };
        let Some(Block::Paragraph(gone)) = blocks.remove(i) else {
            return caret.clone();
        };
        let prev = BlockPath::top(i - 1);
        let len = match blocks.paragraph_mut(i - 1) {
            Some(p) => {
                if !gone.markers.is_empty() {
                    let at = p.len();
                    ops::insert_piece(
                        p,
                        at,
                        Piece {
                            markers: gone.markers,
                            ..Piece::default()
                        },
                    );
                }
                p.len()
            }
            None => 0,
        };
        self.st
            .touched
            .retain(|(s, p)| !(*s == story && *p == caret.path));
        self.st.touched.push((story, prev.clone()));
        DocPos::new(story, prev, len)
    }

    /// Insert fragment blocks at `pos` (§10.1 paste semantics). Returns the caret.
    fn insert_blocks_at(
        &mut self,
        pos: &DocPos,
        mut blocks: Vec<Block>,
        open_end: bool,
        mode: PasteMode,
    ) -> DocPos {
        let story = pos.story;
        if blocks.is_empty() {
            return pos.clone();
        }
        // One open paragraph: runs go into the destination paragraph.
        if blocks.len() == 1
            && open_end
            && let Block::Paragraph(p) = &blocks[0]
        {
            let mut piece = Piece::of_paragraph(p);
            let mut at = pos.offset;
            if self.options.smart_cut_paste
                && let Some(dest) = self.para_at(pos)
            {
                // Smart paste: keep words apart on each side.
                let o = crate::units::floor_char(&dest.text, at as usize);
                let before = dest.text[..o].chars().next_back().is_some_and(is_word_char);
                let after = dest.text[o..].chars().next().is_some_and(is_word_char);
                let first = piece.text.chars().next().is_some_and(is_word_char);
                let last = piece.text.chars().next_back().is_some_and(is_word_char);
                let mut tmp = Paragraph {
                    text: std::mem::take(&mut piece.text),
                    spans: std::mem::take(&mut piece.spans),
                    objects: std::mem::take(&mut piece.objects),
                    markers: std::mem::take(&mut piece.markers),
                    ..Paragraph::default()
                };
                if before
                    && first
                    && let Some(a) = tmp.spans.first().map(ops::SpanAttrs::of)
                {
                    ops::insert_text(&mut tmp, 0, " ", &a);
                }
                if after
                    && last
                    && let Some(z) = tmp.spans.last().map(ops::SpanAttrs::of)
                {
                    let n = tmp.len();
                    ops::insert_text(&mut tmp, n, " ", &z);
                }
                piece = Piece::of_paragraph(&tmp);
            }
            let len = piece.len();
            if let Some(p) = self.para_mut(story, &pos.path) {
                at = at.min(p.len());
                ops::insert_piece(p, at, piece);
            }
            return pos.with_offset(at + len);
        }
        let prefix = container_of(&pos.path).to_vec();
        let i = pos.path.last();
        let first_para = matches!(blocks.first(), Some(Block::Paragraph(_)));
        let last_open = open_end && matches!(blocks.last(), Some(Block::Paragraph(_)));
        let last = if last_open { blocks.pop() } else { None };
        let tail_index = if pos.offset == 0 && (!first_para || !open_end) {
            // Insert before the destination paragraph, which becomes the tail.
            let n = blocks.len();
            if let Some(mut b) = self
                .doc
                .story_mut(story)
                .and_then(|st| blocks_mut(st, &prefix))
            {
                for (k, blk) in blocks.into_iter().enumerate() {
                    b.insert(i + k, blk);
                }
            }
            i + n
        } else {
            let Some(_) = self
                .doc
                .story_mut(story)
                .and_then(|st| ops::split_paragraph(st, &pos.path, pos.offset))
            else {
                return pos.clone();
            };
            let mut rest = blocks;
            let b0 = match first_para.then(|| rest.remove(0)) {
                Some(Block::Paragraph(p)) => Some(p),
                Some(other) => {
                    rest.insert(0, other);
                    None
                }
                None => None,
            };
            if let Some(b0) = b0
                && let Some(head) = self.para_mut(story, &pos.path)
            {
                // The head's mark is now the first pasted paragraph's (Word's model:
                // formatting lives in the mark). The split moved any section break of
                // the destination paragraph to the tail.
                ops::append(head, &b0);
                if mode == PasteMode::KeepSource {
                    head.props = b0.props.clone();
                    head.mark = b0.mark.clone();
                }
                // Its text now ends where the pasted paragraph's did (a text file's line).
                head.line_end = b0.line_end;
            }
            let n = rest.len();
            if let Some(mut b) = self
                .doc
                .story_mut(story)
                .and_then(|st| blocks_mut(st, &prefix))
            {
                for (k, blk) in rest.into_iter().enumerate() {
                    b.insert(i + 1 + k, blk);
                }
            }
            i + 1 + n
        };
        let tail = path_in(&prefix, tail_index);
        self.st.touched.push((story, tail.clone()));
        match last {
            Some(Block::Paragraph(lp)) => {
                let len = lp.len();
                if let Some(t) = self.para_mut(story, &tail) {
                    ops::insert_piece(t, 0, Piece::of_paragraph(&lp));
                }
                DocPos::new(story, tail, len)
            }
            _ => DocPos::new(story, tail, 0),
        }
    }
}

/// Remove what a story cannot hold from pasted blocks: footnote/endnote references
/// (`notes`) and comment anchors (`comments`), also inside table cells.
fn strip_story_content(blocks: &mut [Block], notes: bool, comments: bool) {
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                if notes {
                    let offsets: Vec<u32> = p
                        .text
                        .match_indices(aw_model::CH_OBJECT)
                        .map(|(o, _)| o as u32)
                        .zip(p.objects.iter())
                        .filter(|(_, o)| {
                            matches!(
                                o,
                                InlineObject::FootnoteRef(_) | InlineObject::EndnoteRef(_)
                            )
                        })
                        .map(|(o, _)| o)
                        .collect();
                    for o in offsets.into_iter().rev() {
                        ops::delete_text(p, o, o + aw_model::CH_OBJECT.len_utf8() as u32);
                    }
                }
                if comments {
                    p.markers.retain(|m| {
                        !matches!(
                            m.kind,
                            MarkerKind::CommentStart { .. }
                                | MarkerKind::CommentEnd { .. }
                                | MarkerKind::CommentRef { .. }
                        )
                    });
                }
            }
            Block::Table(t) => {
                for r in &mut t.rows {
                    for c in &mut r.cells {
                        strip_story_content(&mut c.blocks, notes, comments);
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
}

/// Footnote and endnote ids referenced anywhere in a document.
fn note_references(doc: &Document) -> (BTreeSet<i32>, BTreeSet<i32>) {
    fn walk<'a>(blocks: impl Iterator<Item = &'a Block>, out: &mut (BTreeSet<i32>, BTreeSet<i32>)) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    for o in &p.objects {
                        match o {
                            InlineObject::FootnoteRef(id) => {
                                out.0.insert(id.0);
                            }
                            InlineObject::EndnoteRef(id) => {
                                out.1.insert(id.0);
                            }
                            _ => {}
                        }
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(c.blocks.iter(), out);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    let mut out = (BTreeSet::new(), BTreeSet::new());
    walk(doc.body.blocks.iter().map(|b| &**b), &mut out);
    for hf in &doc.headers_footers {
        walk(hf.story.blocks.iter().map(|b| &**b), &mut out);
    }
    out
}

/// The same note text (after a clipboard round trip, which may normalise markup).
fn same_note(a: &Note, b: &Note) -> bool {
    if a.story == b.story {
        return true;
    }
    let text = |n: &Note| {
        n.story
            .paragraph_paths()
            .iter()
            .filter_map(|p| n.story.paragraph(p).map(Paragraph::plain_text))
            .collect::<Vec<_>>()
    };
    text(a) == text(b)
}

/// A note id not used by `notes`: one more than the largest, or the smallest free
/// positive id when that would overflow. `None` only when every id is taken.
fn unused_note_id(notes: &[Note]) -> Option<i32> {
    let max = notes.iter().map(|n| n.id.0).max().unwrap_or(0).max(0);
    if let Some(next) = max.checked_add(1) {
        return Some(next);
    }
    let used: BTreeSet<i32> = notes.iter().map(|n| n.id.0).collect();
    (1..=i32::MAX).find(|id| !used.contains(id))
}

/// MIME subtype of an image extension for a `data:` URI.
fn image_mime(ext: &str) -> &str {
    match ext {
        "jpg" | "jpe" | "jfif" => "jpeg",
        "svg" => "svg+xml",
        "tif" => "tiff",
        "emf" => "x-emf",
        "wmf" => "x-wmf",
        "ico" => "x-icon",
        other => other,
    }
}

/// Remove bookmarks whose names are in `names` (both their start and end markers).
fn strip_bookmarks(blocks: &mut [Block], names: &BTreeSet<String>) {
    let mut ids = BTreeSet::new();
    fn starts(blocks: &[Block], names: &BTreeSet<String>, ids: &mut BTreeSet<i64>) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    for m in &p.markers {
                        match &m.kind {
                            MarkerKind::BookmarkStart { id, name } if names.contains(name) => {
                                ids.insert(*id);
                            }
                            MarkerKind::Opaque(op) => {
                                if let Some((true, id, Some(name))) = docx_pkg::opaque_bookmark(op)
                                    && names.contains(&name)
                                {
                                    ids.insert(id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            starts(&c.blocks, names, ids);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    fn strip(blocks: &mut [Block], ids: &BTreeSet<i64>) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => p.markers.retain(|m| match &m.kind {
                    MarkerKind::BookmarkStart { id, .. } | MarkerKind::BookmarkEnd { id } => {
                        !ids.contains(id)
                    }
                    MarkerKind::Opaque(op) => {
                        docx_pkg::opaque_bookmark(op).is_none_or(|(_, id, _)| !ids.contains(&id))
                    }
                    _ => true,
                }),
                Block::Table(t) => {
                    for r in &mut t.rows {
                        for c in &mut r.cells {
                            strip(&mut c.blocks, ids);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    starts(blocks, names, &mut ids);
    if !ids.is_empty() {
        strip(blocks, &ids);
    }
}

// --- serialisation ---------------------------------------------------------------------------

pub(crate) fn fragment_to_docx(frag: &Fragment) -> Result<Vec<u8>, aw_docx::DocxError> {
    let mut doc = frag.doc.clone();
    let settings = Arc::make_mut(&mut doc.settings);
    settings.extra.retain(|x| !x.xml.contains(OPEN_END_VAR));
    if frag.open_end {
        settings.extra.retain(|x| !x.xml.contains(FINAL_MARK_VAR));
        settings.extra.push(doc_var(OPEN_END_VAR));
    }
    aw_docx::write_docx(&doc)
}

pub(crate) fn fragment_from_docx(bytes: &[u8]) -> Result<Fragment, aw_docx::DocxError> {
    let (mut doc, _) = aw_docx::read_docx(bytes)?;
    let open_end = doc
        .settings
        .extra
        .iter()
        .any(|x| x.xml.contains(OPEN_END_VAR));
    if open_end {
        Arc::make_mut(&mut doc.settings)
            .extra
            .retain(|x| !x.xml.contains(OPEN_END_VAR));
    }
    crate::core::repair_story(&mut doc.body);
    let labels = own_labels(&doc);
    let plain_text = plain_text(&doc, open_end, &labels, false);
    Ok(Fragment {
        doc,
        open_end,
        plain_text,
    })
}

pub(crate) fn fragment_from_text(text: &str) -> Fragment {
    let text = sanitize_inserted(text);
    let mut doc = aw_model::template::new_blank_document(aw_model::template::Paper::Letter);
    let blocks: Vec<Block> = text
        .split('\n')
        .map(|l| {
            Block::Paragraph(Paragraph::with_text(
                Default::default(),
                l,
                RunProps::default(),
            ))
        })
        .collect();
    doc.body = Story::from_blocks(blocks);
    Fragment {
        doc,
        open_end: true,
        plain_text: text,
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn css_color(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFF_FFFF)
}

fn html_runs(doc: &Document, p: &Paragraph, table_style: Option<&str>, out: &mut String) {
    let mut obj = 0usize;
    for (r, span) in p.spans_with_ranges() {
        let text = &p.text[r.start as usize..r.end as usize];
        let rr = doc.resolve_run(p.props.style.as_deref(), &span.props, table_style);
        if rr.hidden {
            obj += text.matches(aw_model::CH_OBJECT).count();
            continue;
        }
        let mut open = String::new();
        let mut close = String::new();
        if let Some(l) = &span.link {
            let href = l
                .url
                .clone()
                .or_else(|| l.anchor.as_ref().map(|a| format!("#{a}")))
                .unwrap_or_default();
            let _ = write!(open, "<a href=\"{}\">", escape(&href));
            close.insert_str(0, "</a>");
        }
        let tags: [(bool, &str); 6] = [
            (rr.bold, "b"),
            (rr.italic, "i"),
            (rr.underline != UnderlineStyle::None, "u"),
            (rr.strike || rr.dstrike, "s"),
            (rr.vert_align == VertAlign::Superscript, "sup"),
            (rr.vert_align == VertAlign::Subscript, "sub"),
        ];
        for (on, t) in tags {
            if on {
                let _ = write!(open, "<{t}>");
                close.insert_str(0, &format!("</{t}>"));
            }
        }
        let mut style = format!(
            "font-family:'{}';font-size:{}pt",
            escape(&rr.font_ascii),
            rr.size_pt()
        );
        if let Some(c) = rr.color {
            let _ = write!(style, ";color:{}", css_color(c));
        }
        if let Some(h) = rr.highlight.and_then(|h| h.rgb()) {
            let _ = write!(style, ";background-color:{}", css_color(h));
        } else if let Some(f) = rr.shading_fill {
            let _ = write!(style, ";background-color:{}", css_color(f));
        }
        if rr.caps {
            style.push_str(";text-transform:uppercase");
        }
        if rr.small_caps {
            style.push_str(";font-variant:small-caps");
        }
        out.push_str(&open);
        let _ = write!(out, "<span style=\"{style}\">");
        for c in text.chars() {
            match c {
                aw_model::CH_OBJECT => {
                    if let Some(InlineObject::Image(img)) = p.objects.get(obj)
                        && let Some(e) = doc.images.get(img.image)
                    {
                        let data = base64::engine::general_purpose::STANDARD.encode(&e.bytes);
                        let _ = write!(
                            out,
                            "<img src=\"data:image/{};base64,{}\" width=\"{}\" height=\"{}\" alt=\"{}\">",
                            escape(image_mime(&e.ext)),
                            data,
                            (aw_model::emu_to_pt(img.cx) * 96.0 / 72.0).round(),
                            (aw_model::emu_to_pt(img.cy) * 96.0 / 72.0).round(),
                            escape(img.descr.as_deref().unwrap_or(&img.name))
                        );
                    } else if let Some(InlineObject::Field { cached, .. }) = p.objects.get(obj) {
                        out.push_str(&escape(cached));
                    }
                    obj += 1;
                }
                aw_model::CH_LINE_BREAK | aw_model::CH_PAGE_BREAK | aw_model::CH_COLUMN_BREAK => {
                    out.push_str("<br>")
                }
                '\t' => out.push_str("<span style=\"white-space:pre\">\t</span>"),
                aw_model::CH_SOFT_HYPHEN => out.push_str("&shy;"),
                aw_model::CH_NB_HYPHEN => out.push('\u{2011}'),
                c => out.push_str(&escape(&c.to_string())),
            }
        }
        out.push_str("</span>");
        out.push_str(&close);
    }
}

fn html_blocks(doc: &Document, blocks: &[&Block], table_style: Option<&str>, out: &mut String) {
    // Open list: (kind tag, depth).
    let mut list: Option<&'static str> = None;
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                let rp = doc.resolve_para(&p.props, table_style);
                let tag_list = rp.numbering.and_then(|n| {
                    doc.numbering.level(n.num_id, n.ilvl).map(|l| {
                        if l.num_fmt == NumFmt::Bullet {
                            "ul"
                        } else {
                            "ol"
                        }
                    })
                });
                if list != tag_list {
                    if let Some(t) = list {
                        let _ = write!(out, "</{t}>");
                    }
                    if let Some(t) = tag_list {
                        let _ = write!(out, "<{t}>");
                    }
                    list = tag_list;
                }
                let align = match rp.jc {
                    aw_model::Justify::Center => "center",
                    aw_model::Justify::Right => "right",
                    aw_model::Justify::Both | aw_model::Justify::Distribute => "justify",
                    _ => "left",
                };
                let tag = if list.is_some() {
                    "li".to_owned()
                } else {
                    match doc.heading_level(p) {
                        Some(l) if l <= 6 => format!("h{l}"),
                        _ => "p".to_owned(),
                    }
                };
                let _ = write!(
                    out,
                    "<{tag} style=\"text-align:{align};margin:0 0 {}pt 0\">",
                    rp.space_after as f32 / 20.0
                );
                html_runs(doc, p, table_style, out);
                if p.is_empty() {
                    out.push_str("&nbsp;");
                }
                let _ = write!(out, "</{tag}>");
            }
            Block::Table(t) => {
                if let Some(tl) = list.take() {
                    let _ = write!(out, "</{tl}>");
                }
                out.push_str("<table style=\"border-collapse:collapse\">");
                for (ri, r) in t.rows.iter().enumerate() {
                    out.push_str("<tr>");
                    let grid = row_grid(r);
                    for (ci, c) in r.cells.iter().enumerate() {
                        if c.props.v_merge == Some(aw_model::VMerge::Continue) {
                            continue;
                        }
                        let span = grid.get(ci).map_or(1, |g| g.1);
                        let mut rowspan = 1;
                        if c.props.v_merge == Some(aw_model::VMerge::Restart) {
                            let start = grid.get(ci).map_or(0, |g| g.0);
                            for below in &t.rows[ri + 1..] {
                                let bg = row_grid(below);
                                match bg.iter().position(|g| g.0 == start) {
                                    Some(bi)
                                        if below.cells[bi].props.v_merge
                                            == Some(aw_model::VMerge::Continue) =>
                                    {
                                        rowspan += 1
                                    }
                                    _ => break,
                                }
                            }
                        }
                        let _ = write!(
                            out,
                            "<td style=\"border:1px solid #000;padding:0 5.4pt;vertical-align:top\""
                        );
                        if span > 1 {
                            let _ = write!(out, " colspan=\"{span}\"");
                        }
                        if rowspan > 1 {
                            let _ = write!(out, " rowspan=\"{rowspan}\"");
                        }
                        out.push('>');
                        let inner: Vec<&Block> = c.blocks.iter().collect();
                        html_blocks(doc, &inner, t.props.style.as_deref(), out);
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
            Block::Opaque(_) => {}
        }
    }
    if let Some(t) = list {
        let _ = write!(out, "</{t}>");
    }
}

pub(crate) fn fragment_to_html(frag: &Fragment) -> String {
    let mut out =
        String::from("<html><head><meta charset=\"utf-8\"></head><body>\n<!--StartFragment-->");
    let doc = &frag.doc;
    let blocks: Vec<&Block> = doc.body.blocks.iter().map(|b| &**b).collect();
    let n = blocks.len();
    if frag.open_end && n >= 1 {
        // The open last paragraph is inline content (a word or phrase).
        html_blocks(doc, &blocks[..n - 1], None, &mut out);
        if let Block::Paragraph(p) = blocks[n - 1] {
            if n == 1 {
                html_runs(doc, p, None, &mut out);
            } else if !p.is_empty() {
                html_blocks(doc, &blocks[n - 1..], None, &mut out);
            }
        }
    } else {
        html_blocks(doc, &blocks, None, &mut out);
    }
    out.push_str("<!--EndFragment-->\n</body></html>");
    out
}
