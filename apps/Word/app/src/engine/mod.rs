//! The document engine behind the shell: an `aw-edit`-backed [`crate::host::DocumentHost`]
//! ([`EditorHost`]) with its canvas, input, clipboard, files, proofing and layout
//! scheduling, plus the page renderer.
//!
//! Module map:
//! * [`host`]: `EditorHost` and the `DocumentHost` implementation.
//! * [`commands`]: every `AppCommand` mapped to `aw_edit::Editor` calls.
//! * [`state`]: `RibbonState` / `DocStatus` built from the editor and layout.
//! * [`layout_job`]: re-layout on revision change, on the UI thread when cheap, else on a
//!   worker with the latest document snapshot.
//! * [`canvas`]: page placement, scrolling, rulers and painting through [`render`].
//! * [`input`]: keyboard, IME and mouse handling (click counting, drags, context menu).
//! * [`clipboard`]: arboard on a long-lived worker thread, the HTML fragment marker.
//! * [`files`]: open/save/export/print, AutoRecover and Document Recovery.
//! * [`proofing`]: the background spell checker.
//! * [`qa`]: the `--type-text` / `--run-commands` script language for automated QA.

pub mod canvas;
pub mod clipboard;
pub mod commands;
pub mod files;
pub mod host;
pub mod input;
pub mod layout_job;
pub mod proofing;
pub mod qa;
pub mod render;
pub mod state;

use std::sync::Mutex;

use crate::command::AppCommand;

pub use host::{EditorHost, HostConfig};

/// Commands the document asks the shell to run (context-menu "Font...", "Paragraph...",
/// "Link..." open shell dialogs). One window per process, so one queue per process.
static SHELL_REQUESTS: Mutex<Vec<AppCommand>> = Mutex::new(Vec::new());

/// Ask the shell to run `cmd` on its next frame.
pub fn request_shell(cmd: AppCommand) {
    if let Ok(mut q) = SHELL_REQUESTS.lock() {
        q.push(cmd);
    }
}

/// Commands queued by [`request_shell`] (the shell drains this every frame).
pub fn take_shell_requests() -> Vec<AppCommand> {
    SHELL_REQUESTS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}
