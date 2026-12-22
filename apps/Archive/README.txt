AXENTRA ZIP 0.1.4
Your files, neatly packed.

Windows 10/11 x64. Requires Microsoft Edge WebView2 Evergreen Runtime.
Run AxentraZip.exe from the portable folder, keeping engine/ beside it, or use
the per-user Inno installer. No administrator rights or account required.

FEATURES
- Original Axentra interface; local processing with the unmodified 7-Zip 26.04 engine.
- Create ZIP and 7z; create RAR with a separately installed WinRAR engine.
  Balanced, fast, ultra, or no compression.
- Optional AES-256 encryption. 7z and RAR also encrypt filenames when password protected.
- Open and filter archive listings; select entries; test archive integrity.
- Extract all or selected entries into a new subfolder. Existing files are never merged.
- Native file/folder dialogs, native drag and drop, command-line archive opening.
- Cancellation, verification of newly created archives, and temporary output cleanup.
- Optional Explorer right-click Open in Axentra Zip entry; Open With registration.
  On Windows 11, the classic entry may appear under Show more options.
- Suite-format axentra.app.json manifest for Axentra Command integration.

KEYBOARD
Ctrl+O: open archive. 1: archive browser. 2: create archive.

FIRST VERSION LIMITS
- ZIP/7z creation and RAR extraction use the bundled 7-Zip engine.
- RAR creation requires a separate WinRAR installation under its own license.
- Creation starts a new archive; updating existing archives is not supported.
- Select files from one parent folder, or select their common parent folder.
- Extraction limit: 20 GiB and 100,000 listed entries per archive operation.
- Extraction streams each literal file separately. Solid archives with many entries
  can be slower because the engine may decompress a solid block repeatedly.
- Symbolic links, hard links, junctions, alternate data streams, reserved Windows
  names, ambiguous metadata, and unsafe paths are rejected.
- Duplicate/case-colliding selected paths are rejected. Selecting a directory also
  extracts its child entries.
- Extracted files retain bytes and directory structure. Original permissions,
  timestamps, alternate streams, and other filesystem metadata are not restored.
- Compression and integrity tests show an indeterminate progress indicator.
  Extraction progress advances as individual entries complete.
- New archives are atomically renamed within the chosen output folder, using
  a Windows operation that refuses to replace an existing file.
- Passwords are held in memory and passed as 7-Zip command-line arguments. Processes
  with sufficient access to process command lines may read them. Passwords are not
  intentionally persisted by Axentra Zip; clear the field or close the app after use.
- This build is unsigned and has not been publicly released.

INTEGRATION
The included axentra.app.json follows the suite's manifest layout. It does not
modify a running Axentra Command installation or publish release metadata. Copy
the source to the chosen long-term repository and point source.path at that checkout
when registering it with the suite launcher. There is no background/tray component.

BUILD
Rust/MSVC toolchain, Windows SDK, Node.js for file-based interface state checks,
WebView2 for running the app, and Inno Setup 6.
Run ./build.ps1 from PowerShell. Dependencies are pinned by Cargo.lock; the script
uses the local Cargo cache (--offline). On a fresh development PC, run cargo fetch
--locked first. tools/icon-renderer contains the suite renderer with a new Zip
glyph and lime accent, leaving the original suite artwork untouched.

CHECKS
The build script runs Rust engine/API regression tests and Node-based interface
state checks. These checks do not open an application window. Compression tests
use two threads. installer/test.ps1 compiles a test version with installation and
shortcut paths under tests/scratch and a unique test-only HKCU registry namespace.
It checks fully silent installation, payload hashes, installed-engine round trips,
upgrade, and uninstall. It never launches the normal application window.
Manual interface and standard interactive installer checks remain separate.
The source archive includes libarchive RAR5 compatibility fixtures with attribution
and license text under tests/fixtures; these are not installed with the application.

ENGINE
engine/7z.exe and 7z.dll are the unmodified official x64 7-Zip 26.04 binaries.
The engine may be replaced by a compatible 7-Zip CLI/dll pair. Engine source,
GNU LGPL text, license notices, unRAR terms, and upstream history are included.
See THIRD-PARTY-NOTICES.txt and engine/License.txt.

Upstream binaries: https://github.com/ip7z/7zip/releases/download/26.04/7z2604-x64.exe
Matching source: https://github.com/ip7z/7zip/releases/download/26.04/7z2604-src.tar.xz
Project: https://www.7-zip.org/

RAR CREATION
Axentra Zip detects Rar.exe in the standard Program Files/WinRAR installation
folders. For a custom installation, set AXENTRA_RAR_EXE to the absolute path of
Rar.exe before launching Axentra Zip. ZIP and 7z remain independent of WinRAR.
Select RAR under Create archive. If the engine is missing, the interface explains
the dependency and disables only RAR creation. No RAR binary is bundled.
WinRAR is separately licensed (40-day trial, then purchase required):
https://www.rarlab.com/license.htm
RAR archives use RAR5, non-solid storage, two threads and a 32 MiB dictionary.
Passwords also encrypt headers and must be at most 127 UTF-16 code units to
avoid truncation by the RAR engine. Integrity is checked with bundled 7-Zip
before the new archive is published. Existing output is never replaced.
RAR creation integration test (requires installed WinRAR):
cargo test --locked --offline rar_creation -- --ignored --test-threads=1
