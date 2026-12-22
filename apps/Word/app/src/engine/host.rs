//! [`EditorHost`]: the real, `aw-edit`-backed [`DocumentHost`].
//!
//! It owns the editor, the incremental layouter (through [`LayoutEngine`]), the shared
//! `FontSystem`, the page renderer, the proofing worker and the clipboard worker. Every
//! change goes through [`EditorHost::refresh`], which re-lays out (on the UI thread when
//! cheap, else in the background), schedules spell checks, refreshes word counts and
//! search hits, and rebuilds the ribbon state only when its inputs changed.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use aw_edit::{AutoCorrectOptions, Counts, Editor, FindHit, Fragment};
use aw_layout::{LayoutDoc, LayoutOptions};
use aw_model::template::{Paper, new_blank_document_with_lang};
use aw_model::{Document, Selection, StoryId};
use aw_spell::SpellOptions;
use aw_text::FontSystem;
use eframe::egui;

use super::canvas::CanvasState;
use super::clipboard::SystemClipboard;
use super::files::{self, RecoverItem, RecoverMeta};
use super::layout_job::LayoutEngine;
use super::proofing::{self, Proofing};
use super::render::PageRenderer;
use super::state::{self, Extras};
use crate::command::{AppCommand, FindQuery, PdfOptions, PrintSettings, SaveFormat, TemplateKind};
use crate::host::{
    CommandOutcome, DocProperties, DocStatus, DocumentHost, HostError, OutlineEntry,
    ProofingStatus, RibbonState, SearchResultEntry, SearchStatus, StyleInfo, ViewState,
    WordCountStats,
};
use crate::identity;
use crate::settings::Settings;

/// How long a host message stays in the status bar.
pub const MESSAGE_SECS: u64 = 6;
/// Documents with more top-level blocks than this count words on a worker thread.
pub const SYNC_COUNT_BLOCKS: usize = 400;

/// Options the host takes from the user's settings at startup.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// File > Options > User name (core `lastModifiedBy`).
    pub user_name: String,
    pub autocorrect: AutoCorrectOptions,
    pub smart_cut_paste: bool,
    pub show_hidden_text: bool,
    /// "Check spelling as you type".
    pub spelling: bool,
    pub spell_options: SpellOptions,
    /// Proofing dictionary ("en_US").
    pub language: String,
    pub ctrl_click_follows_hyperlink: bool,
    /// `$XDG_RUNTIME_DIR/axentra-word` (print spool files).
    pub runtime_dir: PathBuf,
    /// Where crashed sessions left AutoRecover snapshots (offered at startup).
    pub recovery_dir: Option<PathBuf>,
    /// The AutoRecover folder, whose files are temporary: a file opened from it opens as
    /// a recovered unsaved document and nothing is saved into it (set even when the
    /// recovery prompt is off, as in QA runs).
    pub autorecover_folder: Option<PathBuf>,
    /// Keep the last AutoRecover snapshot when the window closes without saving.
    pub keep_last_autorecovered: bool,
    /// Paper of new documents.
    pub paper: Paper,
    /// Editing language of new documents ("en-US").
    pub doc_lang: Option<String>,
    /// Use the system clipboard (arboard). Off for tests.
    pub system_clipboard: bool,
    /// Allow background layout (off for deterministic screenshots and tests).
    pub background_layout: bool,
    /// Dark page in dark mode.
    pub dark_page: bool,
    /// Count words on a worker for big documents.
    pub background_counts: bool,
    /// Word counts include footnotes and endnotes (Word Count's checkbox).
    pub count_notes: bool,
    /// Formatting marks always shown (Options > Display).
    pub marks: super::render::MarkSet,
    /// Options > Advanced "Typing replaces selected text" (off: typing goes in front of
    /// the selection and keeps it).
    pub typing_replaces_selection: bool,
}

impl HostConfig {
    /// From the settings file and the user's folders.
    pub fn from_settings(settings: &Settings, paths: &crate::paths::Paths) -> Self {
        let mut cfg = Self {
            runtime_dir: paths.runtime_dir.clone(),
            recovery_dir: Some(paths.autorecover_dir()),
            autorecover_folder: Some(paths.autorecover_dir()),
            paper: Paper::from_locale(),
            doc_lang: aw_model::template::locale_language_tag(),
            system_clipboard: true,
            background_layout: true,
            background_counts: true,
            ..Self::headless(paths.runtime_dir.clone())
        };
        cfg.update_from_settings(settings);
        cfg
    }

    /// Take the settings-file part (File > Options) from `settings`; folders, clipboard
    /// and threading choices are left alone.
    pub fn update_from_settings(&mut self, settings: &Settings) {
        let ac = &settings.autocorrect;
        self.autocorrect = AutoCorrectOptions {
            smart_quotes: ac.smart_quotes,
            dashes: ac.dashes,
            symbols: ac.replace_text,
            capitalize_sentences: ac.capitalize_sentences,
            capitalize_days: ac.capitalize_days,
            auto_bullets: ac.bulleted_lists,
            auto_numbering: ac.numbered_lists,
            auto_hyperlinks: ac.hyperlinks,
            ordinals_superscript: ac.ordinals,
            correct_two_initial_capitals: ac.two_initial_capitals,
            replace_text: ac.replace_text,
            fractions: ac.fractions,
            border_lines: ac.border_lines,
            ..AutoCorrectOptions::default()
        };
        let pr = &settings.proofing;
        self.user_name = settings.user_name.clone();
        self.smart_cut_paste = settings.editing.smart_cut_and_paste;
        self.show_hidden_text = settings.display.show_hidden_text;
        self.spelling = pr.check_spelling_as_you_type;
        self.spell_options = SpellOptions {
            ignore_uppercase: pr.ignore_uppercase_words,
            ignore_words_with_numbers: pr.ignore_words_with_numbers,
            ignore_internet_and_file_addresses: pr.ignore_internet_addresses,
            flag_repeated_words: true,
        };
        self.language = if pr.language.trim().is_empty() {
            "en_US".into()
        } else {
            pr.language.clone()
        };
        self.ctrl_click_follows_hyperlink = settings.editing.ctrl_click_follows_hyperlink;
        self.dark_page = settings.display.dark_page_in_dark_mode;
        self.count_notes = pr.word_count_include_notes;
        let d = &settings.display;
        self.marks = super::render::MarkSet {
            tabs: d.show_tab_characters,
            spaces: d.show_spaces,
            paragraphs: d.show_paragraph_marks,
        };
        self.typing_replaces_selection = settings.editing.typing_replaces_selection;
        self.keep_last_autorecovered = settings.save.keep_last_autorecovered;
    }

    /// No system clipboard, no spell checker, deterministic layout: for tests and
    /// headless tools.
    pub fn headless(runtime_dir: PathBuf) -> Self {
        Self {
            user_name: String::new(),
            autocorrect: AutoCorrectOptions::default(),
            smart_cut_paste: true,
            show_hidden_text: false,
            spelling: false,
            spell_options: SpellOptions::default(),
            language: "en_US".into(),
            ctrl_click_follows_hyperlink: true,
            runtime_dir,
            recovery_dir: None,
            autorecover_folder: None,
            keep_last_autorecovered: false,
            paper: Paper::Letter,
            doc_lang: None,
            system_clipboard: false,
            background_layout: false,
            dark_page: false,
            background_counts: false,
            count_notes: false,
            marks: super::render::MarkSet::default(),
            typing_replaces_selection: true,
        }
    }
}

/// Navigation-pane / Find state.
#[derive(Default)]
pub(crate) struct FindState {
    pub query: Option<FindQuery>,
    pub hits: Vec<FindHit>,
    pub hits_rev: Option<u64>,
    pub current: Option<usize>,
    /// Highlight every hit (Navigation pane search) or only step (dialog).
    pub highlight: bool,
}

/// A finished count: revision, selection, whole document, selection only.
type CountsResult = (u64, Selection, Counts, Option<Counts>);

/// Word counts, refreshed per revision (on a worker for big documents).
#[derive(Default)]
pub(crate) struct CountsCache {
    pub rev: Option<u64>,
    pub sel: Option<Selection>,
    pub doc: Counts,
    pub sel_counts: Option<Counts>,
    pending: Option<Receiver<CountsResult>>,
}

/// AutoRecover bookkeeping for this window.
pub(crate) struct AutorecoverState {
    pub id: String,
    pub last_rev: Option<u64>,
    pub files: Option<(PathBuf, PathBuf)>,
    /// "Keep the last AutoRecovered version if I close without saving".
    pub keep_on_close: bool,
    /// The text format kept beside the snapshots ([`files::text_record_path`]).
    pub text_record: Option<PathBuf>,
}

impl Drop for AutorecoverState {
    /// A clean close removes this window's snapshot (crashes leave it for recovery).
    /// A snapshot left at close belongs to changes that were not saved: with
    /// `keep_on_close` it is kept for Recover Unsaved Documents, as Word does.
    fn drop(&mut self) {
        if let Some((d, j)) = self.files.take() {
            if self.keep_on_close {
                files::keep_unsaved_autorecover(&d, &j);
            } else {
                files::remove_autorecover(&d, &j);
            }
        }
        // The text format stays only with a snapshot that is still offered (one the
        // session-end handler wrote under this id).
        if let Some(rec) = self.text_record.take()
            && !rec.with_extension("json").exists()
        {
            let _ = std::fs::remove_file(rec);
        }
    }
}

/// The copy of an interrupted save this window opened (see
/// [`crate::paths::interrupted_save`]): removed once the document is saved, or when the
/// window closes or opens another document without saving (the user chose to leave the
/// file as it is). A crash leaves it, so the next start offers it again.
pub(crate) struct InterruptedCopy(pub PathBuf);

impl Drop for InterruptedCopy {
    fn drop(&mut self) {
        crate::paths::remove_interrupted_save(&self.0);
    }
}

#[derive(Clone, Debug, PartialEq)]
struct RibbonKey {
    rev: u64,
    sel: Selection,
    painter: bool,
    extras: (bool, bool, bool, bool, bool, crate::command::MarkupView),
    styles_ptr: usize,
}

/// The aw-edit-backed document host.
pub struct EditorHost {
    pub(crate) cfg: HostConfig,
    pub(crate) editor: Editor,
    pub(crate) fonts: Arc<FontSystem>,
    pub(crate) layout: LayoutEngine,
    pub(crate) renderer: Option<PageRenderer>,
    pub(crate) proof: Proofing,
    pub(crate) clip: SystemClipboard,
    pub(crate) path: Option<PathBuf>,
    pub(crate) title: String,
    pub(crate) ribbon: RibbonState,
    ribbon_key: Option<RibbonKey>,
    styles: Vec<StyleInfo>,
    styles_key: (usize, usize),
    pub(crate) extras: Extras,
    pub(crate) show_marks: bool,
    pub(crate) message: Option<(String, Instant)>,
    /// What the last save could not keep, for [`DocumentHost::take_save_notes`].
    save_notes: Vec<String>,
    /// Lines of the yellow info bar (tracked changes, compatibility mode...).
    pub(crate) info_bar: Vec<String>,
    pub(crate) find: FindState,
    pub(crate) canvas: CanvasState,
    pub(crate) counts: CountsCache,
    /// The last fragment we copied (fallback when the HTML cannot be read back).
    pub(crate) internal_clip: Option<Fragment>,
    pub(crate) autorec: AutorecoverState,
    pub(crate) recovery: Vec<RecoverItem>,
    pub(crate) recovery_open: bool,
    /// Unsaved changes that the editor does not know about (a recovered document).
    pub(crate) force_dirty: bool,
    /// Last edit positions for Shift+F5.
    pub(crate) edit_positions: VecDeque<aw_model::DocPos>,
    last_rev_seen: u64,
    /// Format Painter armed by Ctrl+Alt+C (not applied on mouse up).
    pub(crate) painter_keyboard: bool,
    pub(crate) ctx: Option<egui::Context>,
    wakers_set: bool,
    pub(crate) proof_key: Option<(u64, aw_model::DocPos)>,
    /// The window had keyboard focus last frame (focus-in reloads the custom dictionary).
    window_focused: bool,
    file_size: Option<u64>,
    /// Encoding and line ends of the plain-text file this document was opened from.
    text_format: Option<files::TextFormat>,
    /// The interrupted save this document was opened from, if it was.
    interrupted_copy: Option<InterruptedCopy>,
    /// The file an unsaved document was recovered from (its interrupted save, or an
    /// AutoRecover snapshot of it): Save As suggests "<name> (Recovered)", never the
    /// file's own name in another folder, where it would replace an unrelated file.
    recovered_from: Option<PathBuf>,
    /// The answer to the File Conversion question (characters a Windows-1252 text file
    /// can't hold), for the document at this revision.
    text_encoding_choice: Option<(u64, files::Unencodable)>,
    /// Total Editing Time, as Word counts it: the time the window is in use (has the
    /// keyboard). Since when it is, while it is.
    opened_at: Option<Instant>,
    /// Seconds the window was in use before `opened_at`, this session.
    editing_secs: u64,
    /// Minutes the file says it was edited before (`app.xml` TotalTime).
    editing_minutes_base: u64,
    untitled: u32,
}

impl EditorHost {
    /// A host with a new blank document ("Document1").
    pub fn new(cfg: HostConfig) -> Self {
        let fonts = Arc::new(FontSystem::new());
        Self::with_fonts(cfg, fonts)
    }

    /// A host sharing an existing `FontSystem` (tests create many hosts).
    pub fn with_fonts(cfg: HostConfig, fonts: Arc<FontSystem>) -> Self {
        let doc = blank_document(&cfg, TemplateKind::Blank);
        let mut layout = LayoutEngine::new(fonts.clone());
        layout.set_force_sync(!cfg.background_layout);
        let proof = if cfg.spelling {
            Proofing::start(&cfg.language, cfg.spell_options, true)
        } else {
            Proofing::disabled()
        };
        let clip = if cfg.system_clipboard {
            SystemClipboard::start()
        } else {
            SystemClipboard::disabled()
        };
        let recovery = cfg
            .recovery_dir
            .as_deref()
            .map(files::find_recoverable)
            .unwrap_or_default();
        let mut editor = Editor::new(doc);
        editor.autocorrect = cfg.autocorrect.clone();
        editor.options.smart_cut_paste = cfg.smart_cut_paste;
        let keep_on_close = cfg.keep_last_autorecovered;
        // What a text file's characters stand for travels between this user's windows
        // (copy and paste, AutoRecover) under their shared key.
        if let Some(dir) = cfg
            .autorecover_folder
            .as_deref()
            .or(cfg.recovery_dir.as_deref())
        {
            files::use_text_identity_key(dir);
        }
        let mut host = Self {
            editor,
            fonts,
            layout,
            renderer: None,
            proof,
            clip,
            path: None,
            title: format!("{}1", identity::UNTITLED_PREFIX),
            ribbon: RibbonState::default(),
            ribbon_key: None,
            styles: Vec::new(),
            styles_key: (0, 0),
            extras: Extras {
                show_document_text: true,
                ..Extras::default()
            },
            show_marks: false,
            message: None,
            save_notes: Vec::new(),
            info_bar: Vec::new(),
            find: FindState::default(),
            canvas: CanvasState::default(),
            counts: CountsCache::default(),
            internal_clip: None,
            autorec: AutorecoverState {
                id: files::session_id(),
                last_rev: None,
                files: None,
                keep_on_close,
                text_record: None,
            },
            recovery_open: !recovery.is_empty(),
            recovery,
            force_dirty: false,
            edit_positions: VecDeque::new(),
            last_rev_seen: 0,
            painter_keyboard: false,
            ctx: None,
            wakers_set: false,
            proof_key: None,
            window_focused: true,
            file_size: None,
            text_format: None,
            interrupted_copy: None,
            recovered_from: None,
            text_encoding_choice: None,
            opened_at: Some(Instant::now()),
            editing_secs: 0,
            editing_minutes_base: 0,
            untitled: 1,
            cfg,
        };
        host.last_rev_seen = host.editor.revision();
        host.refresh();
        host
    }

    /// Total Editing Time in minutes: the file's, plus the time this window has been in
    /// use with the document open.
    pub(crate) fn editing_minutes(&self) -> u64 {
        let secs = self.editing_secs + self.opened_at.map_or(0, |t| t.elapsed().as_secs());
        self.editing_minutes_base + secs / 60
    }

    /// The editor (tests, QA).
    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    /// Mutable editor access for tests; call [`EditorHost::refresh`] afterwards.
    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    /// The layout currently painted.
    pub fn layout(&self) -> Arc<LayoutDoc> {
        self.layout.current().clone()
    }

    /// The shared font system.
    pub fn fonts(&self) -> &Arc<FontSystem> {
        &self.fonts
    }

    /// Show a message in the status bar for a few seconds.
    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint_after(Duration::from_secs(MESSAGE_SECS));
        }
    }

    /// The layout options for the current view.
    pub(crate) fn layout_options(&self) -> LayoutOptions {
        let hidden = self.cfg.show_hidden_text || self.show_marks;
        LayoutOptions {
            // Marks never change line breaks; painting picks the ones to show.
            show_marks: self.show_marks || self.cfg.marks.any(),
            show_hidden_text: hidden,
        }
    }

    /// Remember where an edit happened (Shift+F5 Go Back). Edits in the same paragraph are
    /// one location, as in Word, so typing does not fill the list.
    pub(crate) fn note_edit_position(&mut self, pos: aw_model::DocPos) {
        if let Some(last) = self.edit_positions.back_mut()
            && last.story == pos.story
            && last.path == pos.path
        {
            *last = pos;
            return;
        }
        self.edit_positions.push_back(pos);
        while self.edit_positions.len() > 4 {
            self.edit_positions.pop_front();
        }
    }

    /// Bring everything derived from the document up to date after a change.
    pub fn refresh(&mut self) {
        let opts = self.layout_options();
        self.editor.options.show_hidden_text = opts.show_hidden_text;
        let rev = self.editor.revision();
        if rev != self.last_rev_seen {
            self.last_rev_seen = rev;
            let pos = self.editor.sel.focus.clone();
            self.note_edit_position(pos);
        }
        self.layout.update(&self.editor.doc, rev, &opts);
        self.proof.poll();
        let key = (rev, self.editor.sel.focus.clone());
        if self.proof_key.as_ref() != Some(&key) {
            self.proof
                .schedule(&self.editor.doc, &self.editor.sel.focus);
            self.proof_key = Some(key);
        }
        self.update_counts();
        self.update_find_hits();
        self.update_ribbon();
    }

    /// Wait for background layout, counts and proofing (tests and QA scripts).
    pub fn settle(&mut self, timeout: Duration) {
        let opts = self.layout_options();
        let rev = self.editor.revision();
        self.layout.wait_for(&self.editor.doc, rev, &opts, timeout);
        if let Some(rx) = self.counts.pending.take()
            && let Ok(r) = rx.recv_timeout(timeout)
        {
            self.accept_counts(r);
        }
        self.proof.wait_idle(timeout);
        self.refresh();
    }

    fn update_ribbon(&mut self) {
        let styles_key = (
            Arc::as_ptr(&self.editor.doc.styles) as usize,
            Arc::as_ptr(&self.editor.doc.theme) as usize,
        );
        if styles_key != self.styles_key || self.styles.is_empty() {
            self.styles = state::style_gallery(&self.editor.doc);
            self.styles_key = styles_key;
        }
        let key = RibbonKey {
            rev: self.editor.revision(),
            sel: self.editor.sel.clone(),
            painter: self.editor.format_painter_armed(),
            extras: (
                self.extras.painter_sticky,
                self.extras.read_only,
                self.extras.show_document_text,
                self.extras.show_gridlines,
                self.extras.track_changes,
                self.extras.markup_view,
            ),
            styles_ptr: styles_key.0,
        };
        if self.ribbon_key.as_ref() == Some(&key) {
            return;
        }
        self.ribbon = state::ribbon_state(&self.editor, &self.styles, &self.extras);
        self.ribbon_key = Some(key);
    }

    /// Force the ribbon state to be rebuilt (a pending format changed it).
    pub(crate) fn invalidate_ribbon(&mut self) {
        self.ribbon_key = None;
    }

    fn update_counts(&mut self) {
        if let Some(rx) = &self.counts.pending
            && let Ok(r) = rx.try_recv()
        {
            self.counts.pending = None;
            self.accept_counts(r);
        }
        let rev = self.editor.revision();
        let sel = self.editor.sel.clone();
        let up_to_date = self.counts.rev == Some(rev)
            && (self.counts.sel.as_ref() == Some(&sel)
                || (sel.is_caret() && self.counts.sel_counts.is_none()));
        if up_to_date || self.counts.pending.is_some() {
            return;
        }
        let big = self.editor.doc.body.blocks.len() > SYNC_COUNT_BLOCKS;
        if big && self.cfg.background_counts {
            let doc = self.editor.doc.clone();
            let (tx, rx) = mpsc::channel();
            let sel2 = sel.clone();
            let ctx = self.ctx.clone();
            let notes = self.cfg.count_notes;
            let spawned = std::thread::Builder::new()
                .name("word-count".into())
                .spawn(move || {
                    let mut ed = Editor::new(doc);
                    ed.sel = sel2.clone();
                    let all = document_counts(&ed, notes);
                    let part = (!sel2.is_caret()).then(|| ed.counts(None, true));
                    let _ = tx.send((rev, sel2, all, part));
                    if let Some(c) = ctx {
                        c.request_repaint();
                    }
                });
            if spawned.is_ok() {
                self.counts.pending = Some(rx);
                return;
            }
        }
        let all = if self.counts.rev == Some(rev) {
            self.counts.doc
        } else {
            document_counts(&self.editor, self.cfg.count_notes)
        };
        let part = (!sel.is_caret()).then(|| self.editor.counts(None, true));
        self.accept_counts((rev, sel, all, part));
    }

    fn accept_counts(&mut self, (rev, sel, all, part): CountsResult) {
        self.counts.rev = Some(rev);
        self.counts.sel = Some(sel);
        self.counts.doc = all;
        self.counts.sel_counts = part;
    }

    pub(crate) fn update_find_hits(&mut self) {
        let rev = self.editor.revision();
        let Some(q) = &self.find.query else {
            return;
        };
        if self.find.hits_rev != Some(rev) {
            let opts = super::commands::find_options(q);
            self.find.hits = if q.text.is_empty() {
                Vec::new()
            } else {
                self.editor.find_all(&q.text, &opts)
            };
            self.find.hits_rev = Some(rev);
        }
        // The current match follows the selection: once the caret moves off the match it
        // is no longer drawn as found.
        self.find.current = super::commands::current_hit(&self.find.hits, &self.editor.sel);
    }

    /// Replace the document (Open, New, recovery) and reset everything derived from it.
    pub(crate) fn replace_document(&mut self, doc: Document, path: Option<PathBuf>) {
        let mut editor = Editor::new(doc);
        editor.autocorrect = self.cfg.autocorrect.clone();
        editor.options.smart_cut_paste = self.cfg.smart_cut_paste;
        self.editor = editor;
        self.layout.reset();
        self.title = match &path {
            Some(p) => title_for_path(p),
            None => format!("{}{}", identity::UNTITLED_PREFIX, self.untitled),
        };
        self.path = path;
        self.text_format = None;
        self.interrupted_copy = None;
        self.recovered_from = None;
        self.find = FindState::default();
        self.counts = CountsCache::default();
        self.ribbon_key = None;
        self.styles.clear();
        self.info_bar.clear();
        self.force_dirty = false;
        self.edit_positions.clear();
        self.last_rev_seen = self.editor.revision();
        self.proof_key = None;
        self.extras.painter_sticky = false;
        self.painter_keyboard = false;
        self.canvas.reset_view();
        self.opened_at = self.window_focused.then(Instant::now);
        self.editing_secs = 0;
        self.editing_minutes_base = self.editor.doc.core.total_time.unwrap_or(0);
        if let Some((d, j)) = self.autorec.files.take() {
            files::remove_autorecover(&d, &j);
        }
        if let Some(rec) = self.autorec.text_record.take() {
            let _ = std::fs::remove_file(rec);
        }
        self.autorec.last_rev = None;
        self.text_encoding_choice = None;
        self.refresh();
    }

    /// Open a recovered snapshot as an unsaved document. Each entry goes to one window
    /// ([`crate::recovery`]): when another window opened it first, that window comes to
    /// the front, nothing opens here and the status bar says why.
    ///
    /// `listed` is the Document Recovery entry as the pane lists it, which keeps it in its
    /// row: the result is what the row says from now on (opened here, or open or gone
    /// elsewhere), or `None` when it could not be opened yet (another window held the
    /// claim lock) and can be opened again; an error leaves it as it was too.
    pub(crate) fn recover(
        &mut self,
        listed: &RecoverItem,
    ) -> Result<Option<crate::recovery::Mark>, HostError> {
        use crate::recovery::{Claim, Mark, NotMoved};
        let pending = match crate::recovery::claim(listed, Some(&self.cfg.runtime_dir)) {
            Claim::Mine(pending) => pending,
            Claim::Busy => {
                // Nothing was claimed: the entry can be opened in a moment.
                self.say(Claim::Busy.notice(&listed.meta.title));
                self.recovery_open = true;
                return Ok(None);
            }
            other => {
                self.say(other.notice(&listed.meta.title));
                return Ok(other.mark());
            }
        };
        let item = &pending.item().clone();
        // A document opened from a text file keeps its text format (encoding, line ends,
        // bytes that are not text), so saving it back over its file changes nothing else.
        // Read with the claim, while its snapshot is in place; it moves with it.
        let mut text_format = pending.text_format().cloned();
        let mut opened = files::read_document(pending.docx())?;
        // An earlier version kept a text file's bytes beside its snapshot, not in it.
        let legacy_note = text_format
            .as_mut()
            .and_then(|f| files::restore_legacy_text_memory(&mut opened.doc, f));
        // Word keeps the AutoRecover file until the recovered document is saved or
        // closed. This window takes the snapshot over under a fresh AutoRecover id that
        // names it (other windows don't offer it while this one runs; a second crash
        // offers it again); later snapshots replace it, and saving or closing removes it.
        // Not taken over, it is left as it was, and the next start offers it again.
        let claimed = match pending.commit() {
            Ok(claimed) => Some(claimed),
            Err(NotMoved::Failed(e)) => {
                log::warn!("could not take over {}: {e}", item.json.display());
                None
            }
            // A window of an earlier version took it meanwhile: not opened twice.
            Err(lost) => {
                self.say(lost.notice(&item.meta.title));
                return Ok(lost.mark());
            }
        };
        let title = if item.meta.title.is_empty() {
            format!("{}1", identity::UNTITLED_PREFIX)
        } else {
            item.meta.title.clone()
        };
        self.replace_document(opened.doc, None);
        self.title = format!("{title} (Recovered)");
        self.force_dirty = true;
        let when = crate::recent::describe_utc(&item.meta.saved_at);
        self.info_bar = vec![format!(
            "RECOVERED: This is the version AutoRecover saved {}. Save it to keep it.",
            mid_sentence(&when)
        )];
        self.info_bar.extend(legacy_note);
        if let Some(claimed) = claimed {
            self.autorec.id = claimed.id;
            self.autorec.files = Some((claimed.docx, claimed.json));
            self.autorec.last_rev = Some(self.editor.revision());
        }
        // Save As offers "<name> (Recovered)" in the file's folder (suggested_file_name,
        // save_as_folder).
        self.text_format = text_format;
        self.recovered_from = item.meta.original_path.clone();
        self.adopt_dead_window_copy(item.meta.pid);
        self.sync_text_record();
        Ok(Some(Mark::Opened))
    }

    /// The folder of the file an unsaved recovered document came from (see
    /// `recovered_from`): where Save As should start for it.
    pub fn recovered_from_folder(&self) -> Option<&Path> {
        self.recovered_from
            .as_deref()
            .and_then(Path::parent)
            .filter(|d| !d.as_os_str().is_empty())
    }

    /// The interrupted save of the recovered document's file that the crashed window
    /// `pid` had open as this same document ([`crate::paths::adopt_interrupted_save`]):
    /// its snapshot is that copy with the later edits, so this window holds the copy
    /// now, and saving (or closing) removes it, instead of the file opening as "name
    /// (Recovered)" again after it was saved. A copy of a save that window's own save
    /// left is newer than its snapshot may be, and stays.
    fn adopt_dead_window_copy(&mut self, pid: u32) {
        let Some(from) = self.recovered_from.clone() else {
            return;
        };
        let Some(j) = crate::paths::interrupted_saves(&from)
            .into_iter()
            .find(|j| j.adopted_by() == Some(pid))
        else {
            return;
        };
        match crate::paths::adopt_interrupted_save(&j, &from) {
            Ok(mine) => self.interrupted_copy = Some(InterruptedCopy(mine)),
            Err(e) => log::warn!("could not take over {}: {e}", j.copy.display()),
        }
    }

    /// Keep the text format of the document beside its AutoRecover snapshots (see
    /// [`files::text_record_path`]), or remove it when the document is not a text file.
    fn sync_text_record(&mut self) {
        let Some(dir) = self.cfg.autorecover_folder.clone() else {
            return;
        };
        match &self.text_format {
            Some(fmt) => match files::write_text_record(&dir, &self.autorec.id, fmt) {
                Ok(p) => self.autorec.text_record = Some(p),
                Err(e) => log::warn!("could not keep the text format: {e}"),
            },
            None => {
                if let Some(p) = self.autorec.text_record.take() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    /// The title an AutoRecover snapshot records ("Document1", not "Document1
    /// (Recovered)" or a kept copy's "(Unsaved <date>)" name).
    fn snapshot_title(&self) -> String {
        let t = self.title.trim_end_matches(" (Recovered)");
        t.split(" (Unsaved ").next().unwrap_or(t).to_owned()
    }

    /// Selection pages (0-based inclusive) for "Print Selection".
    pub(crate) fn selection_pages(&self) -> (usize, usize) {
        let layout = self.layout.current();
        let (a, b) = self.editor.doc.ordered(&self.editor.sel);
        let pa = layout.page_of(&a).unwrap_or(0);
        let pb = layout.page_of(&b).unwrap_or(pa);
        (pa.min(pb), pa.max(pb))
    }

    pub(crate) fn caret_page(&self) -> usize {
        let sel = &self.editor.sel;
        self.layout
            .current()
            .caret(&sel.focus, sel.affinity)
            .map_or(0, |c| c.page)
    }

    /// Lay out synchronously if the painted layout is stale (exports and printing need
    /// the current document).
    pub(crate) fn current_layout_now(&mut self) -> Arc<LayoutDoc> {
        let opts = LayoutOptions {
            show_marks: false,
            show_hidden_text: false,
        };
        let rev = self.editor.revision();
        let cur = self.layout_options();
        if cur == opts && self.layout.is_current(rev, &opts) {
            return self.layout.current().clone();
        }
        // Print/PDF never show formatting marks or hidden text: a separate pass.
        let mut l = aw_layout::Layouter::new();
        l.layout(&self.editor.doc, &self.fonts, &opts)
    }

    /// The window's file title ("Report" for Report.docx).
    pub fn file_title(&self) -> &str {
        &self.title
    }

    /// Write the PDF bytes for `options` (Export and Print share this).
    pub(crate) fn pdf_bytes(&mut self, options: &PdfOptions) -> Result<Vec<u8>, HostError> {
        let layout = self.current_layout_now();
        let caret_page = self.caret_page();
        let sel_pages = self.selection_pages();
        let pages = files::pdf_pages(&options.range, &layout, caret_page, sel_pages)
            .map_err(HostError::Invalid)?;
        let lang = self.editor.doc.styles.default_run.lang.clone();
        let opts = aw_pdf::PdfOptions {
            pdfa: false,
            bookmarks: options.bookmarks_from_headings,
            pages,
            title: None,
            author: None,
            subject: None,
            keywords: None,
            language: lang,
            creation_date: Some(aw_pdf::PdfDateTime::now_utc()),
            omit_document_properties: !options.document_properties,
        };
        aw_pdf::export_pdf(&layout, &self.editor.doc, &self.fonts, &opts)
            .map_err(|e| HostError::Invalid(e.to_string()))
    }
}

/// The title for a file path: its stem ("Report" for Report.docx).
pub fn title_for_path(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| files::display_name(path))
}

/// A new document from a File > New template.
pub fn blank_document(cfg: &HostConfig, template: TemplateKind) -> Document {
    let mut doc =
        new_blank_document_with_lang(cfg.paper, cfg.doc_lang.as_deref().unwrap_or("en-US"));
    if template == TemplateKind::SingleSpaced {
        let sheet = Arc::make_mut(&mut doc.styles);
        let normal = sheet.normal_id().map(str::to_owned);
        if let Some(id) = normal
            && let Some(s) = sheet.get_mut(&id)
        {
            s.para.space_after = Some(0);
            s.para.line = Some(240);
            s.para.line_rule = Some(aw_model::LineRule::Auto);
        }
    }
    doc
}

impl DocumentHost for EditorHost {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn set_untitled_number(&mut self, n: u32) {
        let n = n.max(1);
        if self.path.is_none()
            && self.title == format!("{}{}", identity::UNTITLED_PREFIX, self.untitled)
        {
            self.title = format!("{}{n}", identity::UNTITLED_PREFIX);
        }
        self.untitled = n;
    }

    fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn is_dirty(&self) -> bool {
        self.editor.is_dirty() || self.force_dirty
    }

    fn ribbon_state(&self) -> &RibbonState {
        &self.ribbon
    }

    fn status(&self) -> DocStatus {
        let layout = self.layout.current();
        let sel = &self.editor.sel;
        let caret = layout.caret(&sel.focus, sel.affinity);
        let pages = layout.pages.len().max(1) as u32;
        // "Page N" follows scrolling while the caret is out of the window (Word).
        let page_in_view = self
            .canvas
            .geometry
            .status_page(caret.as_ref().map(|c| (c.page, c.top, c.height)));
        let (page, section, line, column) = match caret {
            Some(c) => {
                let p = layout.pages.get(c.page);
                let section = p.map_or(1, |p| p.section as u32 + 1);
                let line_no = state::body_line_number(layout, c.page, c.line.line as usize);
                let column = layout
                    .pages
                    .get(c.line.page as usize)
                    .and_then(|p| p.lines.get(c.line.line as usize))
                    .and_then(|l| {
                        let para = self.editor.doc.paragraph(l.story, &l.path)?;
                        let start = l.start as usize;
                        let end = (sel.focus.offset as usize).max(start);
                        Some(para.text.get(start..end).map_or(0, |t| t.chars().count()) as u32 + 1)
                    })
                    .unwrap_or(1);
                (c.page as u32 + 1, section, line_no, column)
            }
            None => (1, 1, 1, 1),
        };
        let page = page_in_view.map_or(page, |p| p as u32 + 1);
        let proofing = match self.proof.state() {
            proofing::State::Off => ProofingStatus::Off,
            proofing::State::Checking => ProofingStatus::Checking,
            proofing::State::Errors => ProofingStatus::Errors,
            proofing::State::NoErrors => ProofingStatus::NoErrors,
        };
        let lang = self
            .proof
            .language()
            .map(str::to_owned)
            .unwrap_or_else(|| self.cfg.language.clone());
        let message = self
            .message
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(MESSAGE_SECS))
            .map(|(m, _)| m.clone());
        DocStatus {
            page: page.min(pages),
            pages,
            section,
            line,
            column,
            words: self.counts.doc.words as u64,
            selection_words: self.counts.sel_counts.map(|c| c.words as u64),
            characters: self.counts.doc.chars_with_spaces as u64,
            proofing,
            language: crate::desktop::language_display_name(&lang),
            overtype: false,
            search: self
                .find
                .query
                .as_ref()
                .filter(|q| !q.text.is_empty())
                .map(|_| SearchStatus {
                    current: self.find.current.map(|i| i + 1),
                    total: self.find.hits.len(),
                }),
            message,
        }
    }

    fn supports(&self, cmd: &AppCommand) -> bool {
        super::commands::supported(cmd)
    }

    fn apply(&mut self, cmd: &AppCommand) -> CommandOutcome {
        if let AppCommand::TextFileEncoding { keep } = cmd {
            // The answer to the File Conversion question, for the save that follows.
            let choice = if *keep {
                files::Unencodable::Substitute
            } else {
                files::Unencodable::SaveAsUtf8
            };
            self.text_encoding_choice = Some((self.editor.revision(), choice));
            return CommandOutcome::Done;
        }
        let out = self.apply_command(cmd);
        self.refresh();
        out
    }

    fn ui_canvas(&mut self, ui: &mut egui::Ui, view: &ViewState) {
        if !self.wakers_set {
            let ctx = ui.ctx().clone();
            let c1 = ctx.clone();
            self.layout
                .set_waker(Box::new(move || c1.request_repaint()));
            let c2 = ctx.clone();
            self.proof.set_waker(Arc::new(move || c2.request_repaint()));
            self.ctx = Some(ctx);
            self.wakers_set = true;
        }
        if self.renderer.is_none() {
            self.renderer = Some(PageRenderer::new(self.fonts.clone()));
        }
        // Back in this window, or the file changed (another window's Add to Dictionary,
        // even without a focus change): pick up the words added there.
        let focused = ui.ctx().input(|i| i.focused);
        if self.cfg.spelling
            && ((focused && !self.window_focused) || self.proof.custom_dictionary_changed())
        {
            self.proof.reload_custom_dictionary();
            self.proof_key = None;
            self.refresh();
        }
        // Total Editing Time counts while the window is in use.
        match (focused, self.opened_at) {
            (true, None) => self.opened_at = Some(Instant::now()),
            (false, Some(t)) => {
                self.editing_secs += t.elapsed().as_secs();
                self.opened_at = None;
            }
            _ => {}
        }
        self.window_focused = focused;
        self.show_marks = view.show_marks;
        self.extras.show_gridlines = view.show_table_gridlines;
        // Show Document Text is a header/footer viewing aid: the body is back (and the
        // box checked) whenever the header and footer are closed.
        if !in_header_footer(&self.editor) {
            self.extras.show_document_text = true;
        }
        // Closing the Navigation pane clears its highlights (Find Next keeps the query).
        if !view.navigation_pane && self.find.highlight {
            self.find.highlight = false;
        }
        self.refresh();
        super::canvas::show(self, ui, view);
        self.refresh();
        if let Some(r) = self.renderer.as_mut() {
            r.end_frame();
        }
    }

    fn focus_id(&self) -> Option<egui::Id> {
        Some(self.canvas.focus_id)
    }

    fn open(&mut self, path: &Path) -> Result<(), HostError> {
        // A save of this file that was cut off while it was written in place (a crash
        // or power cut while saving a hard-linked document): its copy holds the whole
        // version being saved. A copy equal to the file belongs to a save that finished.
        // While the file still holds what it held when that save began, the copy is
        // opened in its place (saving it finishes the save). A file changed since (half
        // written, or saved again later) is never overwritten that way: the copy opens
        // as a separate, unsaved document, for Save As.
        let interrupted = crate::paths::interrupted_save(path).and_then(|j| {
            let saved = std::fs::read(&j.copy).ok()?;
            let now = std::fs::read(path).ok();
            if now.as_deref() == Some(saved.as_slice()) {
                crate::paths::remove_interrupted_save(&j.copy);
                return None;
            }
            let opened = files::read_document_bytes(path, &saved).ok()?;
            let unchanged = j.file_unchanged(now.as_deref());
            Some((j, opened, unchanged))
        });
        let (mut opened, interrupted) = match interrupted {
            Some((j, opened, unchanged)) => (opened, Some((j, unchanged))),
            None => (files::read_document(path)?, None),
        };
        if opened.empty_package {
            // A zero-byte .docx (a file manager's New Document): Word opens it as a
            // blank document and saves into it.
            opened.doc = blank_document(&self.cfg, TemplateKind::Blank);
        }
        let size = std::fs::metadata(path).ok().map(|m| m.len());
        let mut messages = files::report_messages(&opened.report);
        if files::in_autorecover_dir(path, self.cfg.autorecover_folder.as_deref()) {
            // A copy AutoRecover kept (Recover Unsaved Documents), whose folder is pruned
            // after a few days: like Word, it opens as a recovered unsaved document, so
            // Save goes to Save As and the user's copy never lives in that folder.
            self.replace_document(opened.doc, None);
            self.title = title_for_path(path);
            self.force_dirty = true;
            messages.insert(0, files::RECOVERED_UNSAVED_INFO.to_owned());
            self.info_bar = messages;
            return Ok(());
        }
        if let Some((j, false)) = &interrupted {
            // The file changed after the save began: it is left as it is, and the copy
            // is a separate document (Save As keeps it; closing drops it).
            self.replace_document(opened.doc, None);
            self.title = format!("{} (Recovered)", title_for_path(path));
            self.recovered_from = Some(path.to_path_buf());
            self.text_format = opened.text_format;
            self.sync_text_record();
            self.force_dirty = true;
            messages.insert(0, files::interrupted_save_changed_info(path));
            match crate::paths::adopt_interrupted_save(j, path) {
                Ok(mine) => self.interrupted_copy = Some(InterruptedCopy(mine)),
                Err(e) => log::warn!("could not take over {}: {e}", j.copy.display()),
            }
            self.info_bar = messages;
            return Ok(());
        }
        self.replace_document(opened.doc, Some(path.to_path_buf()));
        self.file_size = size;
        self.text_format = opened.text_format;
        self.sync_text_record();
        if crate::paths::is_read_only_file(path) {
            // Word opens a write-protected file read-only; Save goes to Save As.
            messages.insert(0, files::READ_ONLY_INFO.to_owned());
        }
        if let Some((j, _)) = interrupted {
            // Unsaved until it is saved over the file; this window holds the copy until
            // then (another window does not offer it meanwhile).
            self.force_dirty = true;
            messages.insert(0, files::INTERRUPTED_SAVE_INFO.to_owned());
            match crate::paths::adopt_interrupted_save(&j, path) {
                Ok(mine) => self.interrupted_copy = Some(InterruptedCopy(mine)),
                Err(e) => log::warn!("could not take over {}: {e}", j.copy.display()),
            }
        }
        self.info_bar = messages;
        Ok(())
    }

    fn take_save_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.save_notes)
    }

    fn file_format(&self) -> SaveFormat {
        // A file opened as plain text (.txt, .md, .csv, a README without an extension)
        // is saved as plain text again, whatever its name says, as Word saves a file in
        // the format it was opened in (asking before formatting would be lost).
        if self.text_format.is_some() {
            return SaveFormat::Txt;
        }
        self.path
            .as_deref()
            .and_then(SaveFormat::from_path)
            .filter(|f| *f != SaveFormat::Pdf)
            .unwrap_or_default()
    }

    fn new_from_template_file(&mut self, path: &Path) -> Result<(), HostError> {
        let opened = files::read_document(path)?;
        let mut doc = opened.doc;
        // A new document: the template's text, styles and settings, but no identity.
        let core = std::sync::Arc::make_mut(&mut doc.core);
        core.created = None;
        core.modified = None;
        core.last_modified_by = None;
        core.revision = None;
        // Word makes the person creating the document its author, not the template's.
        core.creator = None;
        core.total_time = None;
        // A document, not a template; a macro template's macros stay in the template
        // (Word attaches it), so the new document has none and saves as .docx freely.
        aw_docx::package::set_main_kind(&mut doc, aw_docx::package::MainKind::Document);
        let macros_removed = aw_docx::package::remove_macros(&mut doc);
        self.replace_document(doc, None);
        self.file_size = None;
        let mut messages = files::report_messages(&opened.report);
        if macros_removed {
            messages.retain(|m| !m.contains("contains macros"));
        }
        self.info_bar = messages;
        Ok(())
    }

    fn save(&mut self, path: &Path, format: SaveFormat) -> Result<(), HostError> {
        self.save_notes.clear();
        if format == SaveFormat::Pdf {
            return self.export_pdf(path, &PdfOptions::default());
        }
        if let Some(why) = files::save_refusal(path, self.cfg.autorecover_folder.as_deref()) {
            return Err(HostError::Invalid(why));
        }
        let now = files::w3cdtf_now();
        let target = files::SaveTarget {
            kind: files::kind_for(Some(path), format),
            new_document: self.path.is_none(),
        };
        // Cached PAGE/NUMPAGES results are refreshed from the current pagination.
        let layout = (format != SaveFormat::Txt && files::has_page_fields(&self.editor.doc))
            .then(|| self.current_layout_now());
        let mut prepared = files::prepare_save(
            &self.editor.doc,
            &target,
            &self.cfg.user_name,
            &now,
            layout.as_deref(),
        );
        // Word adds this session's editing time to the file's on every save.
        std::sync::Arc::make_mut(&mut prepared.doc.core).total_time = Some(self.editing_minutes());
        // What the File Conversion question was answered for this text (a Windows-1252
        // file holding characters it can't): asked again after any further edit.
        let unencodable = self
            .text_encoding_choice
            .take()
            .filter(|(rev, _)| *rev == self.editor.revision())
            .map(|(_, c)| c)
            .unwrap_or_default();
        let encoded = files::encode_report_with(
            &prepared.doc,
            format,
            self.text_format.as_ref(),
            unencodable,
        )?;
        let bytes = encoded.bytes;
        files::write_file(path, &bytes)?;
        if format == SaveFormat::Txt {
            // A plain-text file now (whatever its name): Ctrl+S writes text again, in
            // the encoding the file has now, starting from what this save wrote.
            let fmt = encoded.text_format.unwrap_or_default();
            // The info bar says how many bytes that are not text the file still has.
            let line = files::undecodable_message_of(&fmt);
            match self
                .info_bar
                .iter()
                .position(|m| m.starts_with(files::UNDECODABLE_INFO_START))
            {
                Some(i) => match line {
                    Some(l) => self.info_bar[i] = l,
                    None => {
                        self.info_bar.remove(i);
                    }
                },
                None => self.info_bar.extend(line),
            }
            // What the save could not keep, in one status line (each `say` replaces the
            // last). Bytes that could not be written as they were also stay in the info
            // bar until the next save.
            let mut notes: Vec<String> = Vec::new();
            self.info_bar
                .retain(|m| !m.starts_with(files::RAW_UNWRITTEN_INFO_START));
            if encoded.raw_unwritten > 0 {
                let msg = files::raw_unwritten_message(encoded.raw_unwritten, fmt.encoding);
                self.info_bar.insert(0, msg.clone());
                notes.push(msg);
            }
            if encoded.raw_dropped > 0 {
                notes.push(files::raw_dropped_message(
                    encoded.raw_dropped,
                    fmt.encoding,
                ));
            }
            if encoded.substituted > 0 {
                let n = encoded.substituted;
                notes.push(format!(
                    "{n} character{} that {} can't hold {} saved as \"?\".",
                    if n == 1 { "" } else { "s" },
                    files::encoding_name(fmt.encoding),
                    if n == 1 { "was" } else { "were" }
                ));
            }
            // A file that will not open again as it reads now.
            notes.extend(encoded.reopens_differently.clone());
            if !notes.is_empty() {
                self.say(notes.join(" "));
            }
            self.save_notes = notes;
            self.text_format = Some(fmt);
            if let Some((_, chars)) = &encoded.encoding_changed {
                let msg = files::encoding_changed_message(chars);
                self.info_bar
                    .retain(|m| !m.contains("opened it as Western European"));
                if !self.info_bar.contains(&msg) {
                    self.info_bar.insert(0, msg);
                }
            }
        } else {
            // A Word document now; a later plain-text save starts from UTF-8.
            self.text_format = None;
        }
        if matches!(format, SaveFormat::Docx | SaveFormat::Dotx) {
            // Keep the stamped properties in the model so File > Info shows them (not an
            // edit: no undo record, and the save below marks the document clean).
            self.editor.doc.core = prepared.doc.core.clone();
            if prepared.macros_removed {
                // Saved as a macro-free document: the open document is that file now.
                self.editor.doc.package = prepared.doc.package.clone();
                self.info_bar.retain(|m| !m.contains("contains macros"));
            }
        }
        self.editor.mark_saved();
        self.force_dirty = false;
        self.path = Some(path.to_path_buf());
        self.title = title_for_path(path);
        self.file_size = Some(bytes.len() as u64);
        if let Some((d, j)) = self.autorec.files.take() {
            files::remove_autorecover(&d, &j);
        }
        self.autorec.last_rev = None;
        self.sync_text_record();
        self.recovered_from = None;
        // An interrupted save's copy is no longer needed once the document is saved.
        self.interrupted_copy = None;
        self.info_bar.retain(|m| {
            !m.starts_with("RECOVERED")
                && !m.starts_with("READ-ONLY")
                && !m.starts_with("SAVE INTERRUPTED")
        });
        self.refresh();
        Ok(())
    }

    fn save_check(&self, path: &Path, format: SaveFormat) -> Option<crate::host::SaveCheck> {
        // Word's File Conversion question comes first: a Windows-1252 file now holding
        // characters it can't, never silently made UTF-8 (or losing them).
        if format == SaveFormat::Txt
            && let Some(fmt) = &self.text_format
            && !self
                .text_encoding_choice
                .is_some_and(|(rev, _)| rev == self.editor.revision())
            && !files::text_unencodable(&self.editor.doc, fmt).is_empty()
        {
            return Some(crate::host::SaveCheck::TextEncoding);
        }
        files::save_check_as(&self.editor.doc, path, format, self.text_format.as_ref())
    }

    fn export_pdf(&mut self, path: &Path, options: &PdfOptions) -> Result<(), HostError> {
        let bytes = self.pdf_bytes(options)?;
        files::write_file(path, &bytes)
    }

    fn print(&mut self, settings: &PrintSettings) -> Result<(), HostError> {
        // Bounded: a print server that does not answer must not freeze the window.
        let printers = crate::desktop::query_printers(crate::desktop::PRINTER_QUERY_TIMEOUT)
            .map_err(|_| HostError::Unsupported(files::PRINT_SYSTEM_NOT_ANSWERING.into()))?;
        let named = settings.printer.as_deref().filter(|p| !p.trim().is_empty());
        if printers.is_empty() {
            return Err(HostError::Unsupported(files::NO_PRINTERS.into()));
        }
        if named.is_none() && !printers.iter().any(|p| p.is_default) {
            return Err(HostError::Unsupported(
                "No default printer is set. Choose a printer on the Print page.".into(),
            ));
        }
        let layout = self.current_layout_now();
        let ranges = match &settings.range {
            crate::command::PrintRange::All => None,
            crate::command::PrintRange::CurrentPage => {
                let p = self.caret_page() as u32 + 1;
                Some(vec![(p, p)])
            }
            crate::command::PrintRange::Selection => {
                let (a, b) = self.selection_pages();
                Some(vec![(a as u32 + 1, b as u32 + 1)])
            }
            crate::command::PrintRange::Custom(spec) => {
                Some(files::parse_page_ranges(spec, &layout).map_err(HostError::Invalid)?)
            }
        };
        let bytes = self.pdf_bytes(&PdfOptions {
            range: crate::command::PrintRange::All,
            bookmarks_from_headings: false,
            document_properties: true,
            structure_tags: false,
            minimum_size: false,
            open_after_publishing: false,
        })?;
        static JOB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = JOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::paths::private_dir(&self.cfg.runtime_dir).map_err(HostError::Io)?;
        let file = files::print_file_path(&self.cfg.runtime_dir, n);
        files::write_file(&file, &bytes)?;
        let args = files::lp_args(settings, &file, &self.title, ranges.as_deref());
        let result = files::run_lp(&args, Duration::from_secs(20));
        let _ = std::fs::remove_file(&file);
        result
    }

    fn new_document(&mut self, template: TemplateKind) {
        let doc = blank_document(&self.cfg, template);
        self.replace_document(doc, None);
    }

    fn suggested_file_name(&self) -> String {
        if self.path.is_some() {
            return self.title.clone();
        }
        // A recovered document is offered as "<name> (Recovered)". Save As starts in the
        // folder of the file it came from (save_as_folder), and the suffix keeps a quick
        // Enter from replacing that file, or another file of its name, by accident.
        if let Some(from) = &self.recovered_from {
            return format!("{} (Recovered)", title_for_path(from));
        }
        state::suggested_name(&self.editor.doc).unwrap_or_else(|| self.title.clone())
    }

    fn save_as_folder(&self) -> Option<&Path> {
        self.recovered_from_folder()
    }

    fn properties(&self) -> DocProperties {
        let c = &self.editor.doc.core;
        let s = |v: &Option<String>| v.clone().unwrap_or_default();
        let minutes = self.editing_minutes();
        DocProperties {
            title: s(&c.title),
            subject: s(&c.subject),
            author: c
                .creator
                .clone()
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| self.cfg.user_name.clone()),
            tags: s(&c.keywords),
            comments: s(&c.description),
            company: s(&c.company),
            category: s(&c.category),
            last_modified_by: s(&c.last_modified_by),
            created: c.created.clone(),
            modified: c.modified.clone(),
            size_bytes: self.file_size,
            total_editing_minutes: minutes,
        }
    }

    fn set_properties(&mut self, props: DocProperties) {
        let opt = |v: &str| (!v.trim().is_empty()).then(|| v.to_owned());
        let before = self.editor.doc.core.clone();
        // Properties are not undoable in Word; changing them makes the document dirty.
        let core = Arc::make_mut(&mut self.editor.doc.core);
        core.title = opt(&props.title);
        core.subject = opt(&props.subject);
        core.creator = opt(&props.author);
        core.keywords = opt(&props.tags);
        core.description = opt(&props.comments);
        core.company = opt(&props.company);
        core.category = opt(&props.category);
        if *self.editor.doc.core != *before {
            self.force_dirty = true;
            // A new revision, so AutoRecover and the session-end snapshot, which follow
            // revisions, pick the change up also when the document was already unsaved.
            self.editor.note_external_change();
        }
        self.refresh();
    }

    fn link_dialog_init(&self) -> crate::command::LinkDialogInit {
        EditorHost::link_dialog_init(self)
    }

    fn selection_screen_rect(&self) -> Option<egui::Rect> {
        let layout = self.layout.current();
        let geo = &self.canvas.geometry;
        let sel = &self.editor.sel;
        let rect = |pos: &aw_model::DocPos| {
            let c = layout.caret(pos, sel.affinity)?;
            let top = geo.to_screen(c.page, c.x, c.top)?;
            Some(egui::Rect::from_min_size(
                top,
                egui::vec2(1.0, c.height * geo.px),
            ))
        };
        let r = match (rect(&sel.anchor), rect(&sel.focus)) {
            (Some(a), Some(b)) => a.union(b),
            (a, b) => a.or(b)?,
        };
        r.intersects(geo.viewport).then_some(r)
    }

    fn word_count(&self, include_textboxes: bool) -> WordCountStats {
        let layout = self.layout.current();
        let selection = !self.editor.sel.is_caret();
        let mut c = self.editor.counts(Some(layout), selection);
        if !selection {
            // The whole document: footnotes and endnotes only when asked (Word's
            // "Include textboxes, footnotes and endnotes").
            let text = document_counts(&self.editor, include_textboxes);
            c.words = text.words;
            c.chars_no_spaces = text.chars_no_spaces;
            c.chars_with_spaces = text.chars_with_spaces;
            c.paragraphs = text.paragraphs;
        }
        WordCountStats {
            pages: if self.editor.sel.is_caret() {
                layout.pages.len().max(1) as u32
            } else {
                c.pages.max(1) as u32
            },
            words: c.words as u64,
            characters_no_spaces: c.chars_no_spaces as u64,
            characters_with_spaces: c.chars_with_spaces as u64,
            paragraphs: c.paragraphs as u64,
            lines: c.lines as u64,
        }
    }

    fn outline(&self) -> Vec<OutlineEntry> {
        self.layout
            .current()
            .headings
            .iter()
            .map(|h| OutlineEntry {
                level: h.level,
                text: h.text.clone(),
            })
            .collect()
    }

    fn autorecover(&mut self, dir: &Path) -> Result<Option<PathBuf>, HostError> {
        let rev = self.editor.revision();
        if !self.is_dirty() || self.autorec.last_rev == Some(rev) {
            return Ok(None);
        }
        let bytes = files::encode(&self.editor.doc, SaveFormat::Docx)?;
        let meta = RecoverMeta {
            original_path: self.path.clone().or_else(|| self.recovered_from.clone()),
            saved_at: files::w3cdtf_now(),
            pid: std::process::id(),
            title: self.snapshot_title(),
        };
        let (d, j) = files::write_autorecover(dir, &self.autorec.id, &bytes, &meta)?;
        self.autorec.last_rev = Some(rev);
        self.autorec.files = Some((d.clone(), j));
        Ok(Some(d))
    }

    fn settings_changed(&mut self, settings: &Settings) {
        self.apply_settings(settings);
    }

    fn search_results(&self, max: usize) -> Vec<SearchResultEntry> {
        let doc = &self.editor.doc;
        self.find
            .hits
            .iter()
            .take(max)
            .enumerate()
            .filter_map(|(i, h)| {
                let p = doc.paragraph(h.story, &h.path)?;
                let (a, b) = (h.range.start as usize, h.range.end as usize);
                let text = p.text.as_str();
                if a > b || b > text.len() || !text.is_char_boundary(a) || !text.is_char_boundary(b)
                {
                    return None;
                }
                Some(SearchResultEntry {
                    before: result_context(&text[..a], 28, true),
                    hit: result_context(&text[a..b], 200, false),
                    after: result_context(&text[b..], 60, false),
                    current: self.find.current == Some(i),
                })
            })
            .collect()
    }

    fn page_sizes(&self) -> Vec<(f32, f32)> {
        self.layout
            .current()
            .pages
            .iter()
            .map(|p| (p.width, p.height))
            .collect()
    }

    fn paint_page_thumbnail(&mut self, painter: &egui::Painter, index: usize, rect: egui::Rect) {
        let layout = self.layout.current().clone();
        let Some(page) = layout.pages.get(index) else {
            return;
        };
        if !(page.width > 0.0 && rect.width() > 0.0) {
            return;
        }
        let renderer = self
            .renderer
            .get_or_insert_with(|| PageRenderer::new(self.fonts.clone()));
        let images = self.editor.doc.images.clone();
        renderer.paint_page_background(painter, rect, false);
        let opts = super::render::PaintOptions {
            show_marks: false,
            dim: super::render::DimMode::None,
            clip: painter.clip_rect(),
            dark_page: false,
            ..super::render::PaintOptions::default()
        };
        renderer.paint_page(
            painter.ctx(),
            painter,
            page,
            &images,
            rect.min,
            rect.width() / page.width,
            &opts,
        );
    }
}

/// Text around a search match for the Results list: control characters become spaces,
/// and long text is cut (from the left when `tail`) at about `max` characters.
fn result_context(s: &str, max: usize, tail: bool) -> String {
    let clean: String = s
        .chars()
        .filter(|c| *c != aw_model::CH_OBJECT && *c != '\u{00AD}')
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let n = clean.chars().count();
    if n <= max {
        return clean;
    }
    if tail {
        let skip = n - max;
        let rest: String = clean.chars().skip(skip).collect();
        // Start at a word boundary when one is near.
        match rest.find(' ') {
            Some(i) if i < 12 => format!("\u{2026}{}", &rest[i + 1..]),
            _ => format!("\u{2026}{rest}"),
        }
    } else {
        let head: String = clean.chars().take(max).collect();
        format!("{head}\u{2026}")
    }
}

impl EditorHost {
    /// Adopt changed File > Options settings: AutoCorrect, Smart Cut and Paste, hidden
    /// text, spelling (on/off, language, what is ignored), Ctrl+Click and the dark page.
    pub fn apply_settings(&mut self, settings: &Settings) {
        let old = self.cfg.clone();
        self.cfg.update_from_settings(settings);
        self.autorec.keep_on_close = self.cfg.keep_last_autorecovered;
        if self.cfg.count_notes != old.count_notes {
            // Recount for the status bar.
            self.counts.rev = None;
        }
        self.editor.autocorrect = self.cfg.autocorrect.clone();
        self.editor.options.smart_cut_paste = self.cfg.smart_cut_paste;
        if self.cfg.spelling != old.spelling {
            self.proof = if self.cfg.spelling {
                Proofing::start(&self.cfg.language, self.cfg.spell_options, true)
            } else {
                Proofing::disabled()
            };
            // The new worker needs the repaint waker.
            self.wakers_set = false;
            self.proof_key = None;
        } else if self.cfg.spelling {
            if self.cfg.language != old.language {
                self.proof.set_language(&self.cfg.language);
                self.proof_key = None;
            }
            if self.cfg.spell_options != old.spell_options {
                self.proof.set_options(self.cfg.spell_options);
                self.proof_key = None;
            }
        }
        self.refresh();
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
}

/// Word fills "Find what" with the selection when it lies within one paragraph, holds
/// no paragraph mark, tab, break or object, and fits the box (255 characters).
pub(crate) fn find_seed(ed: &Editor) -> Option<String> {
    let sel = &ed.sel;
    if sel.is_caret()
        || sel.cells.is_some()
        || sel.anchor.story != sel.focus.story
        || sel.anchor.path != sel.focus.path
    {
        return None;
    }
    let (start, end) = ed.doc.ordered(sel);
    let text = ed
        .doc
        .paragraph_at(&start)?
        .text
        .get(start.offset as usize..end.offset as usize)?;
    let plain = !text.is_empty()
        && text.chars().count() <= 255
        && !text
            .chars()
            .any(|c| c.is_control() || c == aw_model::CH_OBJECT);
    plain.then(|| text.to_owned())
}

/// Whether the caret story is a header or footer.
pub(crate) fn in_header_footer(ed: &Editor) -> bool {
    matches!(ed.sel.focus.story, StoryId::HeaderFooter(_))
}

/// Whole-document counts for the status bar and Word Count: the body, plus footnotes and
/// endnotes only with `include_notes` (Word leaves them out unless "Include textboxes,
/// footnotes and endnotes" is checked).
pub fn document_counts(ed: &Editor, include_notes: bool) -> Counts {
    let doc = &ed.doc;
    let has_notes = doc
        .footnotes
        .iter()
        .chain(&doc.endnotes)
        .any(|n| n.special.is_none());
    if include_notes || !has_notes {
        return ed.counts(None, false);
    }
    let mut without = doc.clone();
    without.footnotes.retain(|n| n.special.is_some());
    without.endnotes.retain(|n| n.special.is_some());
    Editor::new(without).counts(None, false)
}

/// A `describe_time` text inside a sentence: "today at 4:32 PM", "on 10/18/2026 2:31 PM".
fn mid_sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) if s.starts_with("Today") || s.starts_with("Yesterday") => {
            f.to_lowercase().chain(c).collect()
        }
        _ => format!("on {s}"),
    }
}

#[cfg(test)]
mod file_tests {
    //! Open, save and recovery as the window sees them (the file format kept, read-only
    //! files, the AutoRecover folder, Document Recovery).
    use super::*;
    use crate::host::{DocumentHost, SaveCheck};

    fn fonts() -> Arc<FontSystem> {
        static FONTS: std::sync::OnceLock<Arc<FontSystem>> = std::sync::OnceLock::new();
        FONTS.get_or_init(|| Arc::new(FontSystem::new())).clone()
    }

    fn host_in(dir: &Path, recovery: Option<PathBuf>) -> EditorHost {
        let mut cfg = HostConfig::headless(dir.join("run"));
        cfg.autocorrect = aw_edit::AutoCorrectOptions::none();
        cfg.recovery_dir = recovery.clone();
        cfg.autorecover_folder = recovery;
        cfg.user_name = "Tester".into();
        EditorHost::with_fonts(cfg, fonts())
    }

    fn docx_bytes(text: &str) -> Vec<u8> {
        aw_docx::write_docx(&aw_model::testing::doc_with_paragraphs(&[text])).unwrap()
    }

    /// Each save hands the shell its own notes (taken once), even when they read the same
    /// as the last save's: a second lost byte within seconds is reported too.
    #[test]
    fn every_save_hands_over_its_own_notes() {
        let dir = crate::test_support::temp_dir("host-save-notes");
        let path = dir.join("g3.txt");
        std::fs::write(&path, b"caf\xc3\xa9\na\xffb\nc\xfed\n").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        for line in [1usize, 2] {
            // Delete the line's U+FFFD (after its first letter) and save.
            h.editor_mut().sel = aw_model::Selection::caret(aw_model::DocPos::body(line, 1));
            h.editor_mut().delete(aw_edit::DeleteKind::Forward);
            h.save(&path, h.file_format()).unwrap();
            let notes = h.take_save_notes();
            assert_eq!(notes.len(), 1, "line {line}: {notes:?}");
            assert!(notes[0].contains("no longer in the file"), "{notes:?}");
            assert!(h.take_save_notes().is_empty(), "taken once");
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xc3\xa9\nab\ncd\n");
        // A save that keeps everything has nothing to say.
        h.save(&path, h.file_format()).unwrap();
        assert!(h.take_save_notes().is_empty());
    }

    #[test]
    fn text_files_are_saved_as_text_whatever_their_name() {
        let dir = crate::test_support::temp_dir("host-textfmt");
        for name in ["notes.md", "data.csv", "README", "app.log", "a.text"] {
            let path = dir.join(name);
            std::fs::write(&path, b"# Title\n\nSome *markdown* text.\n").unwrap();
            let mut h = host_in(&dir, None);
            h.open(&path).unwrap();
            assert_eq!(h.file_format(), SaveFormat::Txt, "{name}");
            h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
            h.editor_mut().type_text("Added");
            // Plain text only: nothing to ask, and the file stays text.
            assert_eq!(h.save_check(&path, h.file_format()), None, "{name}");
            h.save(&path, h.file_format()).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.starts_with(b"PK"), "{name} became a zip");
            assert!(String::from_utf8_lossy(&bytes).contains("Added"), "{name}");
            assert_eq!(h.file_format(), SaveFormat::Txt, "{name} after saving");
            // Formatting that text can't hold: Word asks (Keep Text Only?) first.
            h.editor_mut().select_all();
            h.editor_mut().toggle(aw_edit::Toggle::Bold);
            assert_eq!(
                h.save_check(&path, h.file_format()),
                Some(SaveCheck::PlainTextLosesContent),
                "{name}"
            );
        }
        // A Word document stays one; Save As plain text makes the file text.
        let docx = dir.join("w.docx");
        std::fs::write(&docx, docx_bytes("word")).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&docx).unwrap();
        assert_eq!(h.file_format(), SaveFormat::Docx);
        let as_text = dir.join("w-as-text");
        h.save(&as_text, SaveFormat::Txt).unwrap();
        assert_eq!(h.file_format(), SaveFormat::Txt);
        h.save(&dir.join("back.docx"), SaveFormat::Docx).unwrap();
        assert_eq!(h.file_format(), SaveFormat::Docx);
    }

    #[test]
    fn a_kept_unsaved_copy_opens_as_a_recovered_unsaved_document() {
        let dir = crate::test_support::temp_dir("host-arfolder");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        let kept = ar.join("Document1 (Unsaved 2026-10-21 19.32).docx");
        std::fs::write(&kept, docx_bytes("Unsaved precious text")).unwrap();
        let mut h = host_in(&dir, Some(ar.clone()));
        h.open(&kept).unwrap();
        assert_eq!(h.path(), None, "Save goes to Save As");
        assert!(
            h.is_dirty() && !h.is_pristine(),
            "not replaced by the next Open"
        );
        assert!(h.title().contains("Unsaved"));
        assert!(
            h.info_bar[0].starts_with("RECOVERED UNSAVED FILE"),
            "{:?}",
            h.info_bar
        );
        assert_eq!(h.editor().doc.plain_text(), "Unsaved precious text\n");
        // Saving into the folder AutoRecover prunes is refused, even through a link.
        let before = std::fs::read(&kept).unwrap();
        assert!(matches!(
            h.save(&kept, SaveFormat::Docx),
            Err(HostError::Invalid(_))
        ));
        assert!(h.save(&ar.join("mine.docx"), SaveFormat::Docx).is_err());
        let link = dir.join("link.docx");
        std::os::unix::fs::symlink(&kept, &link).unwrap();
        assert!(h.save(&link, SaveFormat::Docx).is_err());
        assert_eq!(std::fs::read(&kept).unwrap(), before);
        // Anywhere else is fine, and the document is then that file.
        let mine = dir.join("mine.docx");
        h.save(&mine, SaveFormat::Docx).unwrap();
        assert_eq!(h.path(), Some(mine.as_path()));
        assert!(!h.info_bar.iter().any(|m| m.starts_with("RECOVERED")));
        // An ordinary file elsewhere opens normally.
        let mut h = host_in(&dir, Some(ar));
        h.open(&mine).unwrap();
        assert_eq!(h.path(), Some(mine.as_path()));
        assert!(!h.is_dirty());
    }

    #[test]
    fn document_recovery_keeps_the_snapshot_until_the_document_is_saved() {
        let dir = crate::test_support::temp_dir("host-recover");
        let ar = dir.join("autorecover");
        let dead = files::RecoverMeta {
            original_path: None,
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: i32::MAX as u32 - 11,
            title: "Document1".into(),
        };
        assert!(!files::pid_alive(dead.pid));
        files::write_autorecover(&ar, "crashed", &docx_bytes("Precious crashed work"), &dead)
            .unwrap();
        let item = files::find_recoverable(&ar).pop().expect("offered");
        let mut h = host_in(&dir, Some(ar.clone()));
        h.recover(&item).unwrap();
        assert_eq!(h.editor().doc.plain_text(), "Precious crashed work\n");
        // Still on disk, now owned by this window under an AutoRecover id of its own (no
        // other window shares it): not offered to other windows while it runs, offered
        // again if it crashes too.
        let (docx, json) = h.autorec.files.clone().expect("taken over");
        assert_ne!(json, item.json, "a fresh AutoRecover id");
        assert!(!item.docx.exists() && !item.json.exists());
        assert!(docx.is_file() && json.is_file());
        let meta: files::RecoverMeta =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        assert_eq!(meta.pid, std::process::id());
        assert_eq!(meta.title, "Document1");
        assert!(files::find_recoverable(&ar).is_empty());
        // The next snapshot replaces it (one pair, the recovered title kept).
        h.editor_mut().type_text("More ");
        h.autorecover(&ar).unwrap().expect("snapshot");
        let names: Vec<String> = std::fs::read_dir(&ar)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let meta: files::RecoverMeta =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        assert_eq!(meta.title, "Document1");
        // Saving the recovered document removes the snapshot.
        h.save(&dir.join("saved.docx"), SaveFormat::Docx).unwrap();
        assert!(!docx.exists() && !json.exists());
    }

    #[test]
    fn a_read_only_file_is_never_overwritten() {
        use std::os::unix::fs::PermissionsExt;
        if crate::paths::euid() == 0 {
            eprintln!("skipped: root may write read-only files");
            return;
        }
        let dir = crate::test_support::temp_dir("host-readonly");
        let ro = dir.join("ro.docx");
        std::fs::write(&ro, docx_bytes("protected")).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let before = std::fs::read(&ro).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&ro).unwrap();
        assert!(
            h.info_bar.iter().any(|m| m.starts_with("READ-ONLY")),
            "{:?}",
            h.info_bar
        );
        h.editor_mut().type_text("EDITED ");
        let err = h.save(&ro, SaveFormat::Docx).unwrap_err();
        assert!(err.to_string().contains("read-only"), "{err}");
        assert_eq!(std::fs::read(&ro).unwrap(), before);
        assert!(h.is_dirty(), "the edits are not marked saved");
        // Save As elsewhere works and clears the note.
        let copy = dir.join("copy.docx");
        h.save(&copy, SaveFormat::Docx).unwrap();
        assert!(!h.info_bar.iter().any(|m| m.starts_with("READ-ONLY")));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn saving_a_symlinked_document_updates_the_file_it_points_to() {
        let dir = crate::test_support::temp_dir("host-symlink");
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::fs::create_dir_all(dir.join("linkdir")).unwrap();
        let target = dir.join("real/target.docx");
        std::fs::write(&target, docx_bytes("original")).unwrap();
        let link = dir.join("linkdir/link.docx");
        std::os::unix::fs::symlink("../real/target.docx", &link).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&link).unwrap();
        h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
        h.editor_mut().type_text(" EDITED");
        h.save(&link, SaveFormat::Docx).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let (back, _) = aw_docx::read_docx(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(back.plain_text(), "original EDITED\n");
        assert_eq!(
            h.path(),
            Some(link.as_path()),
            "the window keeps the link's name"
        );
    }

    #[test]
    fn a_new_document_from_a_macro_template_has_no_macros() {
        let dir = crate::test_support::temp_dir("host-dotm");
        let mut doc = aw_model::testing::doc_with_paragraphs(&["From the template"]);
        let pkg = Arc::make_mut(&mut doc.package);
        pkg.parts.push(aw_model::PassthroughPart {
            name: "word/vbaProject.bin".into(),
            content_type: aw_docx::package::CT_VBA_PROJECT.into(),
            data: Arc::from(&b"VBA"[..]),
        });
        pkg.doc_rels.push(aw_model::Relationship {
            id: "rIdVba".into(),
            rel_type: aw_docx::package::REL_VBA_PROJECT.into(),
            target: "vbaProject.bin".into(),
            external: false,
        });
        aw_docx::package::set_main_kind(&mut doc, aw_docx::package::MainKind::MacroTemplate);
        let dotm = dir.join("macro.dotm");
        std::fs::write(&dotm, aw_docx::write_docx(&doc).unwrap()).unwrap();
        let mut h = host_in(&dir, None);
        h.new_from_template_file(&dotm).unwrap();
        assert_eq!(h.path(), None);
        assert!(!aw_docx::package::has_macros(&h.editor().doc));
        assert!(
            !h.info_bar.iter().any(|m| m.contains("macros")),
            "{:?}",
            h.info_bar
        );
        let out = dir.join("new.docx");
        assert_eq!(
            h.save_check(&out, SaveFormat::Docx),
            None,
            "no macro question"
        );
        h.save(&out, SaveFormat::Docx).unwrap();
        let (back, _) = aw_docx::read_docx(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(
            aw_docx::package::main_kind(&back),
            aw_docx::package::MainKind::Document
        );
        assert_eq!(back.plain_text(), "From the template\n");
    }

    /// Open `bytes` as `name`, type "X" at the end, Ctrl+S (no question may come up),
    /// and return the file's bytes.
    fn text_saved_after_typing(dir: &Path, name: &str, bytes: &[u8]) -> Vec<u8> {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut h = host_in(dir, None);
        h.open(&path).unwrap();
        h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
        h.editor_mut().type_text("X");
        assert_eq!(h.save_check(&path, h.file_format()), None, "{name}");
        h.save(&path, h.file_format()).unwrap();
        std::fs::read(&path).unwrap()
    }

    #[test]
    fn plain_text_files_keep_every_line_end() {
        let dir = crate::test_support::temp_dir("host-line-ends");
        // A log with a progress line (one bare CR) stays as it was: the CR stays a CR and
        // the file never becomes a CR-only file that cat, grep and wc see as one line.
        let out = text_saved_after_typing(
            &dir,
            "dl.log",
            b"line1\nprogress 10%\rprogress 100%\nline3\nline4\n",
        );
        assert_eq!(out, b"line1\nprogress 10%\rprogress 100%\nline3\nline4X\n");
        // One CRLF in an LF file stays the only CRLF; no other line changes.
        assert_eq!(
            text_saved_after_typing(&dir, "one-crlf.txt", b"a\nb\r\nc\nd\n"),
            b"a\nb\r\nc\ndX\n"
        );
        // A CRLF file with one stray LF keeps it; an old Mac file stays CR.
        assert_eq!(
            text_saved_after_typing(&dir, "win.txt", b"a\r\nb\nc\r\nd\r\n"),
            b"a\r\nb\nc\r\ndX\r\n"
        );
        assert_eq!(
            text_saved_after_typing(&dir, "mac.txt", b"a\rb\rc\r"),
            b"a\rb\rcX\r"
        );
        assert_eq!(
            text_saved_after_typing(&dir, "mixed-end.txt", b"a\rb\rc\n"),
            b"a\rb\rcX\n"
        );
        assert_eq!(
            text_saved_after_typing(&dir, "tie.txt", b"a\r\nb\nc"),
            b"a\r\nb\ncX"
        );
        // Doubled CRs of a Windows file: neither LF nor extra lines appear.
        assert_eq!(
            text_saved_after_typing(&dir, "crcrlf.txt", b"a\r\r\nb\r\r\n"),
            b"a\r\r\nb\rX\r\n"
        );
    }

    #[test]
    fn a_text_file_changes_only_where_it_was_edited() {
        let dir = crate::test_support::temp_dir("host-text-bytes");
        // Mostly UTF-8 with one bad byte: read as UTF-8 with a notice, and an arrow typed
        // on the last line leaves the other lines' bytes alone.
        let path = dir.join("b.txt");
        std::fs::write(&path, b"caf\xc3\xa9 ok\nbad\xff byte\nlast\n").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        assert_eq!(
            h.editor().doc.plain_text(),
            "café ok\nbad\u{FFFD} byte\nlast\n"
        );
        assert!(
            h.info_bar
                .iter()
                .any(|m| m.contains("isn't valid Unicode (UTF-8)")),
            "{:?}",
            h.info_bar
        );
        h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
        h.editor_mut().type_text("\u{2192}");
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"caf\xc3\xa9 ok\nbad\xff byte\nlast\xe2\x86\x92\n"
        );
        // A Windows-1252 file says so when it opens, and says when a save had to make it
        // UTF-8; the next save stays UTF-8.
        let path = dir.join("latin1.txt");
        std::fs::write(&path, b"caf\xe9\nna\xefve\n").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        assert!(
            h.info_bar
                .iter()
                .any(|m| m.contains("Western European (Windows)")),
            "{:?}",
            h.info_bar
        );
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xe9\nna\xefve\n");
        h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
        h.editor_mut().type_text("\u{2192}");
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            "\u{feff}café\nnaïve\u{2192}\n".as_bytes()
        );
        assert!(
            h.info_bar
                .iter()
                .any(|m| m.contains("now saved as Unicode (UTF-8)")),
            "{:?}",
            h.info_bar
        );
        h.editor_mut().undo();
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            "\u{feff}café\nnaïve\n".as_bytes()
        );
    }

    #[test]
    fn a_windows_1252_file_asks_before_a_save_it_cannot_hold() {
        let dir = crate::test_support::temp_dir("host-file-conversion");
        let path = dir.join("latin1.txt");
        std::fs::write(&path, b"caf\xe9\r\nlast\r\n").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        assert_eq!(h.save_check(&path, h.file_format()), None);
        h.editor_mut().sel = aw_model::Selection::caret(h.editor().doc.end_pos());
        h.editor_mut().type_text("\u{2192}");
        // Word's File Conversion question, before anything is written.
        assert_eq!(
            h.save_check(&path, h.file_format()),
            Some(SaveCheck::TextEncoding)
        );
        // No: the file stays Windows-1252, the arrow is saved as "?".
        assert_eq!(
            h.apply(&AppCommand::TextFileEncoding { keep: true }),
            crate::host::CommandOutcome::Done
        );
        assert_eq!(h.save_check(&path, h.file_format()), None, "answered");
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xe9\r\nlast?\r\n");
        assert!(!h.is_dirty());
        // Asked again once the text changes; Yes: Unicode (UTF-8), every character kept.
        h.editor_mut().type_text("!");
        assert_eq!(
            h.save_check(&path, h.file_format()),
            Some(SaveCheck::TextEncoding)
        );
        h.apply(&AppCommand::TextFileEncoding { keep: false });
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            "\u{feff}café\r\nlast\u{2192}!\r\n".as_bytes()
        );
        assert!(
            h.info_bar
                .iter()
                .any(|m| m.contains("now saved as Unicode (UTF-8)")),
            "{:?}",
            h.info_bar
        );
        assert_eq!(h.save_check(&path, h.file_format()), None, "UTF-8 holds it");
    }

    #[test]
    fn the_info_bar_counts_the_bytes_a_text_file_still_keeps() {
        let dir = crate::test_support::temp_dir("host-text-info");
        let path = dir.join("mixed.txt");
        std::fs::write(
            &path,
            b"caf\xc3\xa9 line one\nsecond line\r\nbad \xff byte here\nfourth line\nlast\n",
        )
        .unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        let line = |h: &EditorHost| {
            h.info_bar
                .iter()
                .find(|m| m.starts_with(files::UNDECODABLE_INFO_START))
                .cloned()
        };
        assert!(line(&h).is_some_and(|l| l.contains("1 byte that isn't")));
        // A copy of the U+FFFD pasted at the start of line 2: the original keeps FF.
        let at = |para: u32, offset: u32| {
            aw_model::DocPos::new(
                aw_model::StoryId::Body,
                aw_model::BlockPath(vec![para]),
                offset,
            )
        };
        h.editor_mut().sel = aw_model::Selection::caret(at(1, 0));
        h.editor_mut().type_text("\u{FFFD}");
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"caf\xc3\xa9 line one\n\xef\xbf\xbdsecond line\r\nbad \xff byte here\nfourth line\nlast\n"
        );
        assert!(line(&h).is_some_and(|l| l.contains("1 byte that isn't")));
        // The bad byte's line deleted: the file has no such byte now, and the bar says
        // nothing about one.
        h.editor_mut().sel = aw_model::Selection {
            anchor: at(2, 0),
            focus: at(3, 0),
            ..aw_model::Selection::caret(at(2, 0))
        };
        h.editor_mut().delete(aw_edit::DeleteKind::Backward);
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"caf\xc3\xa9 line one\n\xef\xbf\xbdsecond line\r\nfourth line\nlast\n"
        );
        assert_eq!(line(&h), None, "{:?}", h.info_bar);
        // The save says that the byte went, and how to get it back.
        let said = h
            .message
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(
            said.starts_with("1 byte that wasn't valid Unicode (UTF-8) text is no longer"),
            "{said}"
        );
        // Undo, and save again: the byte is back where it was.
        assert!(h.editor_mut().undo());
        h.save(&path, h.file_format()).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"caf\xc3\xa9 line one\n\xef\xbf\xbdsecond line\r\nbad \xff byte here\nfourth line\nlast\n"
        );
        assert!(line(&h).is_some_and(|l| l.contains("1 byte that isn't")));
    }

    #[test]
    fn a_text_file_from_document_recovery_keeps_its_encoding_and_line_ends() {
        let dir = crate::test_support::temp_dir("host-recover-text");
        let ar = dir.join("autorecover");
        let path = dir.join("rec.txt");
        std::fs::write(&path, b"caf\xe9 line\r\nsecond \xff line\r\n").unwrap();
        // The window that had it open, until it was killed: its snapshot (a .docx) and
        // the text format kept beside it.
        let mut a = host_in(&dir, Some(ar.clone()));
        a.open(&path).unwrap();
        a.editor_mut().sel = aw_model::Selection::caret(a.editor().doc.end_pos());
        a.editor_mut().type_text(" EDIT");
        a.autorecover(&ar).unwrap().expect("a snapshot");
        assert!(files::text_record_path(&ar, &a.autorec.id).is_file());
        let (_, json) = a.autorec.files.clone().unwrap();
        let meta: files::RecoverMeta =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        files::adopt_autorecover(
            &json,
            &files::RecoverMeta {
                pid: i32::MAX as u32 - 21,
                ..meta
            },
        )
        .unwrap();
        // Killed: nothing is cleaned up.
        a.autorec.files = None;
        a.autorec.text_record = None;
        drop(a);
        let item = files::find_recoverable(&ar).pop().expect("offered");
        let mut b = host_in(&dir, Some(ar.clone()));
        b.recover(&item).unwrap();
        assert_eq!(
            b.editor().doc.plain_text(),
            "caf\u{e9} line\nsecond \u{ff} line EDIT\n"
        );
        assert_eq!(
            b.file_format(),
            SaveFormat::Txt,
            "Save As offers Plain Text"
        );
        // Save As names it as recovered and knows the file's folder: the file's own name
        // would replace a different "rec.txt" in the folder Save As starts in.
        assert_eq!(b.suggested_file_name(), "rec (Recovered)");
        assert_eq!(b.recovered_from_folder(), Some(dir.as_path()));
        assert!(files::text_record_path(&ar, &b.autorec.id).is_file());
        // Saved back over its file: Windows-1252 and CRLF, as it was.
        b.save(&path, SaveFormat::Txt).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"caf\xe9 line\r\nsecond \xff line EDIT\r\n"
        );
        // Saving removed the snapshot and its text format.
        assert!(!files::text_record_path(&ar, &b.autorec.id).exists() || b.autorec.files.is_none());
        drop(b);
        let left: Vec<String> = std::fs::read_dir(&ar)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_text_file_from_document_recovery_keeps_its_bytes_where_they_are() {
        // A mostly UTF-8 file with Latin-1 bytes and mixed line ends, edited (a line
        // moved, Replace All), then its window killed: the snapshot carries each
        // U+FFFD's bytes and each line's line end, and saving the recovered document
        // over the file writes every one where its character is.
        let dir = crate::test_support::temp_dir("host-recover-bytes");
        let ar = dir.join("autorecover");
        let path = dir.join("rows.csv");
        std::fs::write(
            &path,
            b"id,name,city\xc3\xa0\n1,Jos\xe9,M\xe1laga\r\n2,Ana,Le\xf3n\nend\r\n",
        )
        .unwrap();
        let mut a = host_in(&dir, Some(ar.clone()));
        a.open(&path).unwrap();
        let ed = a.editor_mut();
        ed.sel = aw_model::Selection {
            anchor: aw_model::DocPos::body(1, 0),
            ..aw_model::Selection::caret(aw_model::DocPos::body(2, 0))
        };
        let frag = ed.cut().unwrap();
        ed.sel = aw_model::Selection::caret(aw_model::DocPos::body(2, 0));
        ed.paste(&frag, aw_edit::PasteMode::KeepSource);
        ed.sel = aw_model::Selection::caret(aw_model::DocPos::body(0, 0));
        ed.replace_all(",", ";", &aw_edit::FindOptions::default());
        a.autorecover(&ar).unwrap().expect("a snapshot");
        let (_, json) = a.autorec.files.clone().unwrap();
        let meta: files::RecoverMeta =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        files::adopt_autorecover(
            &json,
            &files::RecoverMeta {
                pid: i32::MAX as u32 - 23,
                ..meta
            },
        )
        .unwrap();
        a.autorec.files = None;
        a.autorec.text_record = None;
        drop(a);
        let item = files::find_recoverable(&ar).pop().expect("offered");
        let mut b = host_in(&dir, Some(ar.clone()));
        b.recover(&item).unwrap();
        b.save(&path, SaveFormat::Txt).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"id;name;city\xc3\xa0\n2;Ana;Le\xf3n\n1;Jos\xe9;M\xe1laga\r\nend\r\n"
        );
    }

    #[test]
    fn a_property_change_on_an_unsaved_document_reaches_autorecover() {
        let dir = crate::test_support::temp_dir("host-props-autorecover");
        let ar = dir.join("autorecover");
        let mut h = host_in(&dir, None);
        h.editor_mut().type_text("Body text first");
        h.autorecover(&ar).unwrap().expect("snapshot");
        let rev = h.editor().revision();
        let mut props = h.properties();
        props.title = "PropTitleXYZ".into();
        h.set_properties(props);
        assert_ne!(h.editor().revision(), rev, "a new revision");
        let snap = h.autorecover(&ar).unwrap().expect("a new snapshot");
        let (doc, _) = aw_docx::read_docx(&std::fs::read(snap).unwrap()).unwrap();
        assert_eq!(doc.core.title.as_deref(), Some("PropTitleXYZ"));
        // Nothing changed: no new revision.
        let rev = h.editor().revision();
        let same = h.properties();
        h.set_properties(same);
        assert_eq!(h.editor().revision(), rev);
    }

    fn saving_copies(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with(".axentra-word-saving-") && !n.ends_with(".info")
            })
            .count()
    }

    #[test]
    fn an_interrupted_save_of_a_hard_linked_document_is_offered_on_open() {
        let dir = crate::test_support::temp_dir("host-interrupted-save");
        let a = dir.join("a.docx");
        let b = dir.join("b.docx");
        // The save was cut off before it changed the file: both names hold the old
        // version, and the copy of the version being saved is beside them, from a
        // process that is gone.
        let old = docx_bytes("The old version");
        std::fs::write(&a, &old).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let saving = docx_bytes("The version being saved");
        let dead = i32::MAX as u32 - 13;
        let copy = crate::paths::interrupted_save_for_tests(&a, &saving, Some(&old), dead);
        // Offered through either name (one file).
        let offered = |p: &Path| crate::paths::interrupted_save(p).map(|j| j.copy);
        assert_eq!(offered(&b), Some(copy.clone()));
        let mut h = host_in(&dir, None);
        h.open(&b).unwrap();
        assert_eq!(h.editor().doc.plain_text(), "The version being saved\n");
        assert!(h.is_dirty());
        assert!(
            h.info_bar[0].starts_with("SAVE INTERRUPTED: Axentra Word stopped while"),
            "{:?}",
            h.info_bar
        );
        assert_eq!(h.path(), Some(b.as_path()));
        // Taken over by this window: not offered elsewhere while it runs.
        assert!(!copy.exists());
        assert_eq!(offered(&a), None);
        assert_eq!(saving_copies(&dir), 1);
        // Saving finishes the save: both names, and no copy left.
        h.save(&b, h.file_format()).unwrap();
        for p in [&a, &b] {
            let (doc, _) = aw_docx::read_docx(&std::fs::read(p).unwrap()).unwrap();
            assert_eq!(doc.plain_text(), "The version being saved\n");
        }
        assert_eq!(saving_copies(&dir), 0);
        // A copy equal to the file is a save that finished: removed, nothing offered.
        let now = std::fs::read(&a).unwrap();
        let copy = crate::paths::interrupted_save_for_tests(&a, &now, Some(&old), dead);
        let mut h = host_in(&dir, None);
        h.open(&a).unwrap();
        assert!(!copy.exists());
        assert!(!h.is_dirty());
        assert!(!h.info_bar.iter().any(|m| m.starts_with("SAVE INTERRUPTED")));
        // Closing without saving leaves the file as it is and drops the copy.
        crate::paths::interrupted_save_for_tests(&a, &docx_bytes("Unwanted"), Some(&now), dead);
        let mut h = host_in(&dir, None);
        h.open(&a).unwrap();
        assert!(h.is_dirty());
        drop(h);
        assert_eq!(saving_copies(&dir), 0);
        let (doc, _) = aw_docx::read_docx(&std::fs::read(&a).unwrap()).unwrap();
        assert_eq!(doc.plain_text(), "The version being saved\n");
    }

    #[test]
    fn a_stale_interrupted_save_never_replaces_newer_work() {
        // An hour-old copy of an interrupted save, and the file saved again since
        // (through its other name): the copy opens only as a separate document, and
        // saving goes to Save As, so the newer work is never overwritten.
        let dir = crate::test_support::temp_dir("host-interrupted-stale");
        let a = dir.join("a.docx");
        let b = dir.join("b.docx");
        let old = docx_bytes("Base text");
        std::fs::write(&a, &old).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let dead = i32::MAX as u32 - 17;
        crate::paths::interrupted_save_for_tests(
            &a,
            &docx_bytes("JOURNAL VERSION text"),
            Some(&old),
            dead,
        );
        let newer = docx_bytes("Base text NEWER WORK VIA B");
        std::fs::write(&b, &newer).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&a).unwrap();
        assert_eq!(h.editor().doc.plain_text(), "JOURNAL VERSION text\n");
        assert_eq!(h.path(), None, "not the file: Save goes to Save As");
        assert_eq!(h.title(), "a (Recovered)");
        assert_eq!(h.suggested_file_name(), "a (Recovered)");
        assert_eq!(h.recovered_from_folder(), Some(dir.as_path()));
        assert!(
            h.info_bar[0].contains(&format!("choose that file in {}", dir.display())),
            "{:?}",
            h.info_bar
        );
        assert!(h.is_dirty());
        assert!(
            h.info_bar[0].contains("the file has changed since then, so it is left as it is"),
            "{:?}",
            h.info_bar
        );
        // Kept elsewhere with Save As: the file keeps the newer work, and the copy goes.
        let kept = dir.join("kept.docx");
        h.save(&kept, SaveFormat::Docx).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), newer);
        assert_eq!(saving_copies(&dir), 0);
        let (doc, _) = aw_docx::read_docx(&std::fs::read(&kept).unwrap()).unwrap();
        assert_eq!(doc.plain_text(), "JOURNAL VERSION text\n");
        // The next open shows the file.
        let mut h = host_in(&dir, None);
        h.open(&a).unwrap();
        assert_eq!(h.editor().doc.plain_text(), "Base text NEWER WORK VIA B\n");
        assert!(!h.is_dirty());
    }

    #[test]
    fn a_recovered_and_saved_document_is_not_offered_again() {
        // A window had a.docx's interrupted save open over the file (it adopted the
        // copy) and was killed: its AutoRecover snapshot and the copy are left. The
        // snapshot is recovered and saved over the file: the copy goes with it, and
        // opening the file shows the file, not "a (Recovered)" again.
        let dir = crate::test_support::temp_dir("host-recover-interrupted");
        let ar = dir.join("autorecover");
        let a = dir.join("a.docx");
        let b = dir.join("b.docx");
        let old = docx_bytes("Base text");
        std::fs::write(&a, &old).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let gone = i32::MAX as u32 - 23;
        crate::paths::interrupted_save_for_tests(
            &a,
            &docx_bytes("INTERRUPTED VERSION text"),
            Some(&old),
            gone,
        );
        let mut w = host_in(&dir, Some(ar.clone()));
        w.open(&b).unwrap();
        assert_eq!(w.path(), Some(b.as_path()));
        w.editor_mut().sel = aw_model::Selection::caret(w.editor().doc.end_pos());
        w.editor_mut().type_text(" more");
        w.autorecover(&ar).unwrap().expect("a snapshot");
        let (_, json) = w.autorec.files.clone().unwrap();
        let copy = w.interrupted_copy.as_ref().unwrap().0.clone();
        // Killed: the snapshot names a gone window, and so does the copy it held.
        let dead = i32::MAX as u32 - 29;
        let meta: files::RecoverMeta =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        files::adopt_autorecover(&json, &files::RecoverMeta { pid: dead, ..meta }).unwrap();
        // The copy's record: `.<id>.info` beside `.<id>.docx`.
        let info_of = |copy: &Path| {
            let n = copy.file_name().unwrap().to_str().unwrap();
            dir.join(format!(
                ".{}.info",
                n.trim_start_matches('.').split('.').next().unwrap()
            ))
        };
        let name = copy.file_name().unwrap().to_str().unwrap().to_owned();
        let me = format!("-{}-a", std::process::id());
        let dead_copy = copy.with_file_name(name.replace(&me, &format!("-{dead}-a")));
        std::fs::rename(&copy, &dead_copy).unwrap();
        let mut rec: crate::paths::SavingInfo =
            serde_json::from_slice(&std::fs::read(info_of(&copy)).unwrap()).unwrap();
        rec.pid = dead;
        std::fs::remove_file(info_of(&copy)).unwrap();
        std::fs::write(info_of(&dead_copy), serde_json::to_vec(&rec).unwrap()).unwrap();
        w.autorec.files = None;
        w.autorec.text_record = None;
        w.interrupted_copy = None;
        drop(w);
        assert_eq!(saving_copies(&dir), 1);
        let item = files::find_recoverable(&ar).pop().expect("offered");
        let mut h = host_in(&dir, Some(ar.clone()));
        h.recover(&item).unwrap();
        assert_eq!(
            h.editor().doc.plain_text(),
            "INTERRUPTED VERSION text more\n"
        );
        h.save(&b, SaveFormat::Docx).unwrap();
        assert_eq!(saving_copies(&dir), 0, "the copy went with the save");
        let mut h = host_in(&dir, None);
        h.open(&a).unwrap();
        assert_eq!(h.title(), "a");
        assert_eq!(
            h.editor().doc.plain_text(),
            "INTERRUPTED VERSION text more\n"
        );
        assert!(!h.is_dirty());
        assert!(!h.info_bar.iter().any(|m| m.starts_with("SAVE INTERRUPTED")));
    }

    #[test]
    fn saving_into_a_folder_that_was_moved_fails_and_names_it() {
        let dir = crate::test_support::temp_dir("host-moved-folder");
        let x = dir.join("x");
        std::fs::create_dir_all(&x).unwrap();
        let path = x.join("doc.docx");
        std::fs::write(&path, docx_bytes("Old")).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        h.editor_mut().type_text("New ");
        std::fs::rename(&x, dir.join("y")).unwrap();
        let err = h.save(&path, h.file_format()).unwrap_err().to_string();
        assert!(err.contains("doesn't exist") && err.contains("/x"), "{err}");
        assert!(!x.exists(), "the old folder is not made again");
        assert!(h.is_dirty());
        let (doc, _) = aw_docx::read_docx(&std::fs::read(dir.join("y/doc.docx")).unwrap()).unwrap();
        assert_eq!(doc.plain_text(), "Old\n");
    }

    #[test]
    fn plain_text_files_keep_their_control_characters() {
        let dir = crate::test_support::temp_dir("host-text-specials");
        // Form feeds, vertical tabs, soft and non-breaking hyphens come back as they were.
        let special = "page one\u{c}page two\u{b}same co\u{ad}operate non\u{2011}stop\n";
        let out = text_saved_after_typing(&dir, "specials.txt", special.as_bytes());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            special.replace("stop\n", "stopX\n")
        );
        // A NUL can't be kept: the info bar says so when the file opens.
        let nul = dir.join("nul.txt");
        std::fs::write(&nul, b"nul\x00here\nend\n").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&nul).unwrap();
        assert!(
            h.info_bar
                .iter()
                .any(|m| m.contains("1 character") && m.contains("NUL")),
            "{:?}",
            h.info_bar
        );
        let clean = dir.join("clean.txt");
        std::fs::write(&clean, b"plain\ttext\n").unwrap();
        h.open(&clean).unwrap();
        assert!(
            !h.info_bar.iter().any(|m| m.contains("can't keep")),
            "{:?}",
            h.info_bar
        );
    }

    #[test]
    fn a_zero_byte_docx_opens_as_a_blank_document_and_saves_into_the_file() {
        let dir = crate::test_support::temp_dir("host-empty-docx");
        let path = dir.join("New Document.docx");
        std::fs::write(&path, b"").unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        assert_eq!(h.path(), Some(path.as_path()));
        assert_eq!(h.file_format(), SaveFormat::Docx);
        assert_eq!(h.editor().doc.plain_text(), "\n");
        h.editor_mut().type_text("Hello");
        h.save(&path, h.file_format()).unwrap();
        let (back, _) = aw_docx::read_docx(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(back.plain_text(), "Hello\n");
    }

    #[test]
    fn total_editing_time_is_read_and_saved_with_the_document() {
        let dir = crate::test_support::temp_dir("host-total-time");
        let path = dir.join("edited.docx");
        let mut doc = aw_docx::import_plain_text("x");
        std::sync::Arc::make_mut(&mut doc.core).total_time = Some(13);
        std::fs::write(&path, aw_docx::write_docx(&doc).unwrap()).unwrap();
        let mut h = host_in(&dir, None);
        h.open(&path).unwrap();
        assert_eq!(h.properties().total_editing_minutes, 13);
        // Two minutes with the window in use add to it; a save stores the sum, as Word
        // adds each session's editing time.
        h.editing_secs += 120;
        assert_eq!(h.properties().total_editing_minutes, 15);
        h.save(&path, SaveFormat::Docx).unwrap();
        let (back, _) = aw_docx::read_docx(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(back.core.total_time, Some(15));
        // Time the window is not in use does not count.
        h.opened_at = None;
        let before = h.editing_minutes();
        assert_eq!(h.editing_minutes(), before);
        // A new document starts at none.
        h.replace_document(aw_docx::import_plain_text("y"), None);
        assert_eq!(h.properties().total_editing_minutes, 0);
    }
}
