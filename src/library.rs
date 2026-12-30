use crate::{
    clipboard,
    compose::TextSource,
    smart::{self, Destination, Prepared},
};
use anyhow::{Result, ensure};
use chrono::Utc;
use pulse_ui::{
    Latest,
    egui::{ColorImage, Context},
    save,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

pub const CAPACITY: usize = 200;
pub const BUDGET: usize = 64 << 20;
pub const TEXT_LIMIT: usize = 1 << 20;
const ITEM_LIMIT: usize = 18 << 20;

pub fn cutoff(days: u8) -> i64 {
    Utc::now().timestamp() - i64::from(days) * 86400
}

#[derive(Serialize, Deserialize, PartialEq)]
pub enum Content {
    Text(String),
    Files(Vec<String>),
    Image {
        w: u32,
        h: u32,
        #[serde(skip)]
        png: Vec<u8>,
    },
    Snippet(String),
}

impl Content {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) | Self::Snippet(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub at: i64,
    pub pinned: bool,
    pub title: String,
    pub content: Content,
    #[serde(skip)]
    search: String,
    #[serde(skip)]
    pub subtitle: String,
    #[serde(skip)]
    pub size: usize,
    #[serde(skip)]
    pub characters: usize,
}

impl Entry {
    pub fn keep(&self) -> bool {
        self.pinned || matches!(self.content, Content::Snippet(_))
    }
    pub fn available(&self, cutoff: i64) -> bool {
        self.keep() || self.at >= cutoff
    }
    pub fn kind(&self) -> &'static str {
        match self.content {
            Content::Text(_) => "Text",
            Content::Files(_) => "Files",
            Content::Image { .. } => "Image",
            Content::Snippet(_) => "Snippet",
        }
    }
    pub fn matches(&self, page: usize, query: &str) -> bool {
        let visible = match page {
            0 => true,
            1 => self.pinned,
            2 => matches!(self.content, Content::Text(_)),
            3 => matches!(self.content, Content::Image { .. }),
            4 => matches!(self.content, Content::Files(_)),
            _ => matches!(self.content, Content::Snippet(_)),
        };
        visible && (query.is_empty() || self.search.contains(query))
    }
    fn index(&mut self) {
        let when = chrono::DateTime::from_timestamp(self.at, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%d %b, %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        self.subtitle = format!(
            "{}{}    /    {when}",
            if self.pinned { "Pinned   /   " } else { "" },
            self.kind()
        );
        let text = match &self.content {
            Content::Text(text) | Content::Snippet(text) => {
                self.characters = text.chars().count();
                text.as_str()
            }
            Content::Files(files) => &files.join("\n"),
            Content::Image { w, h, .. } => &format!("{w} x {h} PNG"),
        };
        self.search = format!("{}\n{}\n", self.kind(), self.title).to_lowercase();
        self.search.push_str(&text.to_lowercase());
    }
    fn encode(&self) -> Result<Vec<u8>> {
        let mut data = serde_json::to_vec(self)?;
        data.push(b'\n');
        if let Content::Image { png, .. } = &self.content {
            data.extend(png);
        }
        clipboard::protect(&data, true)
    }
    fn decode(data: &[u8]) -> Result<Self> {
        let raw = clipboard::protect(data, false)?;
        let mut parts = raw.splitn(2, |b| *b == b'\n');
        let mut item: Self = serde_json::from_slice(parts.next().unwrap_or_default())?;
        if let Content::Image { png, .. } = &mut item.content {
            *png = parts.next().unwrap_or_default().to_vec();
        }
        item.size = data.len();
        item.index();
        Ok(item)
    }
}

pub enum Command {
    Watch(bool),
    Days(u8),
    Capture,
    Pin(u64),
    Remove(u64),
    Clear,
    Copy(u64),
    CopyCombined(TextSource),
    SmartPreview(Arc<TextSource>, Destination),
    SmartCopy(Arc<TextSource>, Box<Prepared>),
    Save(Option<u64>, String, Option<String>),
    Preview,
    Close,
}
pub enum Update {
    Entries(Vec<Arc<Entry>>, bool, u8),
    Notice(String),
    Preview(u64, Result<ColorImage, String>),
    SmartPreview(Arc<TextSource>, Destination, Result<Box<Prepared>, String>),
}

#[derive(Default)]
struct PreviewRequest {
    selected: Option<u64>,
    queued: bool,
}

pub struct Updates {
    slots: [Arc<Latest<Update>>; 4],
    preview: Mutex<PreviewRequest>,
}

impl Updates {
    pub fn new(ctx: &Context) -> Arc<Self> {
        Arc::new(Self {
            slots: std::array::from_fn(|_| Latest::new(ctx)),
            preview: Mutex::default(),
        })
    }
    pub fn select_preview(&self, tx: &SyncSender<Command>, id: Option<u64>) -> bool {
        let mut request = self.preview.lock().unwrap();
        if request.selected == id {
            return true;
        }
        request.selected = id;
        if id.is_some() && !request.queued {
            if tx.try_send(Command::Preview).is_err() {
                request.selected = None;
                return false;
            }
            request.queued = true;
        }
        true
    }
    fn next_preview(&self) -> Option<u64> {
        let mut request = self.preview.lock().unwrap();
        request.queued = false;
        request.selected
    }
    fn current_preview(&self, id: u64) -> bool {
        let request = self.preview.lock().unwrap();
        !request.queued && request.selected == Some(id)
    }
    fn send(&self, update: Update) {
        let slot = match update {
            Update::Entries(..) => 0,
            Update::Preview(..) => 1,
            Update::Notice(..) => 2,
            Update::SmartPreview(..) => 3,
        };
        self.slots[slot].post(update);
    }
    pub fn drain(&self) -> impl Iterator<Item = Update> + '_ {
        self.slots.iter().filter_map(|slot| slot.take())
    }
}

struct Library {
    dir: PathBuf,
    items: Vec<Arc<Entry>>,
    watch: Option<clipboard::Watch>,
    days: u8,
}

impl Library {
    fn path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("{id}.clip"))
    }
    fn load(&mut self) -> Result<usize> {
        fs::create_dir_all(&self.dir)?;
        let mut skipped = 0;
        for path in fs::read_dir(&self.dir)?.flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|e| e != "clip") {
                continue;
            }
            if let Ok(meta) = path.symlink_metadata()
                && meta.is_file()
                && meta.len() <= ITEM_LIMIT as u64
                && let Ok(bytes) = fs::read(&path)
                && let Ok(item) = Entry::decode(&bytes)
                && self.path(item.id) == path
            {
                self.items.push(Arc::new(item));
            } else {
                skipped += 1;
            }
        }
        self.items.sort_by_key(|x| std::cmp::Reverse((x.at, x.id)));
        self.prune(false)?;
        Ok(skipped)
    }
    fn prune(&mut self, clear: bool) -> Result<()> {
        let cutoff = cutoff(self.days);
        let mut used = self.items.iter().map(|i| i.size).sum::<usize>();
        let mut count = self.items.len();
        let mut remove = Vec::new();
        for item in self.items.iter().rev() {
            if !item.keep() && (clear || item.at < cutoff || count > CAPACITY || used > BUDGET) {
                count -= 1;
                used -= item.size;
                remove.push(item.id);
            }
        }
        for id in remove {
            self.remove(id)?;
        }
        Ok(())
    }
    fn remove(&mut self, id: u64) -> Result<()> {
        if self.items.iter().any(|i| i.id == id) {
            fs::remove_file(self.path(id))?;
            self.items.retain(|i| i.id != id);
        }
        Ok(())
    }
    fn put(&mut self, mut item: Entry) -> Result<()> {
        item.index();
        let bytes = item.encode()?;
        item.size = bytes.len();
        ensure!(
            item.size <= ITEM_LIMIT,
            "This item is too large for the encrypted library."
        );
        let protected = self.items.iter().filter(|i| i.keep() && i.id != item.id);
        ensure!(
            protected.clone().count() < CAPACITY
                && protected.map(|i| i.size).sum::<usize>() + item.size <= BUDGET,
            "History is full. Remove some pins or snippets."
        );
        save(&self.path(item.id), bytes)?;
        self.items.retain(|i| i.id != item.id);
        self.items.insert(0, Arc::new(item));
        self.prune(false)
    }
    fn new_id(&self) -> u64 {
        let mut id = Utc::now().timestamp_micros() as u64;
        while self.path(id).exists() {
            id += 1;
        }
        id
    }
    fn edit(&self, id: u64) -> Result<Entry> {
        Entry::decode(&fs::read(self.path(id))?)
    }
    fn capture(&mut self, content: Content) -> Result<()> {
        let previous = self.items.iter().find(|i| i.content == content);
        let title = previous
            .map(|i| i.title.clone())
            .unwrap_or_else(|| match &content {
                Content::Text(s) | Content::Snippet(s) => s
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(120)
                    .collect(),
                Content::Image { w, h, .. } => format!("Image  {w} x {h}"),
                Content::Files(v) => {
                    let first = Path::new(&v[0])
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    if v.len() > 1 {
                        format!("{first} + {} more", v.len() - 1)
                    } else {
                        first.into_owned()
                    }
                }
            });
        let id = previous.map(|i| i.id).unwrap_or_else(|| self.new_id());
        self.put(Entry {
            id,
            at: Utc::now().timestamp(),
            pinned: previous.is_some_and(|i| i.pinned),
            title,
            content,
            search: String::new(),
            subtitle: String::new(),
            size: 0,
            characters: 0,
        })
    }
    fn prefs(&self) -> Result<()> {
        save(
            &self.dir.join("retention"),
            [u8::from(self.watch.is_some()), self.days],
        )?;
        Ok(())
    }
    fn handle(
        &mut self,
        cmd: Command,
        tx: &SyncSender<Command>,
        updates: &Updates,
        hwnd: isize,
    ) -> Result<bool> {
        match cmd {
            Command::Watch(on) => {
                self.watch = if on {
                    Some(clipboard::Watch::start(tx.clone(), hwnd)?)
                } else {
                    None
                };
                self.prefs()?;
            }
            Command::Days(days) => {
                self.days = days;
                self.prefs()?;
                self.prune(false)?;
            }
            Command::Clear => self.prune(true)?,
            Command::Remove(id) => self.remove(id)?,
            Command::Capture => {
                if let Some(sequence) = self.watch.as_ref().and_then(clipboard::Watch::take)
                    && let Some(content) = clipboard::capture(sequence, hwnd)?
                {
                    self.capture(content)?;
                } else {
                    return Ok(false);
                }
            }
            Command::Pin(id) => {
                let mut entry = self.edit(id)?;
                entry.pinned = !entry.pinned;
                self.put(entry)?;
            }
            Command::Copy(id) => {
                if let Some(item) = self.items.iter().find(|i| i.id == id)
                    && item.available(cutoff(self.days))
                {
                    clipboard::copy(&item.content, hwnd)?;
                    updates.send(Update::Notice("Copied. Paste with Ctrl+V.".into()));
                } else {
                    updates.send(Update::Notice("That item expired or was removed.".into()));
                }
                return Ok(false);
            }
            Command::CopyCombined(source) => {
                let text = source.text(&self.items, cutoff(self.days))?;
                clipboard::copy(&Content::Text(text), hwnd)?;
                updates.send(Update::Notice(
                    "Copied combined text. Paste with Ctrl+V.".into(),
                ));
                return Ok(false);
            }
            Command::SmartPreview(source, destination) => {
                let result = source
                    .text(&self.items, cutoff(self.days))
                    .and_then(|text| smart::prepare(&text, destination))
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                updates.send(Update::SmartPreview(source, destination, result));
                return Ok(false);
            }
            Command::SmartCopy(source, prepared) => {
                source.resolve(&self.items, cutoff(self.days))?;
                clipboard::copy_smart(&prepared, hwnd)?;
                updates.send(Update::Notice(format!(
                    "Copied for {}. Paste with Ctrl+V.",
                    prepared.destination.label()
                )));
                return Ok(false);
            }
            Command::Preview => {
                if let Some(id) = updates.next_preview()
                    && let Some(item) = self.items.iter().find(|i| i.id == id)
                    && let Content::Image { png, .. } = &item.content
                {
                    let pixels = clipboard::picture(true, png)
                        .map(|image| {
                            let pixels = if image.width() > 1400 || image.height() > 1000 {
                                image.thumbnail(1400, 1000).into_rgba8()
                            } else {
                                image.into_rgba8()
                            };
                            let size = [pixels.width() as usize, pixels.height() as usize];
                            ColorImage::from_rgba_unmultiplied(size, &pixels)
                        })
                        .map_err(|e| e.to_string());
                    if updates.current_preview(id) {
                        updates.send(Update::Preview(id, pixels));
                    }
                }
                return Ok(false);
            }
            Command::Save(id, title, body) => {
                ensure!(
                    !title.trim().is_empty() && title.len() <= 512,
                    "Give this item a short name."
                );
                let mut entry = if let Some(id) = id {
                    self.edit(id)?
                } else {
                    Entry {
                        id: self.new_id(),
                        at: Utc::now().timestamp(),
                        title: String::new(),
                        pinned: false,
                        content: Content::Snippet(String::new()),
                        search: String::new(),
                        subtitle: String::new(),
                        size: 0,
                        characters: 0,
                    }
                };
                if let Some(body) = body {
                    ensure!(
                        !body.trim().is_empty() && body.len() <= TEXT_LIMIT && !body.contains('\0'),
                        "Enter up to 1 MiB of text."
                    );
                    entry.content = Content::Snippet(body);
                }
                entry.title = title.trim().into();
                self.put(entry)?;
            }
            Command::Close => return Ok(false),
        }
        Ok(true)
    }
}

pub fn serve(
    dir: PathBuf,
    hwnd: isize,
    tx: SyncSender<Command>,
    rx: Receiver<Command>,
    updates: Arc<Updates>,
) {
    let dir = dir.join("History");
    let prefs = fs::read(dir.join("retention")).unwrap_or_default();
    let days = prefs
        .get(1)
        .copied()
        .filter(|n| matches!(n, 1 | 7 | 30))
        .unwrap_or(7);
    let mut db = Library {
        dir,
        items: Vec::new(),
        watch: None,
        days,
    };
    match db.load() {
        Ok(n) if n > 0 => {
            updates.send(Update::Notice(format!(
                "{n} unreadable entries were left untouched."
            )));
        }
        Err(e) => {
            updates.send(Update::Notice(e.to_string()));
        }
        _ => {}
    }
    if prefs.first() == Some(&1) {
        match clipboard::Watch::start(tx.clone(), hwnd) {
            Ok(watch) => db.watch = Some(watch),
            Err(e) => {
                updates.send(Update::Notice(e.to_string()));
            }
        }
    }
    let mut changed = true;
    let interval = Duration::from_secs(900);
    let mut next = Instant::now() + interval;
    loop {
        if Instant::now() >= next {
            let before = db.items.len();
            if let Err(e) = db.prune(false) {
                updates.send(Update::Notice(e.to_string()));
            }
            changed |= before != db.items.len();
            next = Instant::now() + interval;
        }
        if changed {
            updates.send(Update::Entries(
                db.items.clone(),
                db.watch.is_some(),
                db.days,
            ));
        }
        changed = true;
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Command::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(command) => match db.handle(command, &tx, &updates, hwnd) {
                Err(e) => {
                    updates.send(Update::Notice(e.to_string()));
                }
                Ok(refresh) => changed = refresh,
            },
            Err(mpsc::RecvTimeoutError::Timeout) => changed = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_changes_share_a_wakeup_and_cancel_stale_decodes() {
        let updates = Updates::new(&Context::default());
        let (tx, rx) = mpsc::sync_channel(1);
        for id in [Some(1), Some(2), None, Some(3)] {
            assert!(updates.select_preview(&tx, id));
        }
        assert!(matches!(rx.try_recv(), Ok(Command::Preview)));
        assert_eq!(updates.next_preview(), Some(3));
        assert!(updates.current_preview(3));
        updates.select_preview(&tx, Some(4));
        assert!(!updates.current_preview(3));
        updates.select_preview(&tx, None);
        assert!(matches!(rx.try_recv(), Ok(Command::Preview)));
        assert_eq!(updates.next_preview(), None);
        assert!(!updates.current_preview(4));
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn repeated_text_keeps_its_pin_and_clear_only_forgets_history() {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "Recall-test-{}-{}",
                std::process::id(),
                Utc::now().timestamp_micros()
            ));
        let mut db = Library {
            dir: root.clone(),
            items: Vec::new(),
            watch: None,
            days: 7,
        };
        assert_eq!(db.load().unwrap(), 0);
        db.capture(Content::Text("An example\nline two".into()))
            .unwrap();
        let id = db.items[0].id;
        let mut entry = db.edit(id).unwrap();
        entry.pinned = true;
        db.put(entry).unwrap();
        db.capture(Content::Text("An example\nline two".into()))
            .unwrap();
        assert_eq!(db.items.len(), 1);
        assert!(db.items[0].matches(1, "line two"));
        db.capture(Content::Text("Will expire".into())).unwrap();
        let mut old = db.edit(db.items[0].id).unwrap();
        let path = db.path(old.id);
        old.at -= 2 * 86400;
        db.put(old).unwrap();
        assert!(path.exists());
        db.days = 1;
        db.prune(false).unwrap();
        assert!(!path.exists());
        assert_eq!(db.items.len(), 1);
        db.capture(Content::Files(vec![r"C:\item.txt".into()]))
            .unwrap();
        db.capture(Content::Snippet("Keep me".into())).unwrap();
        db.prune(true).unwrap();
        assert_eq!(db.items.len(), 2);
        assert!(db.items.iter().all(|i| i.keep()));
        for item in db.items {
            fs::remove_file(root.join(format!("{}.clip", item.id))).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
