# Changelog

## 0.3.8

- New app icon from the Axentra Glass + Precision icon kit (Axentra-Software/Icon-Kit): a coral folded document
  with the Axentra mark, for the program, window, taskbar, installers and Add/Remove Programs. The installer's
  icon preview is redrawn from it (it still showed the previous icon).
- The Glossy PDF file icon is now the default (installer page and the MSI's PDFICON).

## 0.3.7

- Tray icon: Axentra PDF has a system tray icon (open, Open File, recent files, exit). While Axentra Command
  groups the suite's tray icons it hides its own and appears in Command's menu instead.
- One window: opening another PDF while Axentra PDF runs opens it as a tab in the running window. Command and
  scripts can send `--show`, `--open` (the Open dialog) and `--exit` to the running copy.
- Blue accent to match the rest of the Axentra suite (was teal-green): the File page sidebar, the selected
  ribbon tab and buttons, page thumbnails, selection boxes, the form field editor and report headings.
- The installer asks before removing another copy of Axentra PDF (a per-user or MSI install), and the removal
  shows its own progress; unattended installs never remove other software.

## 0.3.6

- New app icon: the Axentra suite "pdf" icon (Ghost style) for the program, window and taskbar, Start menu,
  Setup.exe, the MSI and Add/Remove Programs, the .deb/AppImage, and the installer's "Axentra app icon"
  choice for PDF files. PDF documents keep their own Flat/Glossy file icons.
