//! Background spell checking ("Check spelling as you type").
//!
//! One worker thread owns the `aw_spell::Speller` (loaded once; reloaded when the
//! proofing language changes). The host sends it a job per paragraph whose top-level
//! block changed (blocks are `Arc`s, so a changed pointer means changed content) and per
//! paragraph the caret enters or leaves (the word being typed at the caret is not
//! flagged, so the paragraph is checked again once the caret moves on). Results are kept
//! per block pointer, so inserting or deleting paragraphs never invalidates the others;
//! entries for blocks that left the document are dropped.
//!
//! Context-menu suggestions are computed on the worker too (`suggest_with_timeout`).

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aw_model::{Block, BlockPath, DocPos, Document, Paragraph, RevisionKind, StoryId};
use aw_spell::{Issue, SpellOptions, Speller};

/// How long the worker may search for suggestions.
pub const SUGGEST_TIMEOUT: Duration = Duration::from_millis(300);
/// Suggestions shown in the context menu (Word shows up to 5).
pub const MAX_SUGGESTIONS: usize = 5;

/// A flagged range in one paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub range: Range<u32>,
    pub issue: Issue,
    pub word: String,
}

/// Paragraph key inside a top-level block: the path after the top index.
type SubPath = Vec<u32>;

struct Entry {
    /// Keeps the block alive so its pointer cannot be reused by another block.
    _block: Arc<Block>,
    paras: HashMap<SubPath, ParaState>,
}

#[derive(Default)]
struct ParaState {
    flags: Vec<Flag>,
    generation: u64,
    pending: bool,
    /// The caret offset the last check skipped around.
    caret: Option<u32>,
}

enum Msg {
    Check {
        key: (StoryId, usize),
        sub: SubPath,
        generation: u64,
        text: String,
        caret: Option<usize>,
    },
    Suggest {
        id: u64,
        word: String,
    },
    IgnoreAll(String),
    AddToDictionary(String),
    SetLanguage(String),
    SetOptions(SpellOptions),
    /// Re-read the custom dictionary (another window may have added words).
    ReloadCustom,
}

enum Event {
    Loaded(Option<String>),
    Checked {
        key: (StoryId, usize),
        sub: SubPath,
        generation: u64,
        flags: Vec<(Range<usize>, Issue)>,
    },
    Suggestions {
        id: u64,
        list: Vec<String>,
    },
    Error(String),
}

/// What the status bar's book icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Switched off in Options, or no dictionary.
    Off,
    /// Jobs outstanding.
    Checking,
    Errors,
    NoErrors,
}

/// The host side of the proofing worker.
pub struct Proofing {
    enabled: bool,
    tx: Option<Sender<Msg>>,
    rx: Option<Receiver<Event>>,
    /// Tag of the loaded dictionary; `None` while loading or when none was found.
    loaded: Option<String>,
    load_failed: bool,
    requested_lang: String,
    /// The options the worker checks with (kept so a restart uses them too).
    options: SpellOptions,
    entries: HashMap<(StoryId, usize), Entry>,
    /// Flags from before a custom-dictionary reload, shown (and used by the context
    /// menu) until each paragraph has been checked again, so squiggles don't blink off
    /// and a right-click right after switching windows still finds the word.
    stale: HashMap<(StoryId, usize), Entry>,
    /// Modification time of the custom dictionary when last read, and when it was last
    /// looked at (another window's "Add to Dictionary" changes it).
    custom_seen: Option<(Option<std::time::SystemTime>, std::time::Instant)>,
    pending: usize,
    next_gen: u64,
    caret: Option<(StoryId, BlockPath, u32)>,
    next_suggest: u64,
    suggest: Option<(u64, String, Option<Vec<String>>)>,
    pub(crate) last_error: Option<String>,
    waker: Waker,
}

/// Repaints the window when results arrive.
type Waker = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

impl Proofing {
    /// Start the worker and load the dictionary for `lang` ("en_US", "en-GB"...).
    pub fn start(lang: &str, options: SpellOptions, enabled: bool) -> Self {
        let mut p = Self::disabled();
        p.enabled = enabled;
        p.requested_lang = lang.to_owned();
        p.options = options;
        if !enabled {
            return p;
        }
        let (tx, jobs) = mpsc::channel::<Msg>();
        let (ev_tx, rx) = mpsc::channel::<Event>();
        let lang = lang.to_owned();
        let waker = p.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("proofing".into())
            .spawn(move || worker(lang, options, jobs, ev_tx, waker));
        match spawned {
            Ok(_) => {
                p.tx = Some(tx);
                p.rx = Some(rx);
            }
            Err(e) => {
                log::warn!("proofing worker could not start: {e}");
                p.load_failed = true;
            }
        }
        p
    }

    /// No spell checking at all.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            tx: None,
            rx: None,
            loaded: None,
            load_failed: false,
            requested_lang: String::new(),
            options: SpellOptions::default(),
            entries: HashMap::new(),
            stale: HashMap::new(),
            custom_seen: None,
            pending: 0,
            next_gen: 1,
            caret: None,
            next_suggest: 1,
            suggest: None,
            last_error: None,
            waker: Arc::new(Mutex::new(None)),
        }
    }

    /// Called from the worker side to repaint when results arrive.
    pub fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut w) = self.waker.lock() {
            *w = Some(wake);
        }
    }

    /// The dictionary tag in use, if any.
    pub fn language(&self) -> Option<&str> {
        self.loaded.as_deref()
    }

    /// The language asked for (shown while loading).
    pub fn requested_language(&self) -> &str {
        &self.requested_lang
    }

    pub fn state(&self) -> State {
        if !self.enabled || self.load_failed || self.tx.is_none() {
            return State::Off;
        }
        if self.loaded.is_none() || self.pending > 0 {
            return State::Checking;
        }
        if self
            .entries
            .values()
            .any(|e| e.paras.values().any(|p| !p.flags.is_empty()))
        {
            State::Errors
        } else {
            State::NoErrors
        }
    }

    /// Take worker results. Returns true when flags changed (repaint).
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        let mut changed = false;
        for ev in events {
            match ev {
                Event::Loaded(tag) => {
                    self.load_failed = tag.is_none();
                    self.loaded = tag;
                    changed = true;
                }
                Event::Checked {
                    key,
                    sub,
                    generation,
                    flags,
                } => {
                    self.pending = self.pending.saturating_sub(1);
                    let Some(entry) = self.entries.get_mut(&key) else {
                        continue;
                    };
                    let Some(ps) = entry.paras.get_mut(&sub) else {
                        continue;
                    };
                    if ps.generation != generation {
                        continue;
                    }
                    ps.pending = false;
                    // Checked again: the flags from before a reload are no longer needed.
                    if let Some(old) = self.stale.get_mut(&key) {
                        old.paras.remove(&sub);
                        if old.paras.is_empty() {
                            self.stale.remove(&key);
                        }
                    }
                    ps.flags = flags
                        .into_iter()
                        .map(|(r, issue)| Flag {
                            range: r.start as u32..r.end as u32,
                            issue,
                            word: String::new(),
                        })
                        .collect();
                    changed = true;
                }
                Event::Suggestions { id, list } => {
                    if let Some((sid, _, slot)) = &mut self.suggest
                        && *sid == id
                    {
                        *slot = Some(list);
                        changed = true;
                    }
                }
                Event::Error(e) => self.last_error = Some(e),
            }
        }
        changed
    }

    fn send(&mut self, msg: Msg) -> bool {
        let ok = self.tx.as_ref().is_some_and(|tx| tx.send(msg).is_ok());
        if !ok {
            self.tx = None;
        }
        ok
    }

    /// Queue checks for blocks that changed and for the paragraphs the caret entered or
    /// left. Cheap when nothing changed (one pointer lookup per top-level block).
    pub fn schedule(&mut self, doc: &Document, caret: &DocPos) {
        if self.tx.is_none() {
            return;
        }
        let caret_key = (caret.story, caret.path.clone(), caret.offset);
        let old_caret = self.caret.replace(caret_key.clone());
        let mut seen: HashSet<(StoryId, usize)> = HashSet::with_capacity(self.entries.len());
        let mut stories: Vec<StoryId> = vec![StoryId::Body];
        stories.extend(
            (0..doc.headers_footers.len()).map(|i| StoryId::HeaderFooter(aw_model::HfId(i as u32))),
        );
        stories.extend(
            doc.footnotes
                .iter()
                .filter(|n| n.special.is_none())
                .map(|n| StoryId::Footnote(n.id)),
        );
        stories.extend(
            doc.endnotes
                .iter()
                .filter(|n| n.special.is_none())
                .map(|n| StoryId::Endnote(n.id)),
        );
        for story in stories {
            let Some(st) = doc.story(story) else { continue };
            for (top, block) in st.blocks.iter().enumerate() {
                let key = (story, Arc::as_ptr(block) as usize);
                seen.insert(key);
                if self.entries.contains_key(&key) {
                    continue;
                }
                let mut entry = Entry {
                    _block: block.clone(),
                    paras: HashMap::new(),
                };
                let mut paras = Vec::new();
                collect_paragraphs(block, &mut Vec::new(), &mut paras);
                for (sub, p) in paras {
                    let caret_off = caret_in(caret, story, top, &sub);
                    let generation = self.next_gen;
                    self.next_gen += 1;
                    entry.paras.insert(
                        sub.clone(),
                        ParaState {
                            flags: Vec::new(),
                            generation,
                            pending: true,
                            caret: caret_off,
                        },
                    );
                    let msg = Msg::Check {
                        key,
                        sub,
                        generation,
                        text: proof_text(
                            doc,
                            p,
                            &self.requested_lang,
                            self.options.ignore_uppercase,
                        ),
                        caret: caret_off.map(|c| c as usize),
                    };
                    if self.send(msg) {
                        self.pending += 1;
                    }
                }
                self.entries.insert(key, entry);
            }
        }
        self.entries.retain(|k, _| seen.contains(k));
        self.stale.retain(|k, _| seen.contains(k));
        // The caret moved without typing: the paragraph it was typing in is checked again
        // without skipping the word at the caret, so a word left half-typed is flagged.
        // (Moving the caret into a flagged word keeps its squiggle, as in Word.)
        if old_caret.as_ref() != Some(&caret_key)
            && let Some((story, path, _)) = &old_caret
        {
            self.recheck(doc, *story, path);
        }
    }

    fn recheck(&mut self, doc: &Document, story: StoryId, path: &BlockPath) {
        let Some((&top, rest)) = path.0.split_first() else {
            return;
        };
        let Some(block) = doc.story(story).and_then(|s| s.blocks.get(top as usize)) else {
            return;
        };
        let key = (story, Arc::as_ptr(block) as usize);
        let Some(p) = doc.paragraph(story, path) else {
            return;
        };
        let caret_off: Option<u32> = None;
        let generation = self.next_gen;
        self.next_gen += 1;
        let Some(ps) = self
            .entries
            .get_mut(&key)
            .and_then(|e| e.paras.get_mut(rest))
        else {
            return;
        };
        if ps.caret.is_none() && caret_off.is_none() && !ps.pending {
            return;
        }
        ps.generation = generation;
        ps.caret = caret_off;
        if !ps.pending {
            ps.pending = true;
        }
        let msg = Msg::Check {
            key,
            sub: rest.to_vec(),
            generation,
            text: proof_text(doc, p, &self.requested_lang, self.options.ignore_uppercase),
            caret: caret_off.map(|c| c as usize),
        };
        if self.send(msg) {
            self.pending += 1;
        }
    }

    /// Flags of one paragraph (empty when unknown or not checked yet).
    pub fn flags_for(&self, doc: &Document, story: StoryId, path: &BlockPath) -> &[Flag] {
        let Some((&top, rest)) = path.0.split_first() else {
            return &[];
        };
        let Some(block) = doc.story(story).and_then(|s| s.blocks.get(top as usize)) else {
            return &[];
        };
        let key = (story, Arc::as_ptr(block) as usize);
        let fresh = self.entries.get(&key).and_then(|e| e.paras.get(rest));
        if let Some(p) = fresh
            && (!p.pending || !p.flags.is_empty())
        {
            return &p.flags;
        }
        // Not checked again yet since a dictionary reload: the previous result.
        self.stale
            .get(&key)
            .and_then(|e| e.paras.get(rest))
            .or(fresh)
            .map_or(&[], |p| p.flags.as_slice())
    }

    /// The flag under a caret position (ends inclusive), with its word.
    pub fn flag_at(&self, doc: &Document, pos: &DocPos) -> Option<Flag> {
        let p = doc.paragraph(pos.story, &pos.path)?;
        let f = self
            .flags_for(doc, pos.story, &pos.path)
            .iter()
            .find(|f| f.range.start <= pos.offset && pos.offset <= f.range.end)?;
        let word = p
            .text
            .get(f.range.start as usize..f.range.end as usize)?
            .to_owned();
        Some(Flag { word, ..f.clone() })
    }

    /// The first flag after `from` in the body (wrapping), for Review > Spelling.
    pub fn next_flag(&self, doc: &Document, from: &DocPos) -> Option<(DocPos, DocPos)> {
        let paths = doc.body.paragraph_paths();
        let start = paths.iter().position(|p| *p == from.path).unwrap_or(0);
        let n = paths.len();
        for k in 0..=n {
            let path = &paths[(start + k) % n.max(1)];
            let flags = self.flags_for(doc, StoryId::Body, path);
            for f in flags {
                if k == 0 && from.story == StoryId::Body && f.range.start < from.offset {
                    continue;
                }
                return Some((
                    DocPos::new(StoryId::Body, path.clone(), f.range.start),
                    DocPos::new(StoryId::Body, path.clone(), f.range.end),
                ));
            }
            if n == 0 {
                break;
            }
        }
        None
    }

    /// Ask the worker for suggestions for `word` (the context menu polls `suggestions`).
    pub fn request_suggestions(&mut self, word: &str) {
        let id = self.next_suggest;
        self.next_suggest += 1;
        self.suggest = Some((id, word.to_owned(), None));
        if !self.send(Msg::Suggest {
            id,
            word: word.to_owned(),
        }) {
            self.suggest = Some((id, word.to_owned(), Some(Vec::new())));
        }
    }

    /// Suggestions for `word`: `None` while the worker is still searching.
    pub fn suggestions(&self, word: &str) -> Option<&[String]> {
        match &self.suggest {
            Some((_, w, Some(list))) if w == word => Some(list),
            _ => None,
        }
    }

    /// Wait for suggestions (tests and the QA path).
    pub fn wait_suggestions(&mut self, word: &str, timeout: Duration) -> Option<Vec<String>> {
        let t = std::time::Instant::now();
        loop {
            self.poll();
            if let Some(s) = self.suggestions(word) {
                return Some(s.to_vec());
            }
            if t.elapsed() > timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ignore All: never flag `word` again this session.
    pub fn ignore_all(&mut self, doc: &Document, word: &str) {
        self.send(Msg::IgnoreAll(word.to_owned()));
        self.forget_word(doc, word);
    }

    /// Add to Dictionary (the user's custom dictionary).
    pub fn add_to_dictionary(&mut self, doc: &Document, word: &str) {
        self.send(Msg::AddToDictionary(word.to_owned()));
        self.forget_word(doc, word);
    }

    /// Remove flags of `word` everywhere (flags store ranges; compare their text).
    fn forget_word(&mut self, doc: &Document, word: &str) {
        let lw = word.to_lowercase();
        for map in [&mut self.entries, &mut self.stale] {
            forget_in(map, doc, &lw);
        }
    }

    /// Switch the dictionary (Review > Language); everything is checked again.
    pub fn set_language(&mut self, lang: &str) {
        self.requested_lang = lang.to_owned();
        if self.tx.is_none() && self.enabled {
            let wake = self.waker.lock().ok().and_then(|w| w.clone());
            *self = Self::start(lang, self.options, true);
            if let Some(w) = wake {
                self.set_waker(w);
            }
            return;
        }
        self.loaded = None;
        self.entries.clear();
        self.pending = 0;
        self.send(Msg::SetLanguage(lang.to_owned()));
    }

    /// New proofing options; everything is checked again.
    pub fn set_options(&mut self, options: SpellOptions) {
        if options == self.options {
            return;
        }
        self.options = options;
        self.entries.clear();
        self.pending = 0;
        self.send(Msg::SetOptions(options));
    }

    /// Re-read the custom dictionary and check everything again: words added to it in
    /// another window stop being flagged here (called when the window regains focus).
    pub fn reload_custom_dictionary(&mut self) {
        if self.tx.is_none() {
            return;
        }
        self.send(Msg::ReloadCustom);
        self.custom_seen = Some((custom_dictionary_mtime(), std::time::Instant::now()));
        // Keep showing the current flags until each paragraph is checked again.
        let old = std::mem::take(&mut self.entries);
        self.stale.extend(old);
        self.pending = 0;
    }

    /// Whether the custom dictionary file changed since this window last read it (another
    /// window added a word). Looks at the file at most once a second.
    pub fn custom_dictionary_changed(&mut self) -> bool {
        if self.tx.is_none() {
            return false;
        }
        let now = std::time::Instant::now();
        match self.custom_seen {
            None => {
                self.custom_seen = Some((custom_dictionary_mtime(), now));
                false
            }
            Some((_, at)) if now.duration_since(at) < Duration::from_secs(1) => false,
            Some((mtime, _)) => {
                let current = custom_dictionary_mtime();
                self.custom_seen = Some((current, now));
                current != mtime
            }
        }
    }

    /// Block until no check is outstanding (tests).
    pub fn wait_idle(&mut self, timeout: Duration) {
        let t = std::time::Instant::now();
        loop {
            self.poll();
            if (self.pending == 0 && (self.loaded.is_some() || self.load_failed))
                || self.tx.is_none()
                || t.elapsed() > timeout
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The caret offset when the caret is in this paragraph.
fn caret_in(caret: &DocPos, story: StoryId, top: usize, sub: &[u32]) -> Option<u32> {
    (caret.story == story
        && caret.path.0.first().copied() == Some(top as u32)
        && caret.path.0.get(1..) == Some(sub))
    .then_some(caret.offset)
}

fn collect_paragraphs<'a>(
    block: &'a Block,
    sub: &mut Vec<u32>,
    out: &mut Vec<(SubPath, &'a Paragraph)>,
) {
    match block {
        Block::Paragraph(p) => out.push((sub.clone(), p)),
        Block::Table(t) => {
            for (r, row) in t.rows.iter().enumerate() {
                for (c, cell) in row.cells.iter().enumerate() {
                    for (b, inner) in cell.blocks.iter().enumerate() {
                        sub.extend([r as u32, c as u32, b as u32]);
                        collect_paragraphs(inner, sub, out);
                        sub.truncate(sub.len() - 3);
                    }
                }
            }
        }
        Block::Opaque(_) => {}
    }
}

fn paragraph_in<'a>(block: &'a Block, sub: &[u32]) -> Option<&'a Paragraph> {
    if sub.is_empty() {
        return block.as_paragraph();
    }
    let (&[r, c, b], rest) = sub.split_first_chunk::<3>()?;
    let t = block.as_table()?;
    let inner = t
        .rows
        .get(r as usize)?
        .cells
        .get(c as usize)?
        .blocks
        .get(b as usize)?;
    paragraph_in(inner, rest)
}

/// Primary language subtag of a BCP 47 tag or Hunspell stem ("en" for "en-US" / "en_GB").
fn primary_language(tag: &str) -> String {
    tag.trim()
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The paragraph text with spans that must not be proofed blanked byte for byte, so
/// offsets stay those of `Paragraph::text`: `noProof`, hidden text and deleted revisions;
/// text marked as another language than `lang`, the proofing language (Word checks it
/// with that language's dictionary, or not at all when its proofing tools are missing:
/// "ce" in a French run is no English misspelling); and, with `ignore_uppercase`, text
/// formatted as All Caps (Word treats it as upper-case words). Formatting is resolved
/// through the styles, so a heading style's caps or language counts.
pub fn proof_text(doc: &Document, p: &Paragraph, lang: &str, ignore_uppercase: bool) -> String {
    let mut bytes = p.text.as_bytes().to_vec();
    let lang = primary_language(lang);
    let style = p.props.style.as_deref();
    for (r, span) in p.spans_with_ranges() {
        let rr = doc.resolve_run(style, &span.props, None);
        let other_language = rr.lang.as_deref().is_some_and(|l| {
            let l = primary_language(l);
            !l.is_empty() && l != "x" && !lang.is_empty() && l != lang
        });
        let skip = rr.no_proof
            || rr.hidden
            || other_language
            || (ignore_uppercase && rr.caps && !rr.small_caps)
            || span
                .rev
                .as_ref()
                .is_some_and(|rv| rv.kind == RevisionKind::Delete);
        if skip {
            let (s, e) = (r.start as usize, (r.end as usize).min(bytes.len()));
            for b in bytes.get_mut(s..e).into_iter().flatten() {
                *b = b' ';
            }
        }
    }
    // Blanking whole spans keeps UTF-8 valid (spans end on char boundaries).
    String::from_utf8(bytes).unwrap_or_else(|_| p.text.clone())
}

/// When the custom dictionary ("Add to Dictionary") file was last written.
fn custom_dictionary_mtime() -> Option<std::time::SystemTime> {
    aw_spell::default_custom_dictionary_path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
}

/// Remove the flags of `lw` (lower case) from `map`.
fn forget_in(map: &mut HashMap<(StoryId, usize), Entry>, doc: &Document, lw: &str) {
    let keys: Vec<(StoryId, usize)> = map.keys().copied().collect();
    for key in keys {
        let Some(story) = doc.story(key.0) else {
            continue;
        };
        let Some(block) = story
            .blocks
            .iter()
            .find(|b| Arc::as_ptr(b) as usize == key.1)
            .cloned()
        else {
            continue;
        };
        let Some(entry) = map.get_mut(&key) else {
            continue;
        };
        for (sub, ps) in entry.paras.iter_mut() {
            let Some(p) = paragraph_in(&block, sub) else {
                continue;
            };
            ps.flags.retain(|f| {
                p.text
                    .get(f.range.start as usize..f.range.end as usize)
                    .is_none_or(|t| t.to_lowercase() != lw)
            });
        }
    }
}

fn worker(
    lang: String,
    options: SpellOptions,
    jobs: Receiver<Msg>,
    events: Sender<Event>,
    waker: Waker,
) {
    let wake = || {
        if let Ok(w) = waker.lock()
            && let Some(f) = w.as_ref()
        {
            f();
        }
    };
    let load = |lang: &str, options: SpellOptions| -> Option<Speller> {
        let tag = lang.replace('_', "-");
        let mut sp = Speller::load(&tag)?;
        sp.set_options(options);
        Some(sp)
    };
    let mut options = options;
    let mut speller = load(&lang, options);
    let _ = events.send(Event::Loaded(speller.as_ref().map(|s| s.lang().to_owned())));
    wake();
    while let Ok(msg) = jobs.recv() {
        match msg {
            Msg::Check {
                key,
                sub,
                generation,
                text,
                caret,
            } => {
                let flags = speller
                    .as_ref()
                    .map(|sp| {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            sp.check_text(&text, caret)
                        }))
                        .unwrap_or_default()
                    })
                    .unwrap_or_default();
                if events
                    .send(Event::Checked {
                        key,
                        sub,
                        generation,
                        flags,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Msg::Suggest { id, word } => {
                let list = speller
                    .as_ref()
                    .map(|sp| sp.suggest_with_timeout(&word, MAX_SUGGESTIONS, SUGGEST_TIMEOUT))
                    .unwrap_or_default();
                let _ = events.send(Event::Suggestions { id, list });
            }
            Msg::IgnoreAll(w) => {
                if let Some(sp) = speller.as_mut() {
                    sp.ignore_all(&w);
                }
            }
            Msg::AddToDictionary(w) => {
                if let Some(sp) = speller.as_mut()
                    && let Err(e) = sp.add_to_dictionary(&w)
                {
                    let _ = events.send(Event::Error(format!(
                        "\"{w}\" could not be added to the dictionary: {e}"
                    )));
                }
            }
            Msg::SetLanguage(l) => {
                speller = load(&l, options);
                let _ = events.send(Event::Loaded(speller.as_ref().map(|s| s.lang().to_owned())));
            }
            Msg::SetOptions(o) => {
                options = o;
                if let Some(sp) = speller.as_mut() {
                    sp.set_options(o);
                }
            }
            Msg::ReloadCustom => {
                if let Some(sp) = speller.as_mut()
                    && let Err(e) = sp.reload_custom_dictionary()
                {
                    log::warn!("could not reload the custom dictionary: {e}");
                }
            }
        }
        wake();
    }
}

/// Fill in each flag's word (the worker sends ranges only).
pub fn with_words(p: &Paragraph, flags: &[Flag]) -> Vec<Flag> {
    flags
        .iter()
        .map(|f| Flag {
            word: p
                .text
                .get(f.range.start as usize..f.range.end as usize)
                .unwrap_or("")
                .to_owned(),
            ..f.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::doc_with_paragraphs;
    use aw_model::{RunProps, Span};

    fn have_english() -> bool {
        Speller::load("en-US").is_some()
    }

    #[test]
    fn proof_text_blanks_no_proof_spans() {
        let mut p = Paragraph::with_text(Default::default(), "abc déf ghi", RunProps::default());
        p.spans = vec![
            Span::new(4, RunProps::default()),
            Span::new(
                5,
                RunProps {
                    no_proof: Some(true),
                    ..RunProps::default()
                },
            ),
            Span::new(3, RunProps::default()),
        ];
        let t = proof_text(&doc_with_paragraphs(&[""]), &p, "en-US", true);
        assert_eq!(t.len(), p.text.len());
        assert_eq!(t, "abc      ghi");
    }

    #[test]
    fn proof_text_skips_other_languages_and_all_caps() {
        let run = |lang: Option<&str>, caps: Option<bool>, small: Option<bool>| RunProps {
            lang: lang.map(str::to_owned),
            caps,
            small_caps: small,
            ..RunProps::default()
        };
        let mut p = Paragraph::with_text(
            Default::default(),
            "one ce two tre for",
            RunProps::default(),
        );
        p.spans = vec![
            Span::new(4, run(Some("en-GB"), None, None)),
            Span::new(3, run(Some("fr-FR"), None, None)),
            Span::new(4, run(None, Some(true), None)),
            Span::new(4, run(None, Some(true), Some(true))),
            Span::new(3, run(Some("x-none"), None, None)),
        ];
        p.normalize();
        let doc = doc_with_paragraphs(&[""]);
        // English proofing: the French run and the All Caps run are not checked; another
        // English variant, small caps and "x-none" are.
        assert_eq!(
            proof_text(&doc, &p, "en_US", true),
            "one    ".to_owned() + "    tre for"
        );
        // Upper-case words are checked when the option is off.
        assert_eq!(proof_text(&doc, &p, "en-US", false), "one    two tre for");
        // French proofing checks the French run and skips the English ones (the runs
        // without a language of their own are English through the document defaults).
        assert_eq!(proof_text(&doc, &p, "fr-FR", false), "    ce         for");

        // Caps and language set by the paragraph style count too.
        let mut doc = doc_with_paragraphs(&["heading words"]);
        let id = aw_model::testing::apply_style(&mut doc, 0, "Heading 1");
        Arc::make_mut(&mut doc.styles)
            .get_mut(&id)
            .expect("style")
            .run
            .caps = Some(true);
        let p = doc.paragraph(StoryId::Body, &BlockPath::top(0)).unwrap();
        assert_eq!(proof_text(&doc, p, "en-US", true).trim(), "");
        assert_eq!(proof_text(&doc, p, "en-US", false), "heading words");
    }

    #[test]
    fn misspellings_are_flagged_and_the_caret_word_is_skipped() {
        if !have_english() {
            eprintln!("skipped: no en-US dictionary installed");
            return;
        }
        let doc = doc_with_paragraphs(&["This is a sentense with a mistake.", "Fine text."]);
        let mut pr = Proofing::start("en_US", SpellOptions::default(), true);
        // Caret at the end of the second paragraph: the first is checked fully.
        let caret = DocPos::body(1, 10);
        pr.schedule(&doc, &caret);
        pr.wait_idle(Duration::from_secs(20));
        assert_eq!(pr.state(), State::Errors);
        let flags = pr.flags_for(&doc, StoryId::Body, &BlockPath::top(0));
        assert_eq!(flags.len(), 1);
        let p = doc.paragraph(StoryId::Body, &BlockPath::top(0)).unwrap();
        assert_eq!(with_words(p, flags)[0].word, "sentense");
        let flag = pr
            .flag_at(&doc, &DocPos::body(0, 12))
            .expect("flag at caret");
        assert_eq!(flag.word, "sentense");
        assert!(pr.flag_at(&doc, &DocPos::body(0, 2)).is_none());
        assert_eq!(
            pr.next_flag(&doc, &DocPos::body(0, 0)),
            Some((DocPos::body(0, 10), DocPos::body(0, 18)))
        );
        // Suggestions arrive from the worker.
        pr.request_suggestions("sentense");
        let s = pr
            .wait_suggestions("sentense", Duration::from_secs(5))
            .expect("suggestions");
        assert!(s.iter().any(|w| w == "sentence"), "{s:?}");
        // Ignore All removes the flag.
        pr.ignore_all(&doc, "sentense");
        assert!(
            pr.flags_for(&doc, StoryId::Body, &BlockPath::top(0))
                .is_empty()
        );
        // A word typed at the caret is not flagged until the caret leaves it.
        let doc2 = doc_with_paragraphs(&["Typing wrogn"]);
        let mut pr = Proofing::start("en_US", SpellOptions::default(), true);
        pr.schedule(&doc2, &DocPos::body(0, 12));
        pr.wait_idle(Duration::from_secs(20));
        assert!(
            pr.flags_for(&doc2, StoryId::Body, &BlockPath::top(0))
                .is_empty()
        );
        pr.schedule(&doc2, &DocPos::body(0, 0));
        pr.wait_idle(Duration::from_secs(20));
        assert_eq!(
            pr.flags_for(&doc2, StoryId::Body, &BlockPath::top(0)).len(),
            1
        );
    }

    #[test]
    fn flags_stay_until_rechecked_after_a_dictionary_reload() {
        if !have_english() {
            eprintln!("skipped: no en-US dictionary installed");
            return;
        }
        let doc = doc_with_paragraphs(&["A quixblorf here.", "Fine text."]);
        let mut pr = Proofing::start("en_US", SpellOptions::default(), true);
        let caret = DocPos::body(1, 10);
        pr.schedule(&doc, &caret);
        pr.wait_idle(Duration::from_secs(20));
        assert!(pr.flag_at(&doc, &DocPos::body(0, 4)).is_some());
        // Back in this window: the custom dictionary is read again and everything is
        // re-checked, but the squiggle (and the right-click menu's word) stay meanwhile.
        pr.reload_custom_dictionary();
        pr.schedule(&doc, &caret);
        let flag = pr
            .flag_at(&doc, &DocPos::body(0, 4))
            .expect("still flagged");
        assert_eq!(flag.word, "quixblorf");
        pr.wait_idle(Duration::from_secs(20));
        assert!(pr.stale.is_empty(), "the old flags go once checked again");
        assert!(pr.flag_at(&doc, &DocPos::body(0, 4)).is_some());
        // Add to Dictionary also clears a word that is only flagged from before.
        pr.reload_custom_dictionary();
        pr.schedule(&doc, &caret);
        pr.forget_word(&doc, "quixblorf");
        assert!(pr.flag_at(&doc, &DocPos::body(0, 4)).is_none());
    }

    #[test]
    fn disabled_proofing_is_off() {
        let mut pr = Proofing::disabled();
        let doc = doc_with_paragraphs(&["x"]);
        pr.schedule(&doc, &DocPos::body(0, 0));
        assert_eq!(pr.state(), State::Off);
        assert!(
            pr.flags_for(&doc, StoryId::Body, &BlockPath::top(0))
                .is_empty()
        );
        assert!(pr.next_flag(&doc, &DocPos::body(0, 0)).is_none());
        pr.request_suggestions("x");
        assert_eq!(pr.suggestions("x"), Some(&[][..]));
    }
}
