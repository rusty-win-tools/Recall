<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Recall illustrated with a pinned command, a picture and a file list"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Recall</h1>
<p align="center">Find something you copied earlier, or keep a snippet ready for next time.</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#find-a-copy">Find a copy</a> &middot; <a href="#compose-a-copy">Compose a copy</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#privacy-and-retention">Privacy</a> &middot; <a href="#build-from-source">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Recall/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Recall is a native Rust clipboard library for Windows 10 and 11. Search text,
preview an image or copy a group of files again without retracing your steps
through File Explorer. Everything stays on this PC.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Recall** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the ZIP to a folder and run `Recall.exe`. No setup is required.

The [latest release](https://github.com/rusty-win-tools/Recall/releases/latest) includes standalone executables and checksums.
To verify an MSI, ZIP or EXE, open PowerShell in your download folder and run
`Get-FileHash .\Recall-windows-x64.msi -Algorithm SHA256`, replacing the filename with yours.
Compare the hash with the entry for that filename in `SHA256SUMS.txt` from the same release.

**Capture starts off.** Try **New snippet** first: give a command or a reply a
name, save it, then press Enter to put it on the clipboard. Snippets work even
if you never turn on capture.

## Find a copy

Choose **Enable capture** and copy something in another app. Return to Recall,
type a few words and use the preview to check the match. **All history** searches
labels, text and file paths. Narrow it to **Text**, **Images**, **Files** or
**Snippets** in the sidebar.

Right-click an item to pin it, rename it or remove it. Edit a snippet in place.
Copying restores the full text even when the preview is shortened. File entries
remember paths, not the files themselves, so the originals must still be there.

## Compose a copy

1. Select a text clip or snippet and choose **Add to Compose** or press
   **Ctrl+Space**. Search again or switch filters to add more. The numbers in
   the results follow the order you picked, not the order of the history.
2. Open **Compose** beside search (**Ctrl+J**). Select a row to move it up or
   down or remove it. **Back to results** keeps your picks. **Clear selection**
   only empties Compose.
3. Check the preview with a new line, blank line, space, comma and space, tab
   or no separator. **Copy combined** copies the full text as-is with separators
   between items. For a conversion, open **Smart Paste…** and confirm **Copy
   for…**. It treats the joined text as one document.

Nothing goes to the clipboard until you copy. Compose doesn't rewrite or pin
the originals, or save a new history item. Picks last only for this session;
removed or expired items drop out. If a source changes during Smart Paste,
review the selection again. The combined input must fit in 1 MiB (UTF-8,
including separators), even when the preview is shortened.

## Smart Paste

With a text item or snippet selected, choose **Smart Paste…** or press
**Ctrl+Enter**. Pick a destination and check the preview. **Copy for…** puts
the conversion on the Windows clipboard; switch back to your app and press
**Ctrl+V**. Cancel leaves the clipboard alone. Ordinary **Copy**, Enter and
double-click still copy the original, and the saved item is never rewritten.

| Destination | What gets copied |
| --- | --- |
| Outlook / Word | Windows HTML Format (`CF_HTML`) plus Unicode text. Preview either version. The receiving app controls final styling and may choose plain text. |
| Excel | Just the Markdown tables, including headers but not separator lines, as tab-separated cells. Without a table it uses the existing lines and tabs. Formula-like cells are prefixed with an apostrophe. |
| Markdown | The original markup with Windows line endings. |
| Teams | Compact chat text with bullets and pipe-separated columns. |
| Plain text | Text without Markdown styling, with tabs between table cells. |

For example, save the following as a snippet, choose **Outlook** and paste
into a draft in HTML mode. The product rows become a bordered table:

```markdown
Hi team,

## This week’s products

| Product | Price |
| --- | ---: |
| **Café** | €12 |
| Tea | €9 |

- Order by *Friday*.
```

When **Ctrl+Alt+V** brings Recall forward, Recall uses the previous window’s
executable name to suggest a format for recognized desktop apps. It doesn't
inspect window titles, browser tabs or documents, save this lookup, or send
keystrokes. For web apps, choose manually. Conversions use `pulldown-cmark`
locally. Raw HTML is escaped; links and images contribute their visible text,
not active targets or downloaded content. Preview is approximate and shortened
for long items. For unsupported or unusually complex markup, use **Copy**.

## Shortcuts

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | Bring Recall back while it is running. |
| <kbd>Ctrl</kbd> + <kbd>F</kbd> | Focus search. |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Move through results or the Compose list. |
| <kbd>Enter</kbd> or double-click | Copy the selected history result. |
| <kbd>Ctrl</kbd> + <kbd>Space</kbd> | Add or remove the current result from Compose. |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | Switch between results and Compose. |
| <kbd>Alt</kbd> + <kbd>Up</kbd> / <kbd>Down</kbd> | Move the selected Compose item. |
| <kbd>Delete</kbd> / <kbd>Esc</kbd> in Compose | Remove a pick / return to results. |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Enter</kbd> in Compose | Copy the combined text as-is. |
| <kbd>Ctrl</kbd> + <kbd>Enter</kbd> | Preview Smart Paste for the current text item or the combined copy in Compose. |
| <kbd>Ctrl</kbd> + <kbd>V</kbd> | Paste in the destination app. |
| <kbd>Ctrl</kbd> + <kbd>B</kbd> | Collapse or expand the sidebar. |

## Privacy and retention

Use **Privacy** to pause capture, choose 1, 7 or 30 days of history, or clear
unpinned entries. Closing Recall stops listening. Recall remembers the capture
setting and respects explicit Windows history exclusions, but not every app
marks sensitive copies. Pause capture before copying anything you want to exclude.

Saved items in `%LOCALAPPDATA%\Recall\History` use Windows DPAPI for the current
user. This protects stored data, not access by programs running as you.
Removing an entry does not change the system clipboard or delete an original file.

| Limit | Capacity |
| --- | --- |
| Library | 200 entries, 64 MiB of encrypted storage |
| Text or file list | 1 MiB of text or 256 paths |
| Image | 12 megapixels and 16 MiB of encoded PNG |

Old unpinned history expires first. Pins and snippets survive cleanup; if they
fill the library, remove some manually.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 preview

The optional WinUI 3 interface uses a local Rust engine. It stores its own settings
and Worksets under `%LOCALAPPDATA%\Rusty\Recall.WinUI`. The release downloads
still use the original interface; some features and shortcuts differ.

From the repository root, with the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyRecall.csproj -c Release -r win-x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `RustyRecall.exe` in the build output. Keep `rusty-recall-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

## Build from source

Install [stable Rust](https://rustup.rs) with rustfmt and Clippy, the Visual
Studio C++ desktop tools for your CPU and the Windows SDK. Run `.\release.ps1`
in PowerShell. It checks formatting, runs tests and Clippy, then verifies
the executable and `dist\Recall-windows-<arch>.zip`. The `ui` crate is included.

The default is native. For a cross-build, install the other MSVC libraries
and Rust target, then add `-Architecture arm64` or `-Architecture x64`.
Cross-builds compile tests without running them. GitHub Actions checks pull
requests and `main` on both native architectures. Passing `main` builds publish
a versioned GitHub Release. [Microsoft Store packaging and submission](https://github.com/rusty-win-tools/Recall/blob/main/store/README.md)
are paused.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 8 SDK or newer:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks the packaged executable against the ZIP before writing
the MSI to `dist`.
