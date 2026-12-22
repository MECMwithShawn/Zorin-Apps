//! Word's KeyTips: after a lone Alt (or an Alt+letter chord) every key is a KeyTip and
//! none types. The tabs' KeyTips come first (F File, H Home, N Insert ... JT Table
//! Design), then the picked tab's controls' (Alt, N, T is Insert > Table; Alt, H, F, F
//! the Font box). Letters are collected until they name one KeyTip; a key that names
//! none is ignored, Esc goes back a level, and picking a control runs it, opens its
//! drop-down or puts the keyboard in its box. [`crate::keymap::KeyTips`] follows the
//! keys; this keeps the level and paints the badges.

use eframe::egui::{self, Align2, Id, LayerId, Order, Pos2, Rect, Ui, pos2, vec2};

use crate::command::{AppCommand, BackstagePage};
use crate::fonts;
use crate::host::{ContextFlags, RibbonState};
use crate::keymap::KeyTipKey;
use crate::theme::Tokens;
use crate::ui_kit::text_width;

use super::model::{Control, ControlKind, GalleryKind, Item, TabId};
use super::{FocusTarget, RibbonUi, command_enabled, control_visible};

/// Where the KeyTips are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    /// The tabs' KeyTips (after a lone Alt).
    Tabs,
    /// The KeyTips of one tab's controls (and of its collapsed groups).
    Controls(TabId),
    /// A collapsed group of that tab, dropped down by its KeyTip: its controls' KeyTips.
    Group(TabId, &'static str),
}

/// What a KeyTip picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    File,
    Search,
    Tab(TabId),
    /// A control, by id.
    Control(&'static str),
    /// A group's dialog launcher, by group id.
    Launcher(&'static str),
    Gallery(GalleryKind),
    /// A group collapsed to one button (a narrow window), by group id: drops it down.
    Group(&'static str),
    /// The Quick Access Toolbar's n-th button (1, 2, 3 ... with the tabs').
    Qat(usize),
}

/// A KeyTip badge (Word's small letter box) centred on `at`.
pub(super) fn paint_badge(painter: &egui::Painter, ui: &Ui, at: Pos2, tip: &str, t: &Tokens) {
    let font = fonts::semibold(11.0);
    let w = text_width(ui, tip, font.clone()).max(8.0) + 8.0;
    let badge = Rect::from_center_size(at, vec2(w, 16.0));
    painter.rect_filled(badge, 3.0, t.text);
    painter.text(badge.center(), Align2::CENTER_CENTER, tip, font, t.window);
}

/// Word's KeyTip for a control (by id). Every control but captions and the cell
/// alignment grid has one, unique on its tab, and none is the start of another.
pub(super) fn control_tip(id: &str) -> Option<&'static str> {
    Some(match id {
        // Home
        "home.undo.undo" => "AZ",
        "home.undo.redo" => "AY",
        "home.clipboard.paste" => "V",
        "home.clipboard.cut" => "X",
        "home.clipboard.copy" => "C",
        "home.clipboard.painter" => "FP",
        "home.font.name" => "FF",
        "home.font.size" => "FS",
        "home.font.grow" => "FG",
        "home.font.shrink" => "FK",
        "home.font.case" => "7",
        "home.font.clear" => "E",
        "home.font.bold" => "1",
        "home.font.italic" => "2",
        "home.font.underline" => "3",
        "home.font.strike" => "4",
        "home.font.subscript" => "5",
        "home.font.superscript" => "6",
        "home.font.effects" => "FT",
        "home.font.highlight" => "I",
        "home.font.color" => "FC",
        "home.paragraph.bullets" => "U",
        "home.paragraph.numbering" => "N",
        "home.paragraph.multilevel" => "M",
        "home.paragraph.outdent" => "AO",
        "home.paragraph.indent" => "AI",
        "home.paragraph.sort" => "SO",
        "home.paragraph.marks" => "8",
        "home.paragraph.left" => "AL",
        "home.paragraph.center" => "AC",
        "home.paragraph.right" => "AR",
        "home.paragraph.justify" => "AJ",
        "home.paragraph.spacing" => "K",
        "home.paragraph.shading" => "H",
        "home.paragraph.borders" => "B",
        "home.editing.find" => "FD",
        "home.editing.replace" => "R",
        "home.editing.select" => "SL",
        "home.editor.editor" => "G",
        // Insert
        "insert.pages.blank" => "NP",
        "insert.pages.break" => "B",
        "insert.tables.table" => "T",
        "insert.illustrations.pictures" => "P",
        "insert.links.link" => "I",
        "insert.links.bookmark" => "K",
        "insert.comments.comment" => "L",
        "insert.hf.header" => "H",
        "insert.hf.footer" => "O",
        "insert.hf.pagenumber" => "NU",
        "insert.text.textbox" => "X",
        "insert.text.datetime" => "D",
        "insert.symbols.symbol" => "U",
        // Layout
        "layout.setup.margins" => "M",
        "layout.setup.orientation" => "O",
        "layout.setup.size" => "SZ",
        "layout.setup.columns" => "J",
        "layout.setup.breaks" => "B",
        "layout.paragraph.left" => "IL",
        "layout.paragraph.right" => "IR",
        "layout.paragraph.before" => "SB",
        "layout.paragraph.after" => "SA",
        // References
        "references.toc.toc" => "T",
        "references.toc.update" => "U",
        "references.footnotes.insert" => "F",
        "references.footnotes.endnote" => "E",
        "references.footnotes.next" => "O",
        "references.footnotes.show" => "H",
        // Review
        "review.proofing.spelling" => "S",
        "review.proofing.thesaurus" => "E",
        "review.proofing.wordcount" => "W",
        "review.language.language" => "U",
        "review.comments.new" => "C",
        "review.comments.delete" => "D",
        "review.comments.previous" => "V",
        "review.comments.next" => "N",
        "review.comments.show" => "P",
        "review.tracking.track" => "G",
        "review.tracking.display" => "TD",
        "review.changes.accept" => "A",
        "review.changes.reject" => "J",
        "review.changes.previous" => "F",
        "review.changes.next" => "H",
        // View
        "view.views.read" => "F",
        "view.views.print" => "P",
        "view.views.web" => "L",
        "view.views.outline" => "U",
        "view.views.draft" => "E",
        "view.immersive.focus" => "O",
        "view.show.ruler" => "R",
        "view.show.gridlines" => "G",
        "view.show.navigation" => "K",
        "view.zoom.zoom" => "Q",
        "view.zoom.100" => "J",
        "view.zoom.onepage" => "1",
        "view.zoom.multiple" => "M",
        "view.zoom.width" => "I",
        "view.window.new" => "N",
        // Help
        "help.help.help" => "H",
        "help.help.shortcuts" => "K",
        "help.help.feedback" => "FB",
        "help.help.about" => "A",
        // Table Design
        "tabledesign.options.header" => "A",
        "tabledesign.options.total" => "T",
        "tabledesign.options.banded" => "BR",
        "tabledesign.options.first" => "C",
        "tabledesign.options.last" => "L",
        "tabledesign.options.bandedcols" => "BC",
        "tabledesign.styles.shading" => "H",
        "tabledesign.borders.borders" => "BO",
        // Table Layout
        "tablelayout.table.select" => "K",
        "tablelayout.table.gridlines" => "G",
        "tablelayout.table.properties" => "O",
        "tablelayout.rowscols.delete" => "D",
        "tablelayout.rowscols.above" => "A",
        "tablelayout.rowscols.below" => "BE",
        "tablelayout.rowscols.left" => "L",
        "tablelayout.rowscols.right" => "R",
        "tablelayout.merge.merge" => "M",
        "tablelayout.merge.split" => "T",
        "tablelayout.cellsize.autofit" => "F",
        "tablelayout.cellsize.height" => "H",
        "tablelayout.cellsize.width" => "W",
        "tablelayout.cellsize.distrows" => "Y",
        "tablelayout.cellsize.distcols" => "Z",
        "tablelayout.data.sort" => "SO",
        "tablelayout.data.repeat" => "E",
        // Header & Footer
        "hf.hf.header" => "H",
        "hf.hf.footer" => "O",
        "hf.hf.pagenumber" => "NU",
        "hf.insert.datetime" => "D",
        "hf.insert.pictures" => "P",
        "hf.navigation.header" => "GH",
        "hf.navigation.footer" => "GF",
        "hf.navigation.previous" => "V",
        "hf.navigation.next" => "NE",
        "hf.navigation.link" => "K",
        "hf.options.first" => "A",
        "hf.options.oddeven" => "W",
        "hf.options.showtext" => "T",
        "hf.position.header" => "X",
        "hf.position.footer" => "B",
        "hf.position.tab" => "I",
        "hf.close.close" => "C",
        // Picture Format
        "picture.adjust.reset" => "Q",
        "picture.accessibility.alt" => "A",
        "picture.size.crop" => "C",
        "picture.size.height" => "H",
        "picture.size.width" => "W",
        _ => return None,
    })
}

/// The KeyTip of a group's dialog launcher (by group id): Alt, H, F, N is the Font
/// dialog, Alt, H, P, G Paragraph.
pub(super) fn launcher_tip(group_id: &str) -> Option<&'static str> {
    Some(match group_id {
        "home.clipboard" => "FO",
        "home.font" => "FN",
        "home.paragraph" => "PG",
        "home.styles" => "FY",
        "layout.setup" => "SP",
        "layout.paragraph" => "PG",
        "references.footnotes" => "Q",
        _ => return None,
    })
}

/// The KeyTip of a group collapsed to a single button in a narrow window (Word's Z...
/// KeyTips; Q... on Table Layout, where Z is Distribute Columns): it drops the group down,
/// and its controls' KeyTips then work inside it.
pub(super) fn group_tip(group_id: &str) -> Option<&'static str> {
    Some(match group_id {
        "home.undo" => "ZU",
        "home.clipboard" => "ZC",
        "home.font" => "ZF",
        "home.paragraph" => "ZP",
        "home.styles" => "ZS",
        "home.editing" => "ZE",
        "home.editor" => "ZG",
        "insert.pages" => "ZP",
        "insert.tables" => "ZT",
        "insert.illustrations" => "ZI",
        "insert.links" => "ZL",
        "insert.comments" => "ZC",
        "insert.headerfooter" => "ZH",
        "insert.text" => "ZX",
        "insert.symbols" => "ZS",
        "layout.setup" => "ZS",
        "layout.paragraph" => "ZP",
        "references.toc" => "ZT",
        "references.footnotes" => "ZF",
        "review.proofing" => "ZP",
        "review.language" => "ZL",
        "review.comments" => "ZC",
        "review.tracking" => "ZT",
        "review.changes" => "ZG",
        "view.views" => "ZV",
        "view.immersive" => "ZI",
        "view.show" => "ZS",
        "view.zoom" => "ZZ",
        "view.window" => "ZW",
        "help.help" => "ZH",
        "tabledesign.options" => "ZO",
        "tabledesign.styles" => "ZS",
        "tabledesign.borders" => "ZB",
        "tablelayout.table" => "QT",
        "tablelayout.rowscols" => "QR",
        "tablelayout.merge" => "QM",
        "tablelayout.cellsize" => "QC",
        "tablelayout.alignment" => "QA",
        "tablelayout.data" => "QD",
        "hf.hf" => "ZH",
        "hf.insert" => "ZI",
        "hf.navigation" => "ZN",
        "hf.options" => "ZO",
        "hf.position" => "ZP",
        "hf.close" => "ZC",
        "picture.adjust" => "ZA",
        "picture.accessibility" => "ZC",
        "picture.size" => "ZS",
        _ => return None,
    })
}

/// The KeyTip of a gallery: Alt, H, L opens the Styles gallery.
fn gallery_tip(kind: GalleryKind) -> Option<&'static str> {
    match kind {
        GalleryKind::Styles => Some("L"),
        // The table styles gallery has no drop-down to open yet.
        GalleryKind::TableStyles => None,
    }
}

/// Whether a control has a KeyTip (captions and the cell alignment grid have none).
fn takes_tip(control: &Control) -> bool {
    !matches!(
        control.kind,
        ControlKind::Label | ControlKind::CellAlignGrid
    )
}

impl RibbonUi {
    /// Whether the KeyTips are showing.
    pub fn key_tips_showing(&self) -> bool {
        self.key_tips.is_some()
    }

    /// Whether the KeyTips are those of a collapsed group dropped down by its KeyTip:
    /// they go on while its drop-down is open.
    pub fn key_tips_in_group(&self) -> bool {
        matches!(self.key_tips, Some(Level::Group(..)))
    }

    /// Put the KeyTips away.
    fn hide_key_tips(&mut self) {
        self.key_tips = None;
        self.key_tip_typed.clear();
    }

    /// Put the KeyTips away after a KeyTip ran a command (or a second Alt): a ribbon
    /// dropped down over the page ("Show tabs only") folds away too, and so does a
    /// collapsed group's drop-down, as in Word.
    fn finish_key_tips(&mut self) {
        self.hide_key_tips();
        self.overlay_open = false;
        self.close_group_popup = true;
    }

    /// Whether group `group_id` of tab `tab` was collapsed to one button when that tab
    /// was last laid out (a narrow window).
    pub fn group_collapsed(&self, tab: TabId, group_id: &str) -> bool {
        self.collapsed_groups.0 == tab && self.collapsed_groups.1.contains(&group_id)
    }

    /// Whether the controls of the group being painted ([`RibbonUi::badge_group`]) show
    /// their KeyTips now: at the tab's level unless the group is collapsed (its controls
    /// are hidden in its drop-down), or at that group's own level.
    fn group_badges_live(&self) -> bool {
        match self.key_tips {
            Some(Level::Controls(tab)) => {
                tab == self.active
                    && !self
                        .badge_group
                        .is_some_and(|g| self.group_collapsed(tab, g))
            }
            Some(Level::Group(tab, g)) => tab == self.active && self.badge_group == Some(g),
            _ => false,
        }
    }

    /// The KeyTip that a badge on control `id` shows now, if any (the KeyTips are at
    /// the active tab's controls, or the open collapsed group's, and the letters typed
    /// so far start it).
    pub(super) fn control_badge(&self, id: &str) -> Option<&'static str> {
        self.group_badges_live()
            .then(|| control_tip(id))
            .flatten()
            .filter(|tip| tip.starts_with(self.key_tip_typed.as_str()))
    }

    /// [`Self::control_badge`] for a group's dialog launcher.
    pub(super) fn launcher_badge(&self, group_id: &str) -> Option<&'static str> {
        self.group_badges_live()
            .then(|| launcher_tip(group_id))
            .flatten()
            .filter(|tip| tip.starts_with(self.key_tip_typed.as_str()))
    }

    /// [`Self::control_badge`] for a gallery.
    pub(super) fn gallery_badge(&self, kind: GalleryKind) -> Option<&'static str> {
        self.group_badges_live()
            .then(|| gallery_tip(kind))
            .flatten()
            .filter(|tip| tip.starts_with(self.key_tip_typed.as_str()))
    }

    /// [`Self::control_badge`] for a collapsed group's own button.
    pub(super) fn group_badge(&self, group_id: &str) -> Option<&'static str> {
        (self.key_tips == Some(Level::Controls(self.active))
            && self.group_collapsed(self.active, group_id))
        .then(|| group_tip(group_id))
        .flatten()
        .filter(|tip| tip.starts_with(self.key_tip_typed.as_str()))
    }

    /// What the Quick Access Toolbar shows, in order ([`crate::chrome::qat_commands`]):
    /// its KeyTips 1, 2, 3 ... run these.
    pub fn set_qat(&mut self, commands: Vec<AppCommand>) {
        self.qat = commands;
    }

    /// Whether the Quick Access Toolbar shows its KeyTips now (with the tabs').
    pub fn qat_badges(&self) -> bool {
        self.key_tips == Some(Level::Tabs) && self.key_tip_typed.is_empty()
    }

    /// The KeyTip the title bar's Search box shows now (Q, with the tabs'), if any.
    pub fn search_badge(&self) -> Option<&'static str> {
        self.tab_badge("Q")
    }

    /// The badge a tab (or File) with KeyTip `tip` shows now, if any.
    pub(super) fn tab_badge(&self, tip: &'static str) -> Option<&'static str> {
        (self.key_tips == Some(Level::Tabs) && tip.starts_with(self.key_tip_typed.as_str()))
            .then_some(tip)
    }

    /// Queue a control badge for [`Self::paint_key_tip_marks`]: below the middle of a
    /// large control, at the icon of a small one.
    pub(super) fn mark_key_tip(&mut self, rect: Rect, large: bool, tip: &'static str) {
        let at = if large {
            pos2(rect.center().x, rect.bottom() - 6.0)
        } else {
            pos2(rect.left() + 10.0, rect.bottom() - 3.0)
        };
        self.key_tip_marks.push((at, tip));
    }

    /// Paint the queued control badges over the ribbon.
    pub(super) fn paint_key_tip_marks(&mut self, ui: &Ui, t: &Tokens) {
        let marks = std::mem::take(&mut self.key_tip_marks);
        if marks.is_empty() {
            return;
        }
        let painter = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Foreground, Id::new("ribbon.keytips")));
        for (at, tip) in marks {
            paint_badge(&painter, ui, at, tip, t);
        }
    }

    /// The KeyTips of a level and what each picks.
    fn key_tip_targets(
        &self,
        level: Level,
        flags: ContextFlags,
        supports: &dyn Fn(&AppCommand) -> bool,
    ) -> Vec<(&'static str, Target)> {
        match level {
            Level::Tabs => {
                let mut out = vec![("F", Target::File), ("Q", Target::Search)];
                out.extend(
                    self.visible_tabs(flags)
                        .iter()
                        .map(|t| (t.key_tip, Target::Tab(t.id))),
                );
                out.extend(
                    crate::chrome::QAT_KEY_TIPS
                        .iter()
                        .take(self.qat.len())
                        .enumerate()
                        .map(|(i, tip)| (*tip, Target::Qat(i))),
                );
                out
            }
            Level::Controls(tab_id) | Level::Group(tab_id, _) => {
                let Some(tab) = self.model.tab(tab_id) else {
                    return Vec::new();
                };
                let only = match level {
                    Level::Group(_, g) => Some(g),
                    _ => None,
                };
                // Groups collapsed to one button in the tab's last layout.
                let collapsed = |id: &str| self.group_collapsed(tab_id, id);
                let mut out = Vec::new();
                for group in &tab.groups {
                    if only.is_some_and(|g| g != group.id) {
                        continue;
                    }
                    if only.is_none() && collapsed(group.id) {
                        // Its controls are hidden in its drop-down: only the group's own
                        // KeyTip is live (it drops the group down).
                        if let Some(tip) = group_tip(group.id) {
                            out.push((tip, Target::Group(group.id)));
                        }
                        continue;
                    }
                    for item in &group.items {
                        if let Item::Gallery(kind) = item
                            && let Some(tip) = gallery_tip(*kind)
                        {
                            out.push((tip, Target::Gallery(*kind)));
                        }
                        for c in item.controls() {
                            if takes_tip(c)
                                && control_visible(c, supports)
                                && let Some(tip) = control_tip(c.id)
                            {
                                out.push((tip, Target::Control(c.id)));
                            }
                        }
                    }
                    if let Some((command, _)) = &group.launcher
                        && supports(command)
                        && let Some(tip) = launcher_tip(group.id)
                    {
                        out.push((tip, Target::Launcher(group.id)));
                    }
                }
                out
            }
        }
    }

    /// One KeyTip key ([`crate::keymap::KeyTips::filter`]). Commands a pick runs go to
    /// `out`. Returns whether the KeyTips still show, or `None` for a chord that is no
    /// tab's KeyTip (the keymap may have it: Alt+Q is Search, Alt+X toggles Unicode).
    pub fn key_tip(
        &mut self,
        key: KeyTipKey,
        state: &RibbonState,
        supports: &dyn Fn(&AppCommand) -> bool,
        out: &mut Vec<AppCommand>,
    ) -> Option<bool> {
        match key {
            KeyTipKey::Alt => {
                if self.key_tips.is_some() {
                    self.finish_key_tips();
                } else {
                    self.key_tips = Some(Level::Tabs);
                    self.key_tip_typed.clear();
                }
            }
            KeyTipKey::Chord(c) => {
                let flags = state.context;
                let tips = self.key_tip_targets(Level::Tabs, flags, supports);
                if !tips.iter().any(|(tip, _)| tip.starts_with(c)) {
                    return None;
                }
                self.key_tips = Some(Level::Tabs);
                self.key_tip_typed.clear();
                self.key_tip_char(c, state, supports, out);
            }
            KeyTipKey::Tip(c) => {
                if self.key_tips.is_some() {
                    self.key_tip_char(c, state, supports, out);
                }
            }
            KeyTipKey::Back => match self.key_tips {
                _ if !self.key_tip_typed.is_empty() => self.key_tip_typed.clear(),
                Some(Level::Group(tab, _)) => {
                    // Back at the tab's controls: the group's drop-down closes.
                    self.key_tips = Some(Level::Controls(tab));
                    self.close_group_popup = true;
                }
                Some(Level::Controls(_)) => {
                    // Back at the tabs: a collapsed ribbon folds away again.
                    self.key_tips = Some(Level::Tabs);
                    self.overlay_open = false;
                }
                _ => self.hide_key_tips(),
            },
            KeyTipKey::Dismiss => self.hide_key_tips(),
        }
        Some(self.key_tips.is_some())
    }

    /// A letter or digit at the current level: narrow, pick, or (naming no KeyTip)
    /// nothing at all.
    fn key_tip_char(
        &mut self,
        c: char,
        state: &RibbonState,
        supports: &dyn Fn(&AppCommand) -> bool,
        out: &mut Vec<AppCommand>,
    ) {
        let Some(level) = self.key_tips else {
            return;
        };
        let mut typed = self.key_tip_typed.clone();
        typed.push(c);
        let tips = self.key_tip_targets(level, state.context, supports);
        if let Some((_, target)) = tips.iter().find(|(tip, _)| *tip == typed) {
            self.key_tip_typed.clear();
            self.pick_key_tip(*target, state, supports, out);
        } else if tips.iter().any(|(tip, _)| tip.starts_with(typed.as_str())) {
            self.key_tip_typed = typed;
        }
    }

    fn pick_key_tip(
        &mut self,
        target: Target,
        state: &RibbonState,
        supports: &dyn Fn(&AppCommand) -> bool,
        out: &mut Vec<AppCommand>,
    ) {
        let enabled = |c: &AppCommand| supports(c) && command_enabled(state, c);
        match target {
            Target::File => {
                out.push(AppCommand::ShowBackstage(BackstagePage::Home));
                self.finish_key_tips();
            }
            Target::Search => {
                out.push(AppCommand::FocusSearch);
                self.finish_key_tips();
            }
            Target::Qat(i) => {
                if let Some(c) = self.qat.get(i).cloned()
                    && enabled(&c)
                {
                    out.push(c);
                    self.finish_key_tips();
                }
            }
            Target::Group(group_id) => {
                // Drop the group down; its controls' KeyTips work inside it.
                self.open_popup_from_keyboard(group_id);
                self.key_tips = Some(Level::Group(self.active, group_id));
            }
            Target::Tab(id) => {
                self.active = id;
                if self.collapsed {
                    self.overlay_open = true;
                }
                self.key_tips = Some(Level::Controls(id));
            }
            Target::Launcher(group_id) => {
                let command = self
                    .model
                    .tabs
                    .iter()
                    .flat_map(|t| &t.groups)
                    .find(|g| g.id == group_id)
                    .and_then(|g| g.launcher.as_ref())
                    .map(|(c, _)| c.clone());
                if let Some(c) = command
                    && enabled(&c)
                {
                    out.push(c);
                    self.finish_key_tips();
                }
            }
            Target::Gallery(GalleryKind::Styles) => {
                if enabled(&AppCommand::ApplyStyle(String::new())) {
                    self.open_popup_from_keyboard("home.styles.more");
                    self.hide_key_tips();
                }
            }
            Target::Gallery(GalleryKind::TableStyles) => {}
            Target::Control(id) => {
                let Some(control) = self
                    .model
                    .controls()
                    .find(|(_, _, c)| c.id == id)
                    .map(|(_, _, c)| c.clone())
                else {
                    return;
                };
                let usable = control
                    .commands()
                    .iter()
                    .any(|c| supports(c) && command_enabled(state, c));
                match &control.kind {
                    ControlKind::Button(c)
                    | ControlKind::Toggle(c, _)
                    | ControlKind::Check(c, _) => {
                        if enabled(c) {
                            out.push(c.clone());
                            self.finish_key_tips();
                        }
                    }
                    // Underline and Undo run their main part; the other split buttons
                    // open their drop-down, as Word's KeyTips do.
                    ControlKind::Split { command, .. }
                        if matches!(id, "home.font.underline" | "home.undo.undo") =>
                    {
                        if enabled(command) {
                            out.push(command.clone());
                            self.finish_key_tips();
                        }
                    }
                    ControlKind::Split { .. }
                    | ControlKind::Dropdown(_)
                    | ControlKind::TableGrid(_)
                    | ControlKind::ColorSplit(_)
                    | ControlKind::BorderSplit { .. }
                    | ControlKind::MarkupCombo => {
                        if usable {
                            self.open_popup_from_keyboard(id);
                            self.group_tips_after_child = match self.key_tips {
                                Some(Level::Group(tab, g)) => Some((tab, g)),
                                _ => None,
                            };
                            self.hide_key_tips();
                        }
                    }
                    ControlKind::FontName | ControlKind::FontSize => {
                        if usable {
                            self.request_focus(if control.kind == ControlKind::FontName {
                                FocusTarget::FontName
                            } else {
                                FocusTarget::FontSize
                            });
                            self.hide_key_tips();
                        }
                    }
                    ControlKind::Spin(_) => {
                        if usable {
                            self.focus_spin = Some(id);
                            self.hide_key_tips();
                        }
                    }
                    ControlKind::Label | ControlKind::CellAlignGrid => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ribbon::model::RibbonModel;

    fn every_tab() -> Vec<TabId> {
        RibbonModel::word().tabs.iter().map(|t| t.id).collect()
    }

    #[test]
    fn every_control_has_a_key_tip_that_names_it_alone() {
        let ribbon = RibbonUi::new();
        let all = |_: &AppCommand| true;
        let flags = ContextFlags {
            table: true,
            header_footer: true,
            picture: true,
        };
        let mut missing = Vec::new();
        for (tab, group, control) in ribbon.model.controls() {
            if takes_tip(control) && control_tip(control.id).is_none() {
                missing.push(format!("{:?} {} {}", tab.id, control.id, control.label));
            }
            if group.launcher.is_some() && launcher_tip(group.id).is_none() {
                missing.push(format!("{:?} launcher {}", tab.id, group.id));
            }
        }
        missing.dedup();
        assert!(missing.is_empty(), "no KeyTip: {missing:#?}");
        let mut levels = vec![Level::Tabs];
        levels.extend(every_tab().into_iter().map(Level::Controls));
        for level in levels {
            let tips = ribbon.key_tip_targets(level, flags, &all);
            for (i, (a, _)) in tips.iter().enumerate() {
                for (b, _) in &tips[i + 1..] {
                    assert!(
                        !a.starts_with(b) && !b.starts_with(a),
                        "{level:?}: {a} and {b} can't both be KeyTips"
                    );
                }
            }
        }
    }

    #[test]
    fn key_tip_sequences_pick_tabs_then_controls_and_ignore_other_keys() {
        let mut r = RibbonUi::new();
        let all = |_: &AppCommand| true;
        let mut state = RibbonState::default();
        let mut out = Vec::new();
        let mut key = |r: &mut RibbonUi, state: &RibbonState, k: KeyTipKey| {
            r.key_tip(k, state, &all, &mut out)
        };
        // Alt, N, T: Insert > Table opens its drop-down.
        assert_eq!(key(&mut r, &state, KeyTipKey::Alt), Some(true));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('N')), Some(true));
        assert_eq!(r.active_tab(), TabId::Insert);
        assert_eq!(r.control_badge("insert.tables.table"), Some("T"));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('T')), Some(false));
        assert_eq!(r.open_popup.as_deref(), Some("insert.tables.table"));
        // Alt, H, 1: Bold. A key that is no KeyTip changes nothing.
        r.open_popup = None;
        key(&mut r, &state, KeyTipKey::Alt);
        key(&mut r, &state, KeyTipKey::Tip('H'));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('9')), Some(true));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('1')), Some(false));
        // Alt, H, F, F: the Font box; after F only the F... badges show.
        key(&mut r, &state, KeyTipKey::Alt);
        key(&mut r, &state, KeyTipKey::Tip('H'));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('F')), Some(true));
        assert_eq!(r.control_badge("home.font.bold"), None);
        assert_eq!(r.control_badge("home.font.size"), Some("FS"));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('F')), Some(false));
        assert_eq!(r.focus_request, Some(FocusTarget::FontName));
        // The Alt+H chord goes straight to Home's controls; Alt, H, F, N is the Font
        // dialog launcher.
        assert_eq!(key(&mut r, &state, KeyTipKey::Chord('H')), Some(true));
        key(&mut r, &state, KeyTipKey::Tip('F'));
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('N')), Some(false));
        // Esc goes back a level, then away.
        key(&mut r, &state, KeyTipKey::Alt);
        key(&mut r, &state, KeyTipKey::Tip('W'));
        assert_eq!(key(&mut r, &state, KeyTipKey::Back), Some(true));
        assert_eq!(r.tab_badge("N"), Some("N"));
        assert_eq!(key(&mut r, &state, KeyTipKey::Back), Some(false));
        assert!(!r.key_tips_showing());
        // A chord that is no tab's KeyTip is left to the keymap.
        assert_eq!(key(&mut r, &state, KeyTipKey::Chord('X')), None);
        // F is File, Q is Search.
        key(&mut r, &state, KeyTipKey::Alt);
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('F')), Some(false));
        key(&mut r, &state, KeyTipKey::Alt);
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('Q')), Some(false));
        // In a table: Alt, J shows only JT and JL; T picks Table Design.
        state.context.table = true;
        r.sync_context(state.context);
        key(&mut r, &state, KeyTipKey::Alt);
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('J')), Some(true));
        assert_eq!(r.tab_badge("JT"), Some("JT"));
        assert_eq!(r.tab_badge("H"), None);
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('T')), Some(true));
        assert_eq!(r.active_tab(), TabId::TableDesign);
        key(&mut r, &state, KeyTipKey::Dismiss);
        // Alt+J, L as a chord: Table Layout, then K opens Select.
        key(&mut r, &state, KeyTipKey::Chord('J'));
        key(&mut r, &state, KeyTipKey::Tip('L'));
        assert_eq!(r.active_tab(), TabId::TableLayout);
        assert_eq!(key(&mut r, &state, KeyTipKey::Tip('K')), Some(false));
        assert_eq!(r.open_popup.as_deref(), Some("tablelayout.table.select"));
        assert_eq!(
            out,
            [
                AppCommand::Bold,
                AppCommand::FontDialog,
                AppCommand::ShowBackstage(BackstagePage::Home),
                AppCommand::FocusSearch,
            ]
        );
    }

    #[test]
    fn the_quick_access_toolbar_takes_number_key_tips() {
        let mut r = RibbonUi::new();
        let all = |_: &AppCommand| true;
        let settings = crate::settings::RibbonSettings::default();
        let qat = crate::chrome::qat_commands(&settings, &all);
        assert_eq!(qat.first(), Some(&AppCommand::ToggleAutoSave));
        assert!(
            qat.contains(&AppCommand::Save) && qat.ends_with(&[AppCommand::Undo, AppCommand::Redo])
        );
        let save = qat.iter().position(|c| *c == AppCommand::Save).unwrap();
        let undo = qat.iter().position(|c| *c == AppCommand::Undo).unwrap();
        r.set_qat(qat);
        let mut state = RibbonState::default();
        let mut out = Vec::new();
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        assert!(r.qat_badges());
        let digit = |i: usize| char::from(b'1' + i as u8);
        assert_eq!(
            r.key_tip(KeyTipKey::Tip(digit(save)), &state, &all, &mut out),
            Some(false)
        );
        assert_eq!(out, [AppCommand::Save]);
        // Nothing to undo: Undo's KeyTip does nothing and the KeyTips stay.
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        assert_eq!(
            r.key_tip(KeyTipKey::Tip(digit(undo)), &state, &all, &mut out),
            Some(true)
        );
        r.key_tip(KeyTipKey::Dismiss, &state, &all, &mut out);
        state.undo_label = Some("Typing".into());
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        r.key_tip(KeyTipKey::Tip(digit(undo)), &state, &all, &mut out);
        assert_eq!(out, [AppCommand::Save, AppCommand::Undo]);
        // At a tab's controls the numbers are the controls' again (Alt, H, 1 is Bold).
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        r.key_tip(KeyTipKey::Tip('H'), &state, &all, &mut out);
        assert!(!r.qat_badges());
        r.key_tip(KeyTipKey::Tip('1'), &state, &all, &mut out);
        assert_eq!(out.last(), Some(&AppCommand::Bold));
        // Hidden: AutoSave only.
        let hidden = crate::settings::RibbonSettings {
            hide_quick_access: true,
            ..Default::default()
        };
        assert_eq!(
            crate::chrome::qat_commands(&hidden, &all),
            [AppCommand::ToggleAutoSave]
        );
    }

    #[test]
    fn a_collapsed_ribbon_drops_down_for_a_tab_and_folds_away_on_esc() {
        let mut r = RibbonUi::new();
        r.set_collapsed(true);
        let all = |_: &AppCommand| true;
        let state = RibbonState::default();
        let mut out = Vec::new();
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        r.key_tip(KeyTipKey::Tip('W'), &state, &all, &mut out);
        assert!(r.overlay_open(), "View shows over the document");
        assert_eq!(
            r.key_tip(KeyTipKey::Back, &state, &all, &mut out),
            Some(true)
        );
        assert!(!r.overlay_open(), "back at the tabs, folded away");
        assert_eq!(
            r.key_tip(KeyTipKey::Back, &state, &all, &mut out),
            Some(false)
        );
    }

    #[test]
    fn a_greyed_out_control_keeps_the_key_tips_up() {
        let mut r = RibbonUi::new();
        let all = |_: &AppCommand| true;
        let state = RibbonState {
            read_only: true,
            ..RibbonState::default()
        };
        let mut out = Vec::new();
        r.key_tip(KeyTipKey::Alt, &state, &all, &mut out);
        r.key_tip(KeyTipKey::Tip('H'), &state, &all, &mut out);
        // Viewing: Bold is greyed out, so 1 does nothing and nothing types.
        assert_eq!(
            r.key_tip(KeyTipKey::Tip('1'), &state, &all, &mut out),
            Some(true)
        );
        assert!(out.is_empty());
    }
}
