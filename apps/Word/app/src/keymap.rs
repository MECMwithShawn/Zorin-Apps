//! Word's keyboard shortcuts (research/word-features.md §4, research/GAPS.md §2.4) mapped to
//! [`AppCommand`]s.
//!
//! Matching follows what egui 0.36.2 plus the vendored egui-winit patch delivers on a US
//! layout:
//! * `Ctrl` means `Modifiers::command` (Ctrl on Linux).
//! * Shifted punctuation keeps the physical key: Ctrl+Shift+> arrives as `Key::Period`,
//!   Ctrl+Shift+Minus (subscript) as `Key::Minus`, Ctrl+Shift+8 as `Key::Num8`.
//! * Keypad keys arrive with `physical_key == None` (patch change 3), which is how
//!   Ctrl+NumMinus (en dash) is told apart from Ctrl+Minus (zoom out).
//! * Cut, Copy and Paste arrive as `Event::Cut/Copy/Paste`, followed (patch change 1) by
//!   the `Key` event with the exact modifiers; a `Key V` with no `Paste` before it means the
//!   clipboard had no text (patch change 2), so the host reads it itself (image paste).
//!
//! GNOME grabs Ctrl+Alt+F1..F12, Ctrl+Alt+T, Alt+F7 and Alt+F8, so they are never bound.

use eframe::egui::{Event, Key, Modifiers};

use crate::command::{
    AppCommand, BackstagePage, ELLIPSIS, EM_DASH, EN_DASH, FieldInsert, NB_HYPHEN, NBSP, PasteMode,
    REGISTERED, SOFT_HYPHEN, ViewMode, ZoomCommand,
};
use aw_model::Justify;

/// Exact modifier state of a chord (Ctrl = egui `command`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };
    pub const SHIFT: Mods = Mods {
        ctrl: false,
        shift: true,
        alt: false,
    };
    pub const ALT: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: true,
    };
    pub const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        alt: false,
    };
    pub const CTRL_ALT: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: true,
    };
    pub const ALT_SHIFT: Mods = Mods {
        ctrl: false,
        shift: true,
        alt: true,
    };
    pub const CTRL_ALT_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        alt: true,
    };

    /// From egui modifiers (`command` is Ctrl on Linux; macOS Cmd also counts).
    pub fn from_egui(m: Modifiers) -> Self {
        Self {
            ctrl: m.command || m.ctrl,
            shift: m.shift,
            alt: m.alt,
        }
    }
}

/// Which physical key position a binding accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyLocation {
    /// Main block or keypad.
    #[default]
    Any,
    /// Main block only (`physical_key` present).
    Main,
    /// Numeric keypad only (`physical_key == None`, from the egui-winit patch).
    Numpad,
}

/// One key combination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: Key,
    pub mods: Mods,
    pub location: KeyLocation,
}

impl Chord {
    /// A chord accepted on either key position.
    pub const fn new(mods: Mods, key: Key) -> Self {
        Self {
            key,
            mods,
            location: KeyLocation::Any,
        }
    }

    /// A main-block-only chord.
    pub const fn main(mods: Mods, key: Key) -> Self {
        Self {
            key,
            mods,
            location: KeyLocation::Main,
        }
    }

    /// A keypad-only chord.
    pub const fn numpad(mods: Mods, key: Key) -> Self {
        Self {
            key,
            mods,
            location: KeyLocation::Numpad,
        }
    }

    /// Whether a key event matches.
    pub fn matches(&self, key: Key, physical_key: Option<Key>, mods: Mods) -> bool {
        if key != self.key || mods != self.mods {
            return false;
        }
        match self.location {
            KeyLocation::Any => true,
            KeyLocation::Main => physical_key.is_some(),
            KeyLocation::Numpad => physical_key.is_none(),
        }
    }

    /// Word's notation: "Ctrl+Shift+>", "Ctrl+Alt+Num -".
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.mods.ctrl {
            parts.push("Ctrl".into());
        }
        if self.mods.alt {
            parts.push("Alt".into());
        }
        // Word prints shifted punctuation as the character itself.
        let (key_name, shift_shown) = key_label(self.key, self.mods.shift, self.location);
        if self.mods.shift && !shift_shown {
            parts.push("Shift".into());
        }
        parts.push(key_name);
        parts.join("+")
    }
}

/// `(label, shift_already_expressed)`.
fn key_label(key: Key, shift: bool, location: KeyLocation) -> (String, bool) {
    let numpad = location == KeyLocation::Numpad;
    let s = match key {
        Key::Period if shift => return (">".into(), false),
        Key::Comma if shift => return ("<".into(), false),
        Key::Minus if numpad => "Num -",
        Key::Plus if numpad => "Num +",
        Key::Minus => "Minus",
        Key::Plus | Key::Equals => "Plus",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Period => ".",
        Key::Comma => ",",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Escape => "Esc",
        Key::Delete => "Del",
        Key::Insert => "Ins",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        other => return (other.name().to_owned(), false),
    };
    (s.to_owned(), false)
}

/// Where a binding is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Also while a text box (Search, Font, dialog field) has keyboard focus.
    Global,
    /// Only while the document (or nothing in particular) has focus.
    Document,
}

/// One shortcut.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub chord: Chord,
    pub command: AppCommand,
    pub scope: Scope,
}

/// The full Word key map.
#[derive(Clone, Debug)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::word()
    }
}

/// Where keyboard input is going this frame; decides which shortcuts apply
/// ([`Keymap::translate_in`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InputFocus {
    /// A text box (Search, Font, a dialog field) has keyboard focus: only
    /// [`Scope::Global`] shortcuts fire, and clipboard events stay with the box.
    pub text_field: bool,
    /// A drop-down, menu or combo box is open: Esc is left to it so it closes (egui
    /// closes popups on an Esc key event, which the shell would otherwise consume).
    pub popup_open: bool,
    /// Backstage (File) covers the document: only [`Scope::Global`] shortcuts fire, so
    /// Ctrl+B or Ctrl+Z cannot change the hidden document; Esc leaves Backstage.
    pub backstage: bool,
    /// The text box is the Navigation pane's "Search document" box: Word's Replace
    /// (Ctrl+H) and Go To (Ctrl+G, F5) still open Find and Replace from it.
    pub search_box: bool,
}

/// A modifier key of its own (egui 0.36 sends `Key::ControlLeft` and the like before
/// the modifier change).
pub fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

/// Input whose order against a shortcut matters: typing, keys a document or a box acts
/// on (not the shortcut's own Ctrl or Alt), clipboard and IME input, and clicks.
fn acts_on_input(e: &Event) -> bool {
    match e {
        Event::Key {
            key, pressed: true, ..
        } => !is_modifier_key(*key),
        _ => matches!(
            e,
            Event::Text(_)
                | Event::Copy
                | Event::Cut
                | Event::Paste(_)
                | Event::Ime(_)
                | Event::PointerButton { pressed: true, .. }
        ),
    }
}

/// The modifier state after `events`, starting from `start`, as egui follows it: each
/// modifier change sets it, and losing the window's focus clears it.
pub fn modifiers_after(events: &[Event], start: Modifiers) -> Modifiers {
    events.iter().fold(start, |now, e| match e {
        Event::ModifiersChanged(m) => *m,
        Event::WindowFocused(false) => Modifiers::default(),
        _ => now,
    })
}

/// Take out the text an Alt chord brings along (Alt+A, Alt+Shift+F, Alt+H): in Word
/// Alt+letter is a KeyTip or an access key and never types. `start` is the modifier
/// state before the first event. Only Alt counts: AltGr (ISO_Level3_Shift) is not Alt
/// for winit, so the characters it types on layouts that need it (`@` with AltGr+Q on a
/// German keyboard) are kept, and egui-winit already drops the text of Ctrl chords.
pub fn drop_alt_chord_text(events: &mut Vec<Event>, start: Modifiers) {
    let mut mods = start;
    events.retain(|e| {
        let alt_chord = mods.alt && !(mods.ctrl || mods.command || mods.mac_cmd);
        match e {
            Event::Text(_) => return !alt_chord,
            Event::ModifiersChanged(m) | Event::Key { modifiers: m, .. } => mods = *m,
            _ => {}
        }
        true
    });
}

/// The KeyTip letter of a key (A to Z, upper case).
pub fn key_tip_letter(key: Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

/// The character a key gives in a KeyTip sequence: A to Z (upper case) or 0 to 9 (Alt,
/// H, 1 is Bold).
pub fn key_tip_char(key: Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

/// What a key means to Word's KeyTips; [`KeyTips::filter`] hands each one to the ribbon,
/// which keeps the level (tabs, or one tab's controls) and the letters typed so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTipKey {
    /// Alt pressed and released on its own: show the tabs' KeyTips, or put them away.
    Alt,
    /// Alt+letter as a chord while the document has the keyboard: that tab KeyTip (Alt+H
    /// shows Home with its controls' KeyTips, Alt+J then T is Table Design).
    Chord(char),
    /// A letter or digit while the KeyTips show.
    Tip(char),
    /// Esc while they show: back one level.
    Back,
    /// Another key or a click while they show, or the keyboard went elsewhere: put them
    /// away.
    Dismiss,
}

/// Word's KeyTips. Alt pressed and released with nothing in between (no other key, no
/// click, no Ctrl or Shift held with it), or F10, shows the tabs' KeyTips; from then on
/// every key is a KeyTip and none types: Alt, N, T is Insert > Table, Alt, H, F, F the
/// Font box, and a key that is no KeyTip does nothing. Esc goes back a level; a click,
/// Alt (or F10) again or Ctrl+key puts them away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyTips {
    /// The Alt key went down (its own key press) and is not up yet.
    alt_down: bool,
    /// The modifier state showed Alt while it was down (AltGr, ISO_Level3_Shift, never
    /// does, so it shows no KeyTips and keeps typing its characters).
    alt_seen: bool,
    /// Nothing came while Alt was down: no other key or click, and no Ctrl or Shift was
    /// held with it (releasing Ctrl first out of Ctrl+Alt+1 is still no lone Alt).
    clean: bool,
    /// The KeyTips are showing: the next key is one.
    pub showing: bool,
}

impl KeyTips {
    /// Follow one frame's events (before egui sees them). `allowed`: the document (or
    /// nothing) has the keyboard, so KeyTips may show. `tips` gets each KeyTip key and
    /// says whether the KeyTips show after it; for a [`KeyTipKey::Chord`] `None` leaves
    /// the chord to the keymap (Alt+Q is Search). Takes out the keys the KeyTips use,
    /// with their text.
    pub fn filter(
        &mut self,
        events: &mut Vec<Event>,
        allowed: bool,
        tips: &mut dyn FnMut(KeyTipKey) -> Option<bool>,
    ) {
        if !allowed && self.showing {
            self.showing = tips(KeyTipKey::Dismiss).unwrap_or(false);
        }
        let mut drop_text = false;
        events.retain(|e| {
            let took_key = std::mem::take(&mut drop_text);
            match e {
                Event::ModifiersChanged(m) if self.alt_down => {
                    if m.ctrl || m.shift || m.command || m.mac_cmd {
                        // Ctrl or Shift joined in: a chord, not a lone Alt.
                        self.clean = false;
                    }
                    if m.alt {
                        self.alt_seen = true;
                    } else {
                        let others = m.any();
                        self.alt_released(allowed, others, tips);
                    }
                }
                Event::Key {
                    key,
                    pressed,
                    modifiers: m,
                    ..
                } if is_modifier_key(*key) => {
                    let alt_key = matches!(key, Key::AltLeft | Key::AltRight);
                    let others = m.ctrl || m.shift || m.command || m.mac_cmd;
                    if alt_key && *pressed && !self.alt_down {
                        // Its own press (a window that gets the keyboard while Alt is
                        // held sees none), with nothing else held.
                        self.alt_down = true;
                        self.alt_seen = m.alt;
                        self.clean = !others;
                    } else if alt_key && !*pressed && self.alt_down {
                        self.alt_released(allowed, others, tips);
                    } else if *pressed && !alt_key && self.alt_down {
                        self.clean = false;
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if self.alt_down {
                        self.clean = false;
                    }
                    let m = Mods::from_egui(*modifiers);
                    // F10 is Word's other way to the KeyTips: it shows them as a lone
                    // Alt does (or puts them away), and is never a key of its own here.
                    if *key == Key::F10
                        && m == Mods::NONE
                        && !self.alt_down
                        && (allowed || self.showing)
                    {
                        self.showing = tips(KeyTipKey::Alt).unwrap_or(false);
                        drop_text = true;
                        return false;
                    }
                    if self.showing {
                        let k = if *key == Key::Escape {
                            KeyTipKey::Back
                        } else if !m.ctrl
                            && let Some(c) = key_tip_char(*key)
                        {
                            KeyTipKey::Tip(c)
                        } else {
                            KeyTipKey::Dismiss
                        };
                        self.showing = tips(k).unwrap_or(false);
                        if m.ctrl {
                            // Ctrl+B and the like still run.
                            return true;
                        }
                        drop_text = true;
                        return false;
                    }
                    if allowed
                        && m == Mods::ALT
                        && let Some(c) = key_tip_letter(*key)
                        && let Some(showing) = tips(KeyTipKey::Chord(c))
                    {
                        self.showing = showing;
                        drop_text = true;
                        return false;
                    }
                }
                Event::Text(_) if took_key || self.showing => return false,
                Event::PointerButton { pressed: true, .. } => {
                    self.clean = false;
                    if self.showing {
                        self.showing = tips(KeyTipKey::Dismiss).unwrap_or(false);
                    }
                }
                Event::WindowFocused(false) => {
                    if self.showing {
                        tips(KeyTipKey::Dismiss);
                    }
                    *self = Self::default();
                }
                // Alt+Tab back to the window: the Alt that was down is no lone Alt
                // (the window manager may never have reported the focus going away).
                Event::WindowFocused(true) => {
                    self.alt_down = false;
                    self.clean = false;
                }
                _ => {}
            }
            true
        });
    }

    /// Alt came up: a lone Alt shows the KeyTips, or puts them away when they show.
    fn alt_released(
        &mut self,
        allowed: bool,
        others: bool,
        tips: &mut dyn FnMut(KeyTipKey) -> Option<bool>,
    ) {
        self.alt_down = false;
        if self.clean && self.alt_seen && !others && allowed {
            self.showing = tips(KeyTipKey::Alt).unwrap_or(false);
        }
    }
}

/// A command produced from input events, with the indices of the events it consumed (so
/// the shell can remove them before widgets and the canvas see them).
#[derive(Clone, Debug, PartialEq)]
pub struct Translated {
    pub command: AppCommand,
    pub consumed: Vec<usize>,
}

impl Keymap {
    /// Word's bindings (word-features §4, with GAPS §2.4 corrections).
    pub fn word() -> Self {
        use AppCommand as C;
        use Key as K;
        let mut b: Vec<Binding> = Vec::with_capacity(160);
        let mut global = |chord: Chord, command: AppCommand| {
            b.push(Binding {
                chord,
                command,
                scope: Scope::Global,
            })
        };
        // File and application (work from any focus, as in Word).
        global(Chord::new(Mods::CTRL, K::N), C::NewDocument);
        global(
            Chord::new(Mods::CTRL, K::O),
            C::ShowBackstage(BackstagePage::Open),
        );
        global(Chord::new(Mods::CTRL, K::F12), C::OpenFileDialog);
        global(Chord::new(Mods::CTRL, K::S), C::Save);
        global(Chord::new(Mods::SHIFT, K::F12), C::Save);
        global(Chord::new(Mods::NONE, K::F12), C::SaveAs);
        global(Chord::new(Mods::CTRL, K::W), C::CloseDocument);
        global(Chord::new(Mods::CTRL, K::F4), C::CloseDocument);
        global(Chord::new(Mods::CTRL, K::P), C::Print);
        global(Chord::new(Mods::CTRL, K::F2), C::Print);
        global(Chord::new(Mods::CTRL_SHIFT, K::F12), C::Print);
        global(Chord::new(Mods::CTRL_ALT, K::I), C::Print);
        global(Chord::new(Mods::NONE, K::F1), C::Help);
        global(Chord::new(Mods::CTRL, K::F1), C::ToggleRibbon);
        global(Chord::new(Mods::ALT, K::Q), C::FocusSearch);

        let mut doc = |chord: Chord, command: AppCommand| {
            b.push(Binding {
                chord,
                command,
                scope: Scope::Document,
            })
        };
        doc(Chord::new(Mods::NONE, K::Escape), C::Escape);
        doc(Chord::new(Mods::SHIFT, K::F10), C::ContextMenu);
        doc(
            Chord::new(Mods::NONE, K::F6),
            C::CycleFocus { reverse: false },
        );
        doc(
            Chord::new(Mods::SHIFT, K::F6),
            C::CycleFocus { reverse: true },
        );

        // Navigation and selection commands (caret movement itself is the canvas's job).
        doc(Chord::new(Mods::CTRL, K::A), C::SelectAll);
        doc(Chord::new(Mods::CTRL, K::F), C::Find);
        doc(Chord::new(Mods::CTRL, K::H), C::Replace);
        doc(Chord::new(Mods::CTRL, K::G), C::GoTo);
        doc(Chord::new(Mods::CTRL_SHIFT, K::G), C::WordCount);
        doc(Chord::new(Mods::NONE, K::F5), C::GoTo);
        doc(Chord::new(Mods::SHIFT, K::F4), C::FindNext);
        doc(Chord::new(Mods::SHIFT, K::F5), C::GoBack);

        // Editing.
        doc(Chord::new(Mods::CTRL, K::Z), C::Undo);
        doc(Chord::new(Mods::CTRL, K::Y), C::Redo);
        doc(Chord::new(Mods::NONE, K::F4), C::Repeat);
        doc(Chord::new(Mods::SHIFT, K::Delete), C::Cut);
        doc(Chord::new(Mods::CTRL, K::Insert), C::Copy);
        doc(
            Chord::new(Mods::SHIFT, K::Insert),
            C::Paste {
                mode: PasteMode::KeepSource,
                text: None,
            },
        );
        doc(Chord::new(Mods::CTRL, K::K), C::InsertLink);
        doc(Chord::new(Mods::CTRL_ALT, K::M), C::NewComment);
        doc(Chord::new(Mods::CTRL_SHIFT, K::E), C::TrackChanges);
        doc(Chord::new(Mods::CTRL_ALT, K::F), C::InsertFootnote);
        doc(Chord::new(Mods::CTRL_ALT, K::D), C::InsertEndnote);
        doc(Chord::new(Mods::SHIFT, K::F7), C::Thesaurus);
        doc(Chord::new(Mods::NONE, K::F7), C::Spelling);
        doc(
            Chord::new(Mods::CTRL, K::F9),
            C::InsertField(FieldInsert::Empty),
        );
        doc(Chord::new(Mods::NONE, K::F9), C::UpdateFields);
        doc(Chord::new(Mods::SHIFT, K::F9), C::ToggleFieldCodes);
        doc(Chord::new(Mods::ALT, K::F9), C::ToggleAllFieldCodes);
        doc(
            Chord::new(Mods::ALT_SHIFT, K::D),
            C::InsertField(FieldInsert::Date),
        );
        doc(
            Chord::new(Mods::ALT_SHIFT, K::T),
            C::InsertField(FieldInsert::Time),
        );
        doc(
            Chord::new(Mods::ALT_SHIFT, K::P),
            C::InsertField(FieldInsert::Page),
        );
        doc(Chord::new(Mods::ALT, K::X), C::ToggleUnicode);

        // Character formatting.
        doc(Chord::new(Mods::CTRL, K::B), C::Bold);
        doc(Chord::new(Mods::CTRL, K::I), C::Italic);
        doc(Chord::new(Mods::CTRL, K::U), C::Underline);
        doc(Chord::new(Mods::CTRL_SHIFT, K::W), C::WordUnderline);
        doc(Chord::new(Mods::CTRL_SHIFT, K::D), C::DoubleUnderline);
        doc(Chord::new(Mods::CTRL_SHIFT, K::K), C::SmallCaps);
        doc(Chord::new(Mods::CTRL_SHIFT, K::A), C::AllCaps);
        doc(Chord::new(Mods::CTRL_SHIFT, K::H), C::Hidden);
        doc(Chord::main(Mods::CTRL_SHIFT, K::Minus), C::Subscript);
        doc(Chord::new(Mods::CTRL_SHIFT, K::Plus), C::Superscript);
        doc(Chord::new(Mods::CTRL_SHIFT, K::Equals), C::Superscript);
        doc(Chord::new(Mods::CTRL_SHIFT, K::Period), C::GrowFont);
        doc(Chord::new(Mods::CTRL_SHIFT, K::Comma), C::ShrinkFont);
        doc(Chord::new(Mods::CTRL, K::CloseBracket), C::GrowFontOnePoint);
        doc(
            Chord::new(Mods::CTRL, K::OpenBracket),
            C::ShrinkFontOnePoint,
        );
        doc(Chord::new(Mods::CTRL, K::D), C::FontDialog);
        doc(Chord::new(Mods::CTRL_SHIFT, K::F), C::FontDialog);
        doc(Chord::new(Mods::CTRL_SHIFT, K::P), C::FocusFontSize);
        doc(Chord::new(Mods::SHIFT, K::F3), C::CycleCase);
        doc(
            Chord::new(Mods::CTRL, K::Space),
            C::ClearCharacterFormatting,
        );
        doc(
            Chord::new(Mods::CTRL_SHIFT, K::Q),
            C::SetFont("Symbol".into()),
        );
        doc(Chord::main(Mods::CTRL_SHIFT, K::Num8), C::ShowMarks);

        // Paragraph formatting and styles.
        doc(Chord::new(Mods::CTRL, K::L), C::Align(Justify::Left));
        doc(Chord::new(Mods::CTRL, K::E), C::Align(Justify::Center));
        doc(Chord::new(Mods::CTRL, K::R), C::Align(Justify::Right));
        doc(Chord::new(Mods::CTRL, K::J), C::Align(Justify::Both));
        doc(Chord::new(Mods::CTRL, K::M), C::IncreaseIndent);
        doc(Chord::new(Mods::CTRL_SHIFT, K::M), C::DecreaseIndent);
        doc(Chord::new(Mods::CTRL, K::T), C::HangingIndent);
        doc(Chord::new(Mods::CTRL_SHIFT, K::T), C::RemoveHangingIndent);
        doc(Chord::new(Mods::CTRL, K::Q), C::ResetParagraph);
        doc(Chord::main(Mods::CTRL, K::Num1), C::LineSpacing(1.0));
        doc(Chord::main(Mods::CTRL, K::Num2), C::LineSpacing(2.0));
        doc(Chord::main(Mods::CTRL, K::Num5), C::LineSpacing(1.5));
        doc(
            Chord::new(Mods::CTRL_SHIFT, K::N),
            C::ApplyStyle("Normal".into()),
        );
        doc(
            Chord::main(Mods::CTRL_ALT, K::Num1),
            C::ApplyStyle("Heading1".into()),
        );
        doc(
            Chord::main(Mods::CTRL_ALT, K::Num2),
            C::ApplyStyle("Heading2".into()),
        );
        doc(
            Chord::main(Mods::CTRL_ALT, K::Num3),
            C::ApplyStyle("Heading3".into()),
        );
        doc(
            Chord::new(Mods::CTRL_SHIFT, K::L),
            C::ApplyStyle("ListBullet".into()),
        );
        doc(Chord::new(Mods::CTRL_SHIFT, K::S), C::ApplyStylesPane);
        doc(Chord::new(Mods::CTRL_ALT_SHIFT, K::S), C::StylesPane);
        doc(Chord::new(Mods::ALT_SHIFT, K::ArrowLeft), C::Promote);
        doc(Chord::new(Mods::ALT_SHIFT, K::ArrowRight), C::Demote);
        doc(Chord::new(Mods::ALT_SHIFT, K::ArrowUp), C::MoveParagraphUp);
        doc(
            Chord::new(Mods::ALT_SHIFT, K::ArrowDown),
            C::MoveParagraphDown,
        );

        // Special characters and breaks.
        doc(Chord::new(Mods::CTRL, K::Enter), C::InsertPageBreak);
        doc(Chord::new(Mods::SHIFT, K::Enter), C::InsertLineBreak);
        doc(Chord::new(Mods::CTRL_SHIFT, K::Enter), C::InsertColumnBreak);
        doc(
            Chord::new(Mods::CTRL_SHIFT, K::Space),
            C::InsertSymbol(NBSP),
        );
        doc(
            Chord::main(Mods::ALT_SHIFT, K::Minus),
            C::InsertSymbol(NB_HYPHEN),
        );
        doc(
            Chord::main(Mods::CTRL_ALT, K::Minus),
            C::InsertSymbol(SOFT_HYPHEN),
        );
        doc(
            Chord::numpad(Mods::CTRL, K::Minus),
            C::InsertSymbol(EN_DASH),
        );
        doc(
            Chord::numpad(Mods::CTRL_ALT, K::Minus),
            C::InsertSymbol(EM_DASH),
        );
        doc(
            Chord::new(Mods::CTRL_ALT, K::R),
            C::InsertSymbol(REGISTERED),
        );
        doc(
            Chord::new(Mods::CTRL_ALT, K::Period),
            C::InsertSymbol(ELLIPSIS),
        );

        // Views and zoom.
        doc(
            Chord::new(Mods::CTRL_ALT, K::P),
            C::SetView(ViewMode::PrintLayout),
        );
        doc(
            Chord::new(Mods::CTRL_ALT, K::O),
            C::SetView(ViewMode::Outline),
        );
        doc(
            Chord::new(Mods::CTRL_ALT, K::N),
            C::SetView(ViewMode::Draft),
        );
        doc(Chord::new(Mods::CTRL, K::Equals), C::Zoom(ZoomCommand::In));
        doc(Chord::new(Mods::CTRL, K::Plus), C::Zoom(ZoomCommand::In));
        doc(Chord::main(Mods::CTRL, K::Minus), C::Zoom(ZoomCommand::Out));
        doc(
            Chord::main(Mods::CTRL, K::Num0),
            C::Zoom(ZoomCommand::Percent(100)),
        );

        Self { bindings: b }
    }

    /// Every binding.
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// The binding for a key press, honouring scope.
    pub fn lookup(
        &self,
        key: Key,
        physical_key: Option<Key>,
        mods: Mods,
        text_field_focused: bool,
    ) -> Option<&Binding> {
        self.bindings
            .iter()
            .filter(|b| !text_field_focused || b.scope == Scope::Global)
            .find(|b| b.chord.matches(key, physical_key, mods))
    }

    /// The first shortcut bound to `command`, in Word's notation, for tooltips.
    pub fn shortcut_for(&self, command: &AppCommand) -> Option<String> {
        // Prefer the Word-documented primary binding when a command has several.
        let preferred = |b: &Binding| match command {
            AppCommand::Save => b.chord.key == Key::S,
            AppCommand::Print => b.chord.key == Key::P,
            AppCommand::CloseDocument => b.chord.key == Key::W,
            AppCommand::FontDialog => b.chord.key == Key::D,
            AppCommand::GoTo => b.chord.key == Key::G,
            AppCommand::Zoom(ZoomCommand::In) => b.chord.key == Key::Plus,
            AppCommand::Superscript => b.chord.key == Key::Plus,
            _ => true,
        };
        let all: Vec<&Binding> = self
            .bindings
            .iter()
            .filter(|b| &b.command == command)
            .collect();
        all.iter()
            .copied()
            .find(|b| preferred(b))
            .or(all.first().copied())
            .map(|b| b.chord.label())
    }

    /// Translate one frame of input events for the window's current [`InputFocus`]. This
    /// is what the shell calls; [`Keymap::translate`] is the focus-agnostic core.
    pub fn translate_in(
        &self,
        events: &[Event],
        frame_mods: Modifiers,
        focus: InputFocus,
    ) -> Vec<Translated> {
        let mut out = self.translate(events, frame_mods, focus.text_field || focus.backstage);
        if focus.popup_open {
            // The open menu takes Esc, and keys that edit text at the caret (Shift+Enter,
            // Ctrl+Enter, Ctrl+Tab ...) stay out of the document behind it; other Ctrl
            // shortcuts still run (Word).
            out.retain(|t| {
                t.command != AppCommand::Escape
                    && !t.consumed.iter().any(|&i| {
                        matches!(
                            events.get(i),
                            Some(Event::Key {
                                key: Key::Enter
                                    | Key::Tab
                                    | Key::Space
                                    | Key::Backspace
                                    | Key::Delete
                                    | Key::ArrowUp
                                    | Key::ArrowDown
                                    | Key::ArrowLeft
                                    | Key::ArrowRight
                                    | Key::Home
                                    | Key::End
                                    | Key::PageUp
                                    | Key::PageDown,
                                ..
                            })
                        )
                    })
            });
        } else if focus.backstage && !focus.text_field {
            let escape = events.iter().position(|e| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        modifiers,
                        ..
                    } if Mods::from_egui(*modifiers) == Mods::NONE
                )
            });
            if let Some(i) = escape {
                out.push(Translated {
                    command: AppCommand::Escape,
                    consumed: vec![i],
                });
            }
        }
        if focus.search_box && focus.text_field && !focus.popup_open {
            // Ctrl+H and Ctrl+G in the Navigation pane's box open Find and Replace
            // (egui's text box would delete a character on Ctrl+H).
            for (i, e) in events.iter().enumerate() {
                let Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                } = e
                else {
                    continue;
                };
                if out.iter().any(|t| t.consumed.contains(&i)) {
                    continue;
                }
                if let Some(b) =
                    self.lookup(*key, *physical_key, Mods::from_egui(*modifiers), false)
                    && matches!(b.command, AppCommand::Replace | AppCommand::GoTo)
                {
                    out.push(Translated {
                        command: b.command.clone(),
                        consumed: vec![i],
                    });
                }
            }
        }
        // In the order the keys were pressed.
        out.sort_by_key(|t| t.consumed.iter().min().copied());
        out
    }

    /// Where to end this frame's events so shortcuts run in the order they were typed.
    /// The shell runs a frame's shortcuts before the document and the boxes see the rest
    /// of its input, so a shortcut that comes after typed text (or a key or a click) in
    /// the same frame is cut off, with everything after it, to the next frame: "run1 ",
    /// Ctrl+B, "bold" typed within one frame stays "run1 " plain, then bold. `None` when
    /// the frame can run as it is.
    pub fn order_cut(
        &self,
        events: &[Event],
        frame_mods: Modifiers,
        focus: InputFocus,
    ) -> Option<usize> {
        let translated = self.translate_in(events, frame_mods, focus);
        let consumed: std::collections::HashSet<usize> = translated
            .iter()
            .flat_map(|t| t.consumed.iter().copied())
            .collect();
        let mut from = 0;
        for t in &translated {
            let (Some(&start), Some(&end)) = (t.consumed.iter().min(), t.consumed.iter().max())
            else {
                continue;
            };
            if (from..start).any(|k| !consumed.contains(&k) && acts_on_input(&events[k])) {
                return Some(start);
            }
            from = from.max(end + 1);
        }
        None
    }

    /// Translate one frame of input events into commands.
    ///
    /// `frame_mods` is `InputState::modifiers` for the frame (used when the patch's exact
    /// key event is missing). With `text_field_focused`, only [`Scope::Global`] bindings
    /// apply and clipboard events are left to the text field.
    pub fn translate(
        &self,
        events: &[Event],
        frame_mods: Modifiers,
        text_field_focused: bool,
    ) -> Vec<Translated> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < events.len() {
            match &events[i] {
                Event::Copy | Event::Cut | Event::Paste(_) if text_field_focused => {}
                Event::Copy | Event::Cut | Event::Paste(_) => {
                    // The patched egui-winit follows each clipboard event with its key event.
                    let companion = match events.get(i + 1) {
                        Some(Event::Key {
                            key: Key::C | Key::X | Key::V | Key::Copy | Key::Cut | Key::Paste,
                            pressed: true,
                            modifiers,
                            ..
                        }) => Some(*modifiers),
                        _ => None,
                    };
                    let mods = Mods::from_egui(companion.unwrap_or(frame_mods));
                    let command = match &events[i] {
                        Event::Copy if mods.alt => AppCommand::CopyFormat,
                        Event::Copy => AppCommand::Copy,
                        Event::Cut => AppCommand::Cut,
                        Event::Paste(_) if mods.alt => AppCommand::PasteFormat,
                        Event::Paste(text) => AppCommand::Paste {
                            mode: if mods.shift {
                                PasteMode::TextOnly
                            } else {
                                PasteMode::KeepSource
                            },
                            text: Some(text.clone()),
                        },
                        _ => unreachable!("matched above"),
                    };
                    let mut consumed = vec![i];
                    if companion.is_some() {
                        consumed.push(i + 1);
                        i += 1;
                    }
                    out.push(Translated { command, consumed });
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat,
                    modifiers,
                } => {
                    let mods = Mods::from_egui(*modifiers);
                    let lone_paste =
                        !text_field_focused && mods.ctrl && matches!(key, Key::V) && !mods.alt;
                    let lone_copy_format = !text_field_focused
                        && mods.ctrl
                        && mods.alt
                        && matches!(key, Key::C | Key::V);
                    let command = if lone_paste {
                        // Key V without a preceding Paste: the clipboard has no text.
                        Some(AppCommand::Paste {
                            mode: if mods.shift {
                                PasteMode::TextOnly
                            } else {
                                PasteMode::KeepSource
                            },
                            text: None,
                        })
                    } else if lone_copy_format {
                        Some(if *key == Key::C {
                            AppCommand::CopyFormat
                        } else {
                            AppCommand::PasteFormat
                        })
                    } else {
                        self.lookup(*key, *physical_key, mods, text_field_focused)
                            .filter(|b| !*repeat || repeatable(&b.command))
                            .map(|b| b.command.clone())
                    };
                    if let Some(command) = command {
                        let mut consumed = vec![i];
                        // Alt+letter and similar chords may also produce a text event.
                        if let Some(Event::Text(_)) = events.get(i + 1) {
                            consumed.push(i + 1);
                            i += 1;
                        }
                        out.push(Translated { command, consumed });
                    }
                }
                _ => {}
            }
            i += 1;
        }
        out
    }
}

/// Commands that auto-repeat while the key is held (others fire once per press).
pub fn repeatable(command: &AppCommand) -> bool {
    use AppCommand as C;
    matches!(
        command,
        C::Undo
            | C::Redo
            | C::Repeat
            | C::GrowFont
            | C::ShrinkFont
            | C::GrowFontOnePoint
            | C::ShrinkFontOnePoint
            | C::IncreaseIndent
            | C::DecreaseIndent
            | C::InsertPageBreak
            | C::InsertLineBreak
            | C::InsertColumnBreak
            | C::InsertSymbol(_)
            | C::Zoom(ZoomCommand::In | ZoomCommand::Out)
            | C::FindNext
            | C::FindPrevious
            | C::Promote
            | C::Demote
            | C::MoveParagraphUp
            | C::MoveParagraphDown
            | C::Cut
            | C::Paste { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_event(key: Key, physical: Option<Key>, m: Mods) -> Event {
        Event::Key {
            key,
            physical_key: physical,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                alt: m.alt,
                ctrl: m.ctrl,
                shift: m.shift,
                mac_cmd: false,
                command: m.ctrl,
            },
        }
    }

    fn one(km: &Keymap, key: Key, physical: Option<Key>, m: Mods) -> Option<AppCommand> {
        let out = km.translate(&[key_event(key, physical, m)], Modifiers::NONE, false);
        assert!(out.len() <= 1);
        out.into_iter().next().map(|t| t.command)
    }

    fn main_key(km: &Keymap, key: Key, m: Mods) -> Option<AppCommand> {
        one(km, key, Some(key), m)
    }

    #[test]
    fn character_formatting_shortcuts() {
        let km = Keymap::word();
        assert_eq!(main_key(&km, Key::B, Mods::CTRL), Some(AppCommand::Bold));
        assert_eq!(main_key(&km, Key::I, Mods::CTRL), Some(AppCommand::Italic));
        assert_eq!(
            main_key(&km, Key::U, Mods::CTRL),
            Some(AppCommand::Underline)
        );
        assert_eq!(
            main_key(&km, Key::D, Mods::CTRL_SHIFT),
            Some(AppCommand::DoubleUnderline)
        );
        assert_eq!(
            main_key(&km, Key::Period, Mods::CTRL_SHIFT),
            Some(AppCommand::GrowFont)
        );
        assert_eq!(
            main_key(&km, Key::Comma, Mods::CTRL_SHIFT),
            Some(AppCommand::ShrinkFont)
        );
        assert_eq!(
            main_key(&km, Key::CloseBracket, Mods::CTRL),
            Some(AppCommand::GrowFontOnePoint)
        );
        assert_eq!(
            main_key(&km, Key::OpenBracket, Mods::CTRL),
            Some(AppCommand::ShrinkFontOnePoint)
        );
        assert_eq!(
            main_key(&km, Key::F3, Mods::SHIFT),
            Some(AppCommand::CycleCase)
        );
        assert_eq!(
            main_key(&km, Key::Space, Mods::CTRL),
            Some(AppCommand::ClearCharacterFormatting)
        );
        assert_eq!(
            main_key(&km, Key::Num8, Mods::CTRL_SHIFT),
            Some(AppCommand::ShowMarks)
        );
    }

    #[test]
    fn subscript_superscript_and_zoom_do_not_collide() {
        let km = Keymap::word();
        // GAPS §0.5 / §2.4: Ctrl+Shift+Minus is subscript; Ctrl+Shift+Plus superscript.
        assert_eq!(
            main_key(&km, Key::Minus, Mods::CTRL_SHIFT),
            Some(AppCommand::Subscript)
        );
        assert_eq!(
            one(&km, Key::Plus, Some(Key::Equals), Mods::CTRL_SHIFT),
            Some(AppCommand::Superscript)
        );
        // Ctrl+Plus (main row arrives as Equals), Ctrl+Minus, Ctrl+0 zoom.
        assert_eq!(
            main_key(&km, Key::Equals, Mods::CTRL),
            Some(AppCommand::Zoom(ZoomCommand::In))
        );
        assert_eq!(
            one(&km, Key::Plus, None, Mods::CTRL),
            Some(AppCommand::Zoom(ZoomCommand::In))
        );
        assert_eq!(
            main_key(&km, Key::Minus, Mods::CTRL),
            Some(AppCommand::Zoom(ZoomCommand::Out))
        );
        assert_eq!(
            main_key(&km, Key::Num0, Mods::CTRL),
            Some(AppCommand::Zoom(ZoomCommand::Percent(100)))
        );
    }

    #[test]
    fn numpad_minus_is_distinguished_by_the_patch() {
        let km = Keymap::word();
        assert_eq!(
            one(&km, Key::Minus, None, Mods::CTRL),
            Some(AppCommand::InsertSymbol(EN_DASH))
        );
        assert_eq!(
            one(&km, Key::Minus, None, Mods::CTRL_ALT),
            Some(AppCommand::InsertSymbol(EM_DASH))
        );
        assert_eq!(
            main_key(&km, Key::Minus, Mods::CTRL_ALT),
            Some(AppCommand::InsertSymbol(SOFT_HYPHEN))
        );
        assert_eq!(
            main_key(&km, Key::Minus, Mods::ALT_SHIFT),
            Some(AppCommand::InsertSymbol(NB_HYPHEN))
        );
    }

    #[test]
    fn paragraph_and_style_shortcuts() {
        let km = Keymap::word();
        assert_eq!(
            main_key(&km, Key::E, Mods::CTRL),
            Some(AppCommand::Align(Justify::Center))
        );
        assert_eq!(
            main_key(&km, Key::J, Mods::CTRL),
            Some(AppCommand::Align(Justify::Both))
        );
        assert_eq!(
            main_key(&km, Key::Num2, Mods::CTRL),
            Some(AppCommand::LineSpacing(2.0))
        );
        assert_eq!(
            main_key(&km, Key::Num5, Mods::CTRL),
            Some(AppCommand::LineSpacing(1.5))
        );
        assert_eq!(
            main_key(&km, Key::Num1, Mods::CTRL_ALT),
            Some(AppCommand::ApplyStyle("Heading1".into()))
        );
        assert_eq!(
            main_key(&km, Key::N, Mods::CTRL_SHIFT),
            Some(AppCommand::ApplyStyle("Normal".into()))
        );
        assert_eq!(
            main_key(&km, Key::Q, Mods::CTRL),
            Some(AppCommand::ResetParagraph),
            "Ctrl+Q is not quit"
        );
        assert_eq!(
            main_key(&km, Key::M, Mods::CTRL),
            Some(AppCommand::IncreaseIndent)
        );
        assert_eq!(
            main_key(&km, Key::Enter, Mods::CTRL),
            Some(AppCommand::InsertPageBreak)
        );
        assert_eq!(
            main_key(&km, Key::Enter, Mods::SHIFT),
            Some(AppCommand::InsertLineBreak)
        );
        assert_eq!(
            main_key(&km, Key::Enter, Mods::NONE),
            None,
            "plain Enter belongs to the canvas"
        );
    }

    #[test]
    fn file_shortcuts_are_global() {
        let km = Keymap::word();
        let ctrl_s = km.translate(
            &[key_event(Key::S, Some(Key::S), Mods::CTRL)],
            Modifiers::NONE,
            true,
        );
        assert_eq!(ctrl_s[0].command, AppCommand::Save);
        let ctrl_b = km.translate(
            &[key_event(Key::B, Some(Key::B), Mods::CTRL)],
            Modifiers::NONE,
            true,
        );
        assert!(
            ctrl_b.is_empty(),
            "document shortcuts do not fire inside text boxes"
        );
        assert_eq!(
            main_key(&km, Key::F1, Mods::CTRL),
            Some(AppCommand::ToggleRibbon)
        );
        assert_eq!(
            main_key(&km, Key::Q, Mods::ALT),
            Some(AppCommand::FocusSearch)
        );
        assert_eq!(
            main_key(&km, Key::O, Mods::CTRL),
            Some(AppCommand::ShowBackstage(BackstagePage::Open))
        );
        assert_eq!(
            main_key(&km, Key::F12, Mods::NONE),
            Some(AppCommand::SaveAs)
        );
    }

    #[test]
    fn gnome_grabbed_chords_are_not_bound() {
        let km = Keymap::word();
        for b in km.bindings() {
            let c = b.chord;
            let f_key = matches!(
                c.key,
                Key::F1
                    | Key::F2
                    | Key::F3
                    | Key::F4
                    | Key::F5
                    | Key::F6
                    | Key::F7
                    | Key::F8
                    | Key::F9
                    | Key::F10
                    | Key::F11
                    | Key::F12
            );
            assert!(
                !(c.mods.ctrl && c.mods.alt && f_key),
                "Ctrl+Alt+F-key is grabbed by GNOME: {c:?}"
            );
            assert!(
                !(c.mods == Mods::CTRL_ALT && c.key == Key::T),
                "Ctrl+Alt+T is GNOME's terminal"
            );
            assert!(
                !(c.mods == Mods::ALT && matches!(c.key, Key::F7 | Key::F8)),
                "Alt+F7/F8 are window move/resize"
            );
        }
    }

    #[test]
    fn no_duplicate_chords() {
        let km = Keymap::word();
        let mut seen = std::collections::HashSet::new();
        for b in km.bindings() {
            assert!(seen.insert(b.chord), "duplicate chord {:?}", b.chord);
        }
    }

    #[test]
    fn clipboard_events_use_the_companion_key_modifiers() {
        let km = Keymap::word();
        let paste = |m: Mods| {
            km.translate(
                &[
                    Event::Paste("hi".into()),
                    key_event(Key::V, Some(Key::V), m),
                ],
                Modifiers::NONE,
                false,
            )
        };
        let plain = paste(Mods::CTRL);
        assert_eq!(plain.len(), 1);
        assert_eq!(
            plain[0].command,
            AppCommand::Paste {
                mode: PasteMode::KeepSource,
                text: Some("hi".into())
            }
        );
        assert_eq!(plain[0].consumed, vec![0, 1]);
        assert_eq!(
            paste(Mods::CTRL_SHIFT)[0].command,
            AppCommand::Paste {
                mode: PasteMode::TextOnly,
                text: Some("hi".into())
            }
        );
        assert_eq!(paste(Mods::CTRL_ALT)[0].command, AppCommand::PasteFormat);
        let copy = km.translate(
            &[Event::Copy, key_event(Key::C, Some(Key::C), Mods::CTRL_ALT)],
            Modifiers::NONE,
            false,
        );
        assert_eq!(copy[0].command, AppCommand::CopyFormat);
        let cut = km.translate(&[Event::Cut], Modifiers::COMMAND, false);
        assert_eq!(cut[0].command, AppCommand::Cut);
    }

    #[test]
    fn unpatched_events_fall_back_to_frame_modifiers() {
        let km = Keymap::word();
        let shift_ctrl = Modifiers {
            shift: true,
            ..Modifiers::COMMAND
        };
        let out = km.translate(&[Event::Paste("x".into())], shift_ctrl, false);
        assert_eq!(
            out[0].command,
            AppCommand::Paste {
                mode: PasteMode::TextOnly,
                text: Some("x".into())
            }
        );
    }

    #[test]
    fn image_only_paste_arrives_as_a_lone_key() {
        let km = Keymap::word();
        let out = km.translate(
            &[key_event(Key::V, Some(Key::V), Mods::CTRL)],
            Modifiers::NONE,
            false,
        );
        assert_eq!(
            out[0].command,
            AppCommand::Paste {
                mode: PasteMode::KeepSource,
                text: None
            }
        );
    }

    #[test]
    fn clipboard_events_in_text_fields_are_left_alone() {
        let km = Keymap::word();
        let out = km.translate(
            &[
                Event::Paste("x".into()),
                key_event(Key::V, Some(Key::V), Mods::CTRL),
            ],
            Modifiers::NONE,
            true,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn alt_chords_swallow_their_text_event() {
        let km = Keymap::word();
        let out = km.translate(
            &[
                key_event(Key::X, Some(Key::X), Mods::ALT),
                Event::Text("x".into()),
            ],
            Modifiers::NONE,
            false,
        );
        assert_eq!(out[0].command, AppCommand::ToggleUnicode);
        assert_eq!(out[0].consumed, vec![0, 1]);
    }

    #[test]
    fn ctrl_shift_g_counts_words() {
        let km = Keymap::word();
        let out = km.translate_in(
            &[key_event(Key::G, Some(Key::G), Mods::CTRL_SHIFT)],
            Modifiers::NONE,
            InputFocus::default(),
        );
        assert_eq!(out[0].command, AppCommand::WordCount);
        assert_eq!(
            km.shortcut_for(&AppCommand::WordCount).as_deref(),
            Some("Ctrl+Shift+G")
        );
    }

    #[test]
    fn escape_is_left_to_open_popups() {
        let km = Keymap::word();
        let esc = [key_event(Key::Escape, Some(Key::Escape), Mods::NONE)];
        let normal = km.translate_in(&esc, Modifiers::NONE, InputFocus::default());
        assert_eq!(normal[0].command, AppCommand::Escape);
        let popup = InputFocus {
            popup_open: true,
            ..InputFocus::default()
        };
        assert!(
            km.translate_in(&esc, Modifiers::NONE, popup).is_empty(),
            "the drop-down must see Esc to close"
        );
        // Other shortcuts still work while a menu is open.
        let bold = [key_event(Key::B, Some(Key::B), Mods::CTRL)];
        assert_eq!(
            km.translate_in(&bold, Modifiers::NONE, popup)[0].command,
            AppCommand::Bold
        );
        // But line and page breaks do not go into the document behind the menu.
        for mods in [Mods::SHIFT, Mods::CTRL] {
            let enter = [key_event(Key::Enter, Some(Key::Enter), mods)];
            assert!(
                !km.translate_in(&enter, Modifiers::NONE, InputFocus::default())
                    .is_empty()
            );
            assert!(
                km.translate_in(&enter, Modifiers::NONE, popup).is_empty(),
                "{mods:?}+Enter with a menu open"
            );
        }
    }

    #[test]
    fn backstage_blocks_document_shortcuts_but_esc_leaves_it() {
        let km = Keymap::word();
        let backstage = InputFocus {
            backstage: true,
            ..InputFocus::default()
        };
        for key in [Key::B, Key::Z, Key::E] {
            assert!(
                km.translate_in(
                    &[key_event(key, Some(key), Mods::CTRL)],
                    Modifiers::NONE,
                    backstage
                )
                .is_empty(),
                "Ctrl+{key:?} must not reach the hidden document"
            );
        }
        let save = km.translate_in(
            &[key_event(Key::S, Some(Key::S), Mods::CTRL)],
            Modifiers::NONE,
            backstage,
        );
        assert_eq!(save[0].command, AppCommand::Save);
        let esc = km.translate_in(
            &[key_event(Key::Escape, Some(Key::Escape), Mods::NONE)],
            Modifiers::NONE,
            backstage,
        );
        assert_eq!(esc.len(), 1);
        assert_eq!(esc[0].command, AppCommand::Escape);
        assert_eq!(esc[0].consumed, vec![0]);
        // Esc in a Backstage text box (or with a combo box open) is left alone.
        for focus in [
            InputFocus {
                text_field: true,
                ..backstage
            },
            InputFocus {
                popup_open: true,
                ..backstage
            },
        ] {
            assert!(
                km.translate_in(
                    &[key_event(Key::Escape, Some(Key::Escape), Mods::NONE)],
                    Modifiers::NONE,
                    focus
                )
                .is_empty()
            );
        }
        // No image paste into the hidden document either.
        assert!(
            km.translate_in(
                &[key_event(Key::V, Some(Key::V), Mods::CTRL)],
                Modifiers::NONE,
                backstage
            )
            .is_empty()
        );
    }

    #[test]
    fn repeats_only_fire_for_repeatable_commands() {
        let km = Keymap::word();
        let held = |key: Key, m: Mods| Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: true,
            modifiers: Modifiers {
                alt: m.alt,
                ctrl: m.ctrl,
                shift: m.shift,
                mac_cmd: false,
                command: m.ctrl,
            },
        };
        assert_eq!(
            km.translate(&[held(Key::Z, Mods::CTRL)], Modifiers::NONE, false)[0].command,
            AppCommand::Undo
        );
        assert!(
            km.translate(&[held(Key::D, Mods::CTRL)], Modifiers::NONE, false)
                .is_empty()
        );
    }

    #[test]
    fn shortcut_labels_use_word_notation() {
        let km = Keymap::word();
        assert_eq!(
            km.shortcut_for(&AppCommand::Bold).as_deref(),
            Some("Ctrl+B")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::GrowFont).as_deref(),
            Some("Ctrl+Shift+>")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::Subscript).as_deref(),
            Some("Ctrl+Shift+Minus")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::Save).as_deref(),
            Some("Ctrl+S")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::InsertSymbol(EN_DASH))
                .as_deref(),
            Some("Ctrl+Num -")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::FontDialog).as_deref(),
            Some("Ctrl+D")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::ToggleRibbon).as_deref(),
            Some("Ctrl+F1")
        );
        assert_eq!(
            km.shortcut_for(&AppCommand::Zoom(ZoomCommand::In))
                .as_deref(),
            Some("Ctrl+Plus")
        );
        assert_eq!(km.shortcut_for(&AppCommand::Sort), None);
    }

    fn egui_mods(m: Mods) -> Modifiers {
        Modifiers {
            alt: m.alt,
            ctrl: m.ctrl,
            shift: m.shift,
            mac_cmd: false,
            command: m.ctrl,
        }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    #[test]
    fn alt_chords_never_type_but_altgr_does() {
        let alt = egui_mods(Mods::ALT);
        let mut events = vec![
            Event::ModifiersChanged(alt),
            key_event(Key::A, Some(Key::A), Mods::ALT),
            text("a"),
            key_event(Key::W, Some(Key::W), Mods::ALT_SHIFT),
            text("W"),
            Event::ModifiersChanged(Modifiers::NONE),
            key_event(Key::B, Some(Key::B), Mods::NONE),
            text("b"),
            // AltGr+Q on a German layout: winit reports no Alt for ISO_Level3_Shift.
            Event::ModifiersChanged(Modifiers::NONE),
            text("@"),
        ];
        drop_alt_chord_text(&mut events, Modifiers::NONE);
        let typed: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(typed, ["b", "@"]);
        assert_eq!(events.len(), 8, "only the text goes, the keys stay");
        // Alt held since the last frame, a key without an egui key name (text only).
        let mut events = vec![text("h")];
        drop_alt_chord_text(&mut events, alt);
        assert!(events.is_empty());
        // Ctrl+Alt (AltGr on some systems) is left to egui-winit's own rule.
        let mut events = vec![text("€")];
        drop_alt_chord_text(&mut events, egui_mods(Mods::CTRL_ALT));
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn shortcuts_after_typing_wait_for_the_next_frame() {
        let km = Keymap::word();
        let ctrl_b = || key_event(Key::B, Some(Key::B), Mods::CTRL);
        let focus = InputFocus::default();
        // "a", Ctrl+B, "b", Ctrl+B in one frame: cut before the first Ctrl+B.
        let frame = [
            key_event(Key::A, Some(Key::A), Mods::NONE),
            text("a"),
            Event::ModifiersChanged(egui_mods(Mods::CTRL)),
            ctrl_b(),
            Event::ModifiersChanged(Modifiers::NONE),
            key_event(Key::B, Some(Key::B), Mods::NONE),
            text("b"),
            ctrl_b(),
        ];
        assert_eq!(km.order_cut(&frame, Modifiers::NONE, focus), Some(3));
        // The rest, next frame: Ctrl+B runs first, then the cut before the second one.
        let rest = &frame[3..];
        assert_eq!(km.order_cut(rest, Modifiers::NONE, focus), Some(4));
        // Modifiers at the cut: Ctrl was down (its change came before the cut).
        assert_eq!(
            modifiers_after(&frame[..3], Modifiers::NONE),
            egui_mods(Mods::CTRL)
        );
        // Shortcuts alone, or typing after them, run in one frame.
        let alone = [ctrl_b(), key_event(Key::I, Some(Key::I), Mods::CTRL)];
        assert_eq!(km.order_cut(&alone, Modifiers::NONE, focus), None);
        let after = [ctrl_b(), text("x")];
        assert_eq!(km.order_cut(&after, Modifiers::NONE, focus), None);
        // A key release, a modifier change or the Ctrl key itself before the shortcut is
        // no reason to wait.
        let quiet = [
            Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            key_event(Key::ControlLeft, Some(Key::ControlLeft), Mods::NONE),
            Event::ModifiersChanged(egui_mods(Mods::CTRL)),
            ctrl_b(),
        ];
        assert_eq!(km.order_cut(&quiet, Modifiers::NONE, focus), None);
        // A space typed just before Ctrl+S is typed before the save runs.
        let save = [
            key_event(Key::Space, Some(Key::Space), Mods::NONE),
            text(" "),
            key_event(Key::S, Some(Key::S), Mods::CTRL),
        ];
        assert_eq!(km.order_cut(&save, Modifiers::NONE, focus), Some(2));
    }

    #[test]
    fn replace_and_go_to_work_in_the_navigation_search_box() {
        let km = Keymap::word();
        let nav = InputFocus {
            text_field: true,
            search_box: true,
            ..InputFocus::default()
        };
        let other_box = InputFocus {
            text_field: true,
            ..InputFocus::default()
        };
        for (key, mods, command) in [
            (Key::H, Mods::CTRL, AppCommand::Replace),
            (Key::G, Mods::CTRL, AppCommand::GoTo),
            (Key::F5, Mods::NONE, AppCommand::GoTo),
        ] {
            let ev = [key_event(key, Some(key), mods)];
            let out = km.translate_in(&ev, Modifiers::NONE, nav);
            assert_eq!(out.len(), 1, "{key:?}");
            assert_eq!(out[0].command, command);
            assert!(km.translate_in(&ev, Modifiers::NONE, other_box).is_empty());
        }
        // Formatting shortcuts stay out of the box's document.
        let bold = [key_event(Key::B, Some(Key::B), Mods::CTRL)];
        assert!(km.translate_in(&bold, Modifiers::NONE, nav).is_empty());
    }

    /// The shell's side of the KeyTips for the tests: the filter, the ribbon and the
    /// commands its KeyTips run.
    struct TipShell {
        tips: KeyTips,
        ribbon: crate::ribbon::RibbonUi,
        out: Vec<AppCommand>,
    }

    impl TipShell {
        fn new() -> Self {
            Self {
                tips: KeyTips::default(),
                ribbon: crate::ribbon::RibbonUi::new(),
                out: Vec::new(),
            }
        }

        /// One frame of events; returns what is left for egui.
        fn run(&mut self, mut ev: Vec<Event>, allowed: bool) -> Vec<Event> {
            let state = crate::host::RibbonState::default();
            let ribbon = &mut self.ribbon;
            let out = &mut self.out;
            self.tips.filter(&mut ev, allowed, &mut |k| {
                ribbon.key_tip(k, &state, &|_: &AppCommand| true, out)
            });
            assert_eq!(self.tips.showing, self.ribbon.key_tips_showing());
            ev
        }
    }

    fn key_up(key: Key, m: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: m,
        }
    }

    fn modifier_key(key: Key, pressed: bool, m: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: m,
        }
    }

    /// Alt pressed and released alone, as egui-winit sends it: the Alt key's own events
    /// (with the modifiers from before each change) around the modifier changes, and an
    /// auto-repeat while it is held.
    fn alt_tap() -> Vec<Event> {
        let alt = egui_mods(Mods::ALT);
        vec![
            modifier_key(Key::AltLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, true, alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ]
    }

    /// A plain key press with its text and its release.
    fn press(k: Key, t: &str) -> Vec<Event> {
        let mut ev = vec![key_event(k, Some(k), Mods::NONE)];
        if !t.is_empty() {
            ev.push(text(t));
        }
        ev.push(key_up(k, Modifiers::NONE));
        ev
    }

    fn typed(ev: &[Event]) -> String {
        ev.iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Only key releases, modifier keys and modifier changes are left: nothing that
    /// types or acts.
    fn inert(ev: &[Event]) -> bool {
        ev.iter().all(|e| match e {
            Event::Key { key, pressed, .. } => !pressed || is_modifier_key(*key),
            Event::ModifiersChanged(_) => true,
            _ => false,
        })
    }

    #[test]
    fn f10_shows_key_tips_like_a_lone_alt_and_never_types() {
        let mut s = TipShell::new();
        // F10, then H: Home's KeyTips, and no "h" in the document.
        let left = s.run(press(Key::F10, ""), true);
        assert!(inert(&left), "{left:?}");
        assert!(s.tips.showing, "F10 shows the KeyTips");
        let left = s.run(press(Key::H, "h"), true);
        assert!(inert(&left), "{left:?}");
        assert_eq!(typed(&left), "");
        assert!(s.tips.showing, "H shows Home's KeyTips");
        assert!(inert(&s.run(press(Key::Num1, "1"), true)));
        assert_eq!(s.out, [AppCommand::Bold]);
        // F10 again puts them away; then letters type.
        s.run(press(Key::F10, ""), true);
        assert!(s.tips.showing);
        s.run(press(Key::F10, ""), true);
        assert!(!s.tips.showing);
        assert_eq!(typed(&s.run(press(Key::H, "h"), true)), "h");
        // In a box F10 does nothing to the KeyTips (and Shift+F10 stays the context menu).
        let left = s.run(press(Key::F10, ""), false);
        assert!(!s.tips.showing);
        assert_eq!(left.len(), 2);
        let shift_f10 = vec![key_event(Key::F10, Some(Key::F10), Mods::SHIFT)];
        assert_eq!(s.run(shift_f10, true).len(), 1);
        assert!(!s.tips.showing);
    }

    #[test]
    fn a_lone_alt_shows_key_tips_and_every_key_after_it_is_one() {
        let mut s = TipShell::new();
        assert!(s.run(alt_tap(), true).len() == 5);
        assert!(s.tips.showing, "Alt alone shows the KeyTips");
        // Alt, N, T: Insert, then Table. No key types, none reaches the page.
        let left = s.run(press(Key::N, "n"), true);
        assert!(inert(&left), "{left:?}");
        assert!(s.tips.showing, "N shows Insert's KeyTips");
        assert_eq!(s.ribbon.active_tab(), crate::ribbon::TabId::Insert);
        let left = s.run(press(Key::T, "t"), true);
        assert!(inert(&left), "{left:?}");
        assert!(!s.tips.showing, "T picked Table");
        // Then typing types again.
        assert_eq!(typed(&s.run(press(Key::H, "h"), true)), "h");
        // Alt, H, F, F: three keys, none typed; Alt, H, 1 is Bold.
        s.run(alt_tap(), true);
        for (k, t) in [(Key::H, "h"), (Key::F, "f"), (Key::F, "f")] {
            assert!(inert(&s.run(press(k, t), true)));
        }
        assert!(!s.tips.showing);
        s.run(alt_tap(), true);
        s.run(press(Key::H, "h"), true);
        assert!(inert(&s.run(press(Key::Num1, "1"), true)));
        assert_eq!(s.out, [AppCommand::Bold]);
        // A key that is no KeyTip does nothing at all: not typed, KeyTips still up.
        s.run(alt_tap(), true);
        assert!(inert(&s.run(press(Key::Num9, "9"), true)));
        assert!(s.tips.showing);
        // Esc goes back a level and then away; a click or a second Alt puts them away.
        s.run(press(Key::W, "w"), true);
        assert!(inert(&s.run(press(Key::Escape, ""), true)));
        assert!(s.tips.showing, "back at the tabs");
        assert!(inert(&s.run(press(Key::Escape, ""), true)));
        assert!(!s.tips.showing);
        for end in [
            vec![Event::PointerButton {
                pos: eframe::egui::pos2(1.0, 1.0),
                button: eframe::egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            alt_tap(),
        ] {
            s.run(alt_tap(), true);
            assert!(s.tips.showing);
            let left = s.run(end.clone(), true);
            assert!(!s.tips.showing, "{end:?}");
            assert_eq!(typed(&left), "");
        }
        // Ctrl+B while they show puts them away and still runs.
        s.run(alt_tap(), true);
        let left = s.run(vec![key_event(Key::B, Some(Key::B), Mods::CTRL)], true);
        assert!(!s.tips.showing);
        assert_eq!(left.len(), 1, "Ctrl+B is left to the keymap");
        // Alt while a box has the keyboard shows nothing; showing KeyTips go away when
        // a box takes it, and the box gets its key.
        s.run(alt_tap(), false);
        assert!(!s.tips.showing);
        s.run(alt_tap(), true);
        assert_eq!(typed(&s.run(press(Key::H, "h"), false)), "h");
        assert!(!s.tips.showing);
    }

    #[test]
    fn alt_letter_chords_are_key_tips_and_never_type() {
        let mut s = TipShell::new();
        let alt = egui_mods(Mods::ALT);
        // Alt+H as a chord: Home's KeyTips, the h never typed; then 2 is Italic.
        let chord = vec![
            modifier_key(Key::AltLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(alt),
            key_event(Key::H, Some(Key::H), Mods::ALT),
            text("h"),
            key_up(Key::H, alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        let left = s.run(chord, true);
        assert!(inert(&left), "{left:?}");
        assert!(s.tips.showing, "the Alt release after a chord keeps them");
        assert!(inert(&s.run(press(Key::Num2, "2"), true)));
        assert_eq!(s.out, [AppCommand::Italic]);
        // Alt+X (Unicode) is no tab's KeyTip: left to the keymap.
        let left = s.run(vec![key_event(Key::X, Some(Key::X), Mods::ALT)], true);
        assert_eq!(left.len(), 1);
        assert!(!s.tips.showing);
    }

    #[test]
    fn chords_released_in_any_order_show_no_key_tips() {
        let ctrl = egui_mods(Mods::CTRL);
        let shift = egui_mods(Mods::SHIFT);
        let alt = egui_mods(Mods::ALT);
        let ctrl_alt = egui_mods(Mods::CTRL_ALT);
        let alt_shift = egui_mods(Mods::ALT_SHIFT);
        // Ctrl+Alt+1 (Heading 1), Ctrl down first and up first: the modifier state is
        // Alt alone for a moment, but this is no lone Alt.
        let ctrl_alt_1 = vec![
            modifier_key(Key::ControlLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(ctrl),
            modifier_key(Key::AltLeft, true, ctrl),
            Event::ModifiersChanged(ctrl_alt),
            key_event(Key::Num1, Some(Key::Num1), Mods::CTRL_ALT),
            key_up(Key::Num1, ctrl_alt),
            modifier_key(Key::ControlLeft, false, ctrl_alt),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        // Shift+Alt+D (date), Shift down and up first.
        let shift_alt_d = vec![
            modifier_key(Key::ShiftLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(shift),
            modifier_key(Key::AltLeft, true, shift),
            Event::ModifiersChanged(alt_shift),
            key_event(Key::D, Some(Key::D), Mods::ALT_SHIFT),
            key_up(Key::D, alt_shift),
            modifier_key(Key::ShiftLeft, false, alt_shift),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        // Alt down first, then Ctrl (Ctrl+Alt+M), released Ctrl first.
        let alt_ctrl_m = vec![
            modifier_key(Key::AltLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(alt),
            modifier_key(Key::ControlLeft, true, alt),
            Event::ModifiersChanged(ctrl_alt),
            key_event(Key::M, Some(Key::M), Mods::CTRL_ALT),
            key_up(Key::M, ctrl_alt),
            modifier_key(Key::ControlLeft, false, ctrl_alt),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        // Shift+Alt alone (a layout switch), Shift up first.
        let layout_switch = vec![
            modifier_key(Key::ShiftLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(shift),
            modifier_key(Key::AltLeft, true, shift),
            Event::ModifiersChanged(alt_shift),
            modifier_key(Key::ShiftLeft, false, alt_shift),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        // Alt held while the window gets the keyboard (no press of its own reaches the
        // window), then let go.
        let focus_with_alt = vec![
            Event::WindowFocused(true),
            Event::ModifiersChanged(alt),
            modifier_key(Key::AltLeft, false, alt),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        // Alt+Tab away and back with no focus loss reported: Alt went down here, the
        // window manager took Tab, and the window gets the keyboard back.
        let alt_tab_back = vec![
            modifier_key(Key::AltLeft, true, Modifiers::NONE),
            Event::ModifiersChanged(alt),
            Event::WindowFocused(true),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        for (name, chord) in [
            ("Ctrl+Alt+1", ctrl_alt_1),
            ("Shift+Alt+D", shift_alt_d),
            ("Alt then Ctrl+M", alt_ctrl_m),
            ("Shift+Alt", layout_switch),
            ("Alt across a focus change", focus_with_alt),
            ("Alt+Tab back", alt_tab_back),
        ] {
            let mut s = TipShell::new();
            let n = chord.len();
            assert_eq!(s.run(chord, true).len(), n, "{name}: nothing taken");
            assert!(!s.tips.showing, "{name}");
            // The next key types.
            assert_eq!(typed(&s.run(press(Key::A, "a"), true)), "a", "{name}");
            assert_eq!(typed(&s.run(press(Key::Space, " "), true)), " ", "{name}");
        }
    }

    #[test]
    fn altgr_types_its_characters_and_shows_no_key_tips() {
        // AltGr (ISO_Level3_Shift) is the right Alt key without the Alt modifier.
        let mut s = TipShell::new();
        let tap = vec![
            modifier_key(Key::AltRight, true, Modifiers::NONE),
            Event::ModifiersChanged(Modifiers::NONE),
            modifier_key(Key::AltRight, false, Modifiers::NONE),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        s.run(tap, true);
        assert!(!s.tips.showing);
        let at = vec![
            modifier_key(Key::AltRight, true, Modifiers::NONE),
            Event::ModifiersChanged(Modifiers::NONE),
            key_event(Key::Q, Some(Key::Q), Mods::NONE),
            text("@"),
            key_up(Key::Q, Modifiers::NONE),
            modifier_key(Key::AltRight, false, Modifiers::NONE),
            Event::ModifiersChanged(Modifiers::NONE),
        ];
        let mut left = s.run(at, true);
        assert_eq!(typed(&left), "@");
        drop_alt_chord_text(&mut left, Modifiers::NONE);
        assert_eq!(typed(&left), "@", "AltGr is no Alt chord");
        assert!(!s.tips.showing);
    }
}
