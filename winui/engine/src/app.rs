use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusty_recall_engine::{
    Command, Content, clipboard,
    compose::{self, Separator},
    library::{CAPACITY, Entry, Library, TEXT_LIMIT},
    smart::{self, Destination},
};
use serde_json::{Value, json};
use std::{
    io::Cursor,
    path::Path,
    sync::{Arc, mpsc},
};

struct Session {
    hwnd: isize,
    listener: clipboard::Watch,
    changes: mpsc::Receiver<Command>,
}

#[derive(Default)]
pub struct Engine {
    library: Option<Library>,
    capture: Option<Session>,
}

fn hwnd(request: &Value) -> Result<isize> {
    let value = request["hwnd"].as_i64().context("No clipboard owner.")?;
    ensure!(value != 0, "The clipboard window is closed.");
    Ok(value.try_into()?)
}

fn resolve<'a>(db: &'a Library, item: &Value) -> Result<&'a Arc<Entry>> {
    db.resolve(
        item["id"].as_u64().context("Select an item.")?,
        item["revision"]
            .as_u64()
            .context("Refresh the selection.")?,
    )
}

fn excerpt(text: &str) -> String {
    if text.len() <= 8192 {
        text.to_owned()
    } else {
        format!(
            "{}\n… (preview shortened)",
            &text[..text.floor_char_boundary(8192)]
        )
    }
}

fn detail(entry: &Entry) -> Result<Value> {
    Ok(match &entry.content {
        Content::Files(paths) => {
            json!({"text": excerpt(&paths.join("\r\n")), "info": format!("{} paths · originals required", paths.len())})
        }
        Content::Image { png, w, h } => {
            let mut out = Cursor::new(Vec::new());
            clipboard::picture(true, png)?
                .thumbnail(720, 480)
                .write_to(&mut out, image::ImageFormat::Png)?;
            json!({"png": STANDARD.encode(out.into_inner()), "info": format!("{w} × {h} PNG")})
        }
        Content::Snippet(s) | Content::Text(s) => {
            json!({"text": excerpt(s), "info": format!("{} characters", s.chars().count())})
        }
    })
}

fn save(db: &mut Library, request: &Value) -> Result<u64> {
    let title = request["title"].as_str().unwrap_or_default().trim();
    ensure!(
        !title.is_empty() && title.len() <= 512 && !title.chars().any(char::is_control),
        "Enter a short name, without line breaks."
    );
    let mut entry = if request["item"].is_null() {
        db.create(Content::Snippet(String::new()))?
    } else {
        (**resolve(db, &request["item"])?).clone()
    };
    if let Content::Snippet(text) = &mut entry.content {
        let body = request["body"].as_str().context("Enter snippet text.")?;
        ensure!(
            !body.trim().is_empty() && body.len() <= TEXT_LIMIT && !body.contains('\0'),
            "Enter up to 1 MiB of text."
        );
        *text = body.to_owned();
    }
    entry.title = title.to_owned();
    db.put(entry)
}

fn check_paths(paths: &[String]) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};

    ensure!(
        (1..=256).contains(&paths.len()),
        "Choose 1–256 files or folders."
    );
    for path in paths {
        let p = Path::new(path);
        ensure!(
            crate::store::local(p) && !path.split(['\\', '/']).any(|s| s.ends_with(['.', ' '])),
            "Choose ordinary absolute drive paths without traversal."
        );
        let root = [path.as_bytes()[0] as u16, 58, 92, 0];
        ensure!(
            matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3),
            "Choose files on a local drive."
        );
        for part in p.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let info = part
                .symlink_metadata()
                .context("One or more original paths are unavailable.")?;
            ensure!(
                info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                    && (info.is_dir() || info.is_file()),
                "Choose local copies without links, junctions or placeholders."
            );
        }
    }
    Ok(())
}

fn formatted_preview(blocks: &[smart::Block]) -> Value {
    let mut lines = Vec::new();
    let mut remaining = 8192usize;
    let mut runs = 0;
    let mut append = |line: &smart::Line, cell: bool| {
        let mut spans = Vec::new();
        for run in &line.runs {
            if remaining == 0 || runs == 256 {
                return false;
            }
            let len = run.text.floor_char_boundary(run.text.len().min(remaining));
            remaining -= len;
            runs += 1;
            spans.push(json!({"text": &run.text[..len], "bold": run.bold, "italic": run.italic, "code": run.code}));
            if len < run.text.len() {
                remaining = 0;
                break;
            }
        }
        lines.push(json!({"heading":line.heading, "bullet":line.bullet,"spans":spans,"cell":cell}));
        lines.len() < 100 && remaining > 0
    };
    let complete = blocks.iter().all(|block| match block {
        smart::Block::Text(line) => append(line, false),
        smart::Block::Table(rows) => rows
            .iter()
            .all(|row| row.iter().enumerate().all(|(i, line)| append(line, i != 0))),
    });
    json!({"lines":lines, "shortened": !complete})
}

fn combined(db: &Library, request: &Value) -> Result<Value> {
    let refs = request["items"].as_array().context("Choose text items.")?;
    ensure!(refs.len() <= CAPACITY, "Too many items.");
    let parts = refs
        .iter()
        .map(|item| resolve(db, item))
        .collect::<Result<Vec<_>>>()?;
    let separator = Separator::ALL
        .into_iter()
        .find(|s| Some(s.label()) == request["separator"].as_str())
        .context("Choose a separator.")?;
    let (text, _) = compose::combine(&parts, separator, TEXT_LIMIT)?;
    let write = request["op"] == "copyText";
    if request["destination"] == "Original" {
        if write {
            clipboard::copy(&Content::Text(text), hwnd(request)?)?;
            return Ok(Value::Null);
        }
        return Ok(
            json!({"text": excerpt(&text), "info": format!("{} bytes · original text", text.len())}),
        );
    }
    let destination = Destination::ALL
        .into_iter()
        .find(|d| Some(d.label()) == request["destination"].as_str())
        .context("Choose a destination.")?;
    let prepared = smart::prepare(&text, destination)?;
    if write {
        ensure!(request["confirmed"] == true, "Review Smart Paste first.");
        clipboard::copy_smart(&prepared, hwnd(request)?)?;
        return Ok(Value::Null);
    }
    let info = if prepared.html.is_some() {
        "Formatted HTML + text · approximate preview"
    } else if prepared.tables_only {
        "Tables only · tab-separated cells"
    } else {
        "Unicode text"
    };
    let formatted = prepared
        .html
        .as_ref()
        .map(|_| formatted_preview(&prepared.preview));
    Ok(json!({"text": excerpt(&prepared.plain), "info": info, "formatted": formatted}))
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"].as_str().context("Choose a command.")?;
        if op == "watch" && request["enabled"] == false {
            self.capture = None;
            return Ok(json!(false));
        }
        if op == "suggest" {
            ensure!(
                request["requested"] == true,
                "App-based suggestions are disabled."
            );
            return Ok(json!(
                Destination::from_window(hwnd(request)?).map(Destination::label)
            ));
        }
        if op == "watch" {
            ensure!(
                request["enabled"] == true && request["confirmed"] == true,
                "Confirm clipboard capture for this session first."
            );
        }
        if op == "reviewPaths" {
            let paths: Vec<String> = serde_json::from_value(request["paths"].clone())?;
            check_paths(&paths)?;
            return Ok(json!(paths));
        }
        if self.library.is_none() {
            self.library = Some(Library::open(crate::data_dir()?.join("History"))?);
        }
        let db = self.library.as_mut().context("Library unavailable.")?;
        let count = db.entries.len();
        db.prune(false)?;
        let item = &request["item"];
        match op {
            "watch" => {
                let hwnd = hwnd(request)?;
                let (tx, changes) = mpsc::sync_channel(1);
                self.capture = Some(Session {
                    hwnd,
                    listener: clipboard::Watch::start(tx, hwnd)?,
                    changes,
                });
                Ok(json!(true))
            }
            "poll" => {
                if let Some(watch) = &self.capture
                    && let Ok(Command::Capture) = watch.changes.try_recv()
                    && let Some(sequence) = watch.listener.take()
                    && let Some(content) = clipboard::capture(sequence, watch.hwnd)?
                {
                    db.capture(content)?;
                    return Ok(json!(true));
                }
                Ok(json!(count != db.entries.len()))
            }
            "list" => {
                let query = request["query"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                let filter = request["filter"].as_str().unwrap_or("All");
                let rows = db.entries.iter().map(|entry| json!({
                    "id": entry.id, "revision": entry.revision, "at": entry.at, "title": entry.title,
                    "kind": entry.content.kind(), "pinned": entry.pinned, "visible": entry.matches(filter, &query)
                })).collect::<Vec<_>>();
                Ok(
                    json!({"items": rows, "watching": self.capture.is_some(), "days": db.days,
                    "unreadable": db.unreadable, "separators": Separator::ALL.map(Separator::label),
                    "destinations": Destination::ALL.map(Destination::label)}),
                )
            }
            "detail" => detail(resolve(db, item)?),
            "snippet" => match &resolve(db, item)?.content {
                Content::Snippet(text) => Ok(json!(text)),
                _ => bail!("Only snippets are editable."),
            },
            "save" => Ok(json!(save(db, request)?)),
            "savePaths" => {
                ensure!(
                    request["confirmed"] == true,
                    "Review the selected paths first."
                );
                let paths: Vec<String> = serde_json::from_value(request["paths"].clone())?;
                check_paths(&paths)?;
                Ok(json!(db.capture(Content::Files(paths))?))
            }
            "pin" => {
                let mut entry = (**resolve(db, item)?).clone();
                entry.pinned = !entry.pinned;
                Ok(json!(db.put(entry)?))
            }
            "remove" => {
                db.remove(resolve(db, item)?.id)?;
                Ok(Value::Null)
            }
            "clear" => {
                db.prune(true)?;
                Ok(Value::Null)
            }
            "days" => {
                db.set_days(serde_json::from_value(request["days"].clone())?)?;
                Ok(Value::Null)
            }
            "copy" => {
                let entry = resolve(db, item)?;
                if let Content::Files(paths) = &entry.content {
                    check_paths(paths)?;
                }
                clipboard::copy(&entry.content, hwnd(request)?)?;
                Ok(Value::Null)
            }
            "prepare" | "copyText" => combined(db, request),
            _ => bail!("Unknown library command."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestion_and_capture_require_separate_consent() {
        let mut engine = Engine::default();
        assert!(engine.handle(&json!({"op":"suggest","hwnd":1})).is_err());
        assert!(
            engine
                .handle(&json!({"op":"watch","enabled":true,"hwnd":1}))
                .is_err()
        );
        assert!(engine.capture.is_none() && engine.library.is_none());
    }

    #[test]
    fn invalid_handoff_rejected_before_library_is_opened() {
        let mut engine = Engine::default();
        for paths in [
            vec![],
            vec![r"..\note"],
            vec![r"\\server\share"],
            vec![r"C:\..\note"],
            vec![r"C:\note:stream"],
            vec!["test"; 257],
        ] {
            assert!(
                engine
                    .handle(&json!({"op":"reviewPaths","paths":paths}))
                    .is_err()
            );
        }
        assert!(engine.library.is_none());
    }

    #[test]
    fn safe_preview_keeps_styles_but_never_carries_link_targets() -> Result<()> {
        let rich = smart::prepare(
            "**Title** [notes](https://example.invalid)",
            Destination::Word,
        )?;
        let preview = formatted_preview(&rich.preview);
        assert_eq!(preview["lines"][0]["spans"][0]["bold"], true);
        assert!(preview.to_string().contains("notes"));
        assert!(!preview.to_string().contains("example.invalid"));
        Ok(())
    }

    #[test]
    fn snippet_edits_invalidate_previous_combined_copy_and_do_not_start_capture() -> Result<()> {
        let dir = std::env::current_dir()?.join("target").join(format!(
            "compose-fixture-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        let mut engine = Engine {
            library: Some(Library::open(dir.clone())?),
            capture: None,
        };
        let a = engine.handle(&json!({"op":"save", "title":"One", "body":"**A**"}))?;
        let b = engine.handle(&json!({"op":"save", "title":"Two", "body":"茶"}))?;
        let list = engine.handle(&json!({"op":"list", "query":"茶"}))?;
        assert_eq!(list["watching"], false);
        assert_eq!(list["items"][0]["visible"], true);
        assert_eq!(list["items"][1]["visible"], false);
        let mut preview = json!({"op":"prepare","items":[{"id":b,"revision":1},{"id":a,"revision":1}],
            "separator":"Comma and space","destination":"Plain text"});
        assert_eq!(engine.handle(&preview)?["text"], "茶, A");
        engine.handle(
            &json!({"op":"save","item":{"id":a,"revision":1},"title":"One","body":"Changed"}),
        )?;
        preview["op"] = json!("copyText");
        assert!(
            engine
                .handle(&preview)
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
        assert!(
            engine
                .handle(&json!({"op":"save","title":"Three","body":" \0 "}))
                .is_err()
        );
        drop(engine);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
