# Local egui-winit patch

The `vendor/egui-winit-0.36.2` directory originates from crates.io version 0.36.2
(upstream `crates/egui-winit` at egui commit `49682f8baa058bf49e011035cfbd6e825f88a5ef`,
licensed MIT OR Apache-2.0; `LICENSE-MIT` is included). The root `Cargo.toml` routes the
crate through `[patch.crates-io] egui-winit = { path = "vendor/egui-winit-0.36.2" }`, so
eframe 0.36.2 uses this copy. Only `src/lib.rs` changes (`State::on_keyboard_input` for
patches 1-3, `create_winit_window_attributes` for patch 4); the full diff is
`vendor/egui-winit-0.36.2.axentra.patch`.

Word's keyboard model needs three things stock egui-winit 0.36.2 does not deliver
(research/GAPS.md §2.4):

- **Exact modifiers on clipboard shortcuts.** Upstream turns Ctrl+C, Ctrl+X and Ctrl+V
  into `Event::Copy`, `Event::Cut` and `Event::Paste` and returns without the `Key` event,
  so Ctrl+V, Ctrl+Shift+V (Paste Text Only) and Ctrl+Alt+V (Paste Formatting), and
  Ctrl+C and Ctrl+Alt+C (Copy Formatting), can only be told apart by guessing from the
  frame's modifier state. The patch pushes the matching `Event::Key` (with the modifiers of
  that key press) right after each clipboard event. `keymap::Keymap::translate` pairs the
  two and consumes both, so nothing reacts twice.
- **Image-only paste.** Upstream emits `Event::Paste` only when the clipboard has
  non-empty text, so Ctrl+V with an image on the clipboard produced no event at all. The
  patch still pushes the `Key V` event; a `Key V` with Ctrl and no `Paste` before it means
  "paste, the clipboard has no text", and the application reads the clipboard itself
  through arboard.
- **Numeric keypad keys.** egui maps `NumpadSubtract` and the main-row Minus to the same
  `Key::Minus` with identical physical keys, so Word's Ctrl+NumMinus (en dash) and
  Ctrl+Alt+NumMinus (em dash) collided with Ctrl+Minus (zoom out) and Ctrl+Alt+Minus
  (optional hyphen). The patch reads winit's `KeyLocation` and reports keypad keys with
  `physical_key: None`. Logical keys (and therefore text input and egui's own widgets)
  are unchanged.

Effects outside Axentra Word's own handling: egui widgets see one extra `Key` event after
each clipboard event; `TextEdit` ignores Ctrl+C/X/V key events, so text fields behave as
before. On non-Latin layouts, keypad keys without a logical egui key no longer fall back to
a physical key; no Word shortcut uses such a key.

Axentra regression tests (`app/src/keymap.rs`) cover the companion-key pairing for Paste,
Paste Text Only, Paste Formatting, Copy Formatting and Cut, the unpatched fallback to frame
modifiers, the lone `Key V` image paste, clipboard events inside text fields, and the
keypad en/em dash versus zoom-out and optional-hyphen chords.

A fourth change is not about the keyboard:

- **X11 WM_CLASS instance.** Upstream passes the viewport's app id to winit as
  `with_name(app_id, "")`. winit keeps one application name for Wayland and X11, so on
  X11 the window's `WM_CLASS` became `("", "axentra-word")`: the class matched the
  desktop file's `StartupWMClass`, but the instance (`res_name`) was empty, so window
  managers, docks and tools that match on the instance (i3/openbox rules,
  `xdotool search --classname`) did not find the window. The patch passes the app id
  as both names; `WM_CLASS` is `("axentra-word", "axentra-word")`. Wayland uses only the
  first name (the `app_id`), so nothing changes there.

Re-evaluate when moving to egui 0.37, which adds `Event::PasteImage` but keeps the other
two limitations.
