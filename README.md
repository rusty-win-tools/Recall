# Recall

A local clipboard library for Windows 10/11 x64. Open `Recall.exe`, choose **Enable capture**, then copy text, an image or files in another application. **Ctrl+Alt+V** returns to Recall while it is running. Use **Ctrl+F** to search names, text and paths, arrows to select, and Enter or double-click to copy. Paste in the receiving app with **Ctrl+V**. Right-click an entry to pin, rename or remove it.

**New snippet** works even with capture off. Privacy controls the saved capture preference, retention (1, 7 or 30 days), and clearing unpinned history. Closing the app stops listening. **Ctrl+B** toggles the icon rail.

## What is stored

The library is stored under `%LOCALAPPDATA%\Recall\History` using Windows per-user DPAPI. This protects data at rest, not against programs running as you. File entries are paths, not copies of files. Removing an entry does not change the system clipboard. Capture starts off; pause before copying sensitive material. Explicit Windows history exclusions are respected, but not every app sets them.

Limits: 200 entries, 64 MiB encrypted storage, 1 MiB text, 256 paths, 12 megapixels and 16 MiB encoded PNG per image. Old unpinned history expires first. Pins and snippets are never automatically deleted; remove some if the library is full.

## Build

Use stable Rust (MSVC x64), Visual Studio C++ Build Tools and a Windows SDK. From this repository run `.\release.ps1` in PowerShell. It checks formatting, runs tests and Clippy, then builds and verifies `dist\Recall-windows-x64.zip`. The tokenized `ui` crate is included; no other application is needed.
