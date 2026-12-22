# Tray wakeup correction

Tray and menu callbacks now forward their events through Tao's event-loop proxy. Polling crossbeam receivers only during other window events could leave Open/Exit unhandled while the window was hidden and the loop was waiting. The existing action handlers still run on the UI thread.

## Validation on Zorin Wayland — 2026-10-21

Applied the same change to an isolated copy of the locally installed 0.1.16 source; existing uncommitted source work was preserved. Its locked release build passed and 27 tests passed (one rendering utility intentionally ignored).

A separate temporary Command profile, with startup apps disabled and tray grouping off, passed these real StatusNotifier/dbusmenu checks:

1. Launch with `--background`; tray registers.
2. Invoke **Open Axentra Command** while no window is visible; window opens.
3. Close the window; process and tray remain.
4. Invoke **Open Axentra Command** again; window reopens.
5. Invoke **Exit**; process exits successfully.

Installed the tested 0.1.16 binary as a per-user override, preserving the system package. The per-user desktop entry and Axentra Command manifest point to that binary. Enabled the existing XDG autostart mechanism with `--background`; no root daemon or lingering user service is needed for a graphical tray app. A future package carrying this fix can replace the user override.

The repository snapshot is 0.1.11; it receives the same narrow event-routing fix without overwriting the separate local Linux migration work. A compile check of that snapshot is recorded in the PR. Actual sign-out/login and suspend checks are deferred.
