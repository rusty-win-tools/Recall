<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Recall illustrated with a pinned command, a picture and a file list"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Recall</h1>
<p align="center">Find something you copied earlier, or keep a snippet ready for next time.</p>
<p align="center"><a href="https://github.com/rusty-win-tools/Recall/releases/latest">Windows downloads</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#privacy-and-retention">Privacy</a> &middot; <a href="#build-from-source">Build</a></p>

Recall is a native Rust clipboard library for Windows 10 and 11. Search text,
preview an image or copy a group of files again without retracing your steps
through File Explorer. Everything stays on this PC.

## Get Recall

Sign in with repository access and download the portable ZIP for
[Intel or AMD (x64)](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-x64.zip)
or [Windows on Arm (ARM64)](https://github.com/rusty-win-tools/Recall/releases/latest/download/Recall-windows-arm64.zip).
Extract it and open `Recall.exe`. The [latest release](https://github.com/rusty-win-tools/Recall/releases/latest)
also includes standalone executables and `SHA256SUMS.txt`.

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
| <kbd>Up</kbd> / <kbd>Down</kbd> | Move through the matches. |
| <kbd>Enter</kbd> or double-click | Copy the selected item. |
| <kbd>Ctrl</kbd> + <kbd>Enter</kbd> | Preview Smart Paste for text or snippets. |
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
use the same verified binaries.
