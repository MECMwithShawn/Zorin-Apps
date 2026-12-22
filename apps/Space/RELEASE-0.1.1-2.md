# Axentra Space 0.1.1-2

The launcher and title strip share a mint glass treemap icon, supplied as a 256 px PNG and a scalable SVG. The native window follows LLM Manager’s Inter typography, dark panels and custom window controls.

The summary separates the scan target’s allocated bytes from the capacity of its filesystem. The resizable folder tree and file-type table show size and share. Clicking a treemap tile reveals its path and selects the corresponding row. Both tables draw only the visible rows. The map uses one GPU texture, waits for resizing to settle before rebuilding it, and uses a CPU pixel lookup for selection.

Trash opens a blocking confirmation with the exact target path. After `gio trash` succeeds, the tree and extension totals update, including hard-link allocations. Linux filenames retain their original bytes through confirmation and execution.

## Verification

- All three tests passed with `cargo test --release --offline`.
- The before and after screenshots show the same 1280 × 850 view of a 307,658-file `/usr` scan, with `/usr/share` selected.
- The extracted package scanned 1,000,000 nonempty files across 1,000 directories and 10 extensions, representing 5.6 GiB allocated. On a warm filesystem cache the app reported a 0.2 s scan. Peak process memory through the first render was 384 MiB. Selecting a tile revealed the correct file in the tree.
- In a private GIO Trash, cancelling preserved the file. Confirming moved it, and restoring an ordinary filename recovered the original name and content hash. A failed move left the scan entry intact.
- The app also trashed the intended non-UTF-8 file and preserved its valid UTF-8 lookalike. During restoration, this host’s GIO command returned the original content but spelled the invalid byte as the literal characters `\xff`.
- Window dragging, maximizing, restoring and edge resizing were exercised on private X11 and nested Weston Wayland displays with software rendering. Testing the installed launcher, the live GNOME session and hardware rendering remains outside this run.

The package was built with `packaging/build-deb.sh 2 ../space-linux` and inspected by extraction. Its SHA-256 is `6e059eab959718fbfcfbbaf50d6db5482a11d5f55dee4416aff9c7edf41be1a3`.
