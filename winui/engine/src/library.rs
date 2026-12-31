use crate::clipboard;
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const CAPACITY: usize = 200;
pub const TEXT_LIMIT: usize = 1 << 20;
const BUDGET: usize = 64 << 20;
const ITEM_LIMIT: usize = 18 << 20;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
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
            Self::Text(s) | Self::Snippet(s) => Some(s),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) => "Text",
            Self::Files(_) => "Files",
            Self::Image { .. } => "Image",
            Self::Snippet(_) => "Snippet",
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Text(s) | Self::Snippet(s) => s
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect(),
            Self::Files(paths) => {
                let first = Path::new(&paths[0])
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                if paths.len() > 1 {
                    format!("{first} + {} more", paths.len() - 1)
                } else {
                    first.into_owned()
                }
            }
            Self::Image { w, h, .. } => format!("Image · {w} × {h}"),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    #[serde(default)]
    pub revision: u64,
    pub at: i64,
    pub pinned: bool,
    pub title: String,
    pub content: Content,
    #[serde(skip)]
    size: usize,
    #[serde(skip)]
    search: String,
}

impl Entry {
    pub fn keep(&self) -> bool {
        self.pinned || matches!(self.content, Content::Snippet(_))
    }

    pub fn available(&self, cutoff: i64) -> bool {
        self.keep() || self.at >= cutoff
    }

    pub fn matches(&self, filter: &str, query: &str) -> bool {
        let included = match filter {
            "All" => true,
            "Pinned" => self.pinned,
            kind => kind == self.content.kind(),
        };
        included && self.search.contains(query)
    }

    fn index(&mut self, size: usize) {
        self.size = size;
        let terms = match &self.content {
            Content::Files(paths) => paths.join("\n"),
            Content::Image { w, h, .. } => format!("{w} x {h} PNG"),
            c => c.text().unwrap_or_default().to_owned(),
        };
        self.search = format!("{}\n{}\n{terms}", self.content.kind(), self.title).to_lowercase();
    }

    fn encrypt(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(self)?;
        bytes.push(b'\n');
        if let Content::Image { png, .. } = &self.content {
            bytes.extend_from_slice(png);
        }
        ensure!(bytes.len() <= ITEM_LIMIT, "This item is too large to save.");
        clipboard::protect(&bytes, true)
    }

    fn decrypt(bytes: &[u8]) -> Result<Self> {
        let raw = clipboard::protect(bytes, false)?;
        let mut parts = raw.splitn(2, |b| *b == b'\n');
        let mut entry: Self = serde_json::from_slice(parts.next().unwrap_or_default())?;
        if let Content::Image { png, .. } = &mut entry.content {
            *png = parts.next().unwrap_or_default().to_owned();
        }
        entry.index(bytes.len());
        Ok(entry)
    }
}

pub struct Library {
    dir: PathBuf,
    _lock: File,
    pub entries: Vec<Arc<Entry>>,
    pub days: u8,
    pub unreadable: usize,
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let pending = path.with_added_extension(format!("{}.pending", std::process::id()));
    let mut file = File::create_new(&pending)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    Ok(result?)
}

impl Library {
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("library.lock"))?;
        lock.try_lock()
            .context("Close the other Recall preview before opening this library.")?;
        let days = match fs::read(dir.join("retention")) {
            Ok(bytes) => bytes
                .first()
                .copied()
                .filter(|n| matches!(n, 1 | 7 | 30))
                .context("Invalid retention setting.")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 7,
            Err(error) => return Err(error.into()),
        };
        let mut db = Self {
            dir,
            _lock: lock,
            entries: Vec::new(),
            days,
            unreadable: 0,
        };
        for file in fs::read_dir(&db.dir)? {
            let path = file?.path();
            if path.extension().is_none_or(|ext| ext != "clip") {
                continue;
            }
            if let Ok(meta) = path.symlink_metadata()
                && meta.is_file()
                && meta.len() <= ITEM_LIMIT as u64
                && let Ok(data) = fs::read(&path)
                && let Ok(entry) = Entry::decrypt(&data)
                && path == db.path(entry.id)
            {
                db.entries.push(Arc::new(entry));
            } else {
                db.unreadable += 1;
            }
        }
        db.entries
            .sort_by_key(|entry| Reverse((entry.at, entry.id)));
        db.prune(false)?;
        Ok(db)
    }

    fn path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("{id}.clip"))
    }

    pub fn set_days(&mut self, days: u8) -> Result<()> {
        ensure!(matches!(days, 1 | 7 | 30), "Choose 1, 7 or 30 days.");
        replace(&self.dir.join("retention"), &[days])?;
        self.days = days;
        self.prune(false)
    }

    pub fn cutoff(&self) -> i64 {
        Utc::now().timestamp() - i64::from(self.days) * 86400
    }

    pub fn prune(&mut self, clear: bool) -> Result<()> {
        let cutoff = self.cutoff();
        let mut bytes: usize = self.entries.iter().map(|e| e.size).sum();
        for index in (0..self.entries.len()).rev() {
            let item = &self.entries[index];
            if !item.keep()
                && (clear || item.at < cutoff || bytes > BUDGET || self.entries.len() > CAPACITY)
            {
                bytes -= item.size;
                self.remove(item.id)?;
            }
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<()> {
        let index = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .context("That item is no longer available.")?;
        fs::remove_file(self.path(id))?;
        self.entries.remove(index);
        Ok(())
    }

    pub fn resolve(&self, id: u64, revision: u64) -> Result<&Arc<Entry>> {
        let cutoff = self.cutoff();
        self.entries
            .iter()
            .find(|e| e.id == id && e.revision == revision && e.available(cutoff))
            .context("An item changed, expired or was removed. Review your selection again.")
    }

    pub fn create(&self, content: Content) -> Result<Entry> {
        let mut id = Utc::now().timestamp_micros() as u64;
        while self.path(id).try_exists()? {
            id += 1;
        }
        Ok(Entry {
            id,
            revision: 0,
            at: Utc::now().timestamp(),
            title: content.label(),
            pinned: false,
            content,
            size: 0,
            search: String::new(),
        })
    }

    pub fn capture(&mut self, content: Content) -> Result<u64> {
        let mut entry = if let Some(existing) = self.entries.iter().find(|e| e.content == content) {
            (**existing).clone()
        } else {
            self.create(content)?
        };
        entry.at = Utc::now().timestamp();
        self.put(entry)
    }

    pub fn put(&mut self, mut entry: Entry) -> Result<u64> {
        entry.revision = entry
            .revision
            .checked_add(1)
            .context("Could not update the item.")?;
        let bytes = entry.encrypt()?;
        ensure!(
            bytes.len() <= ITEM_LIMIT,
            "This item is too large for the encrypted library."
        );
        let id = entry.id;
        let kept = self.entries.iter().filter(|e| e.id != id && e.keep());
        ensure!(
            kept.clone().count() < CAPACITY
                && kept.map(|e| e.size).sum::<usize>() + bytes.len() <= BUDGET,
            "History is full. Remove a pin or snippet to make space."
        );
        entry.index(bytes.len());
        replace(&self.path(id), &bytes)?;
        self.entries.retain(|e| e.id != id);
        self.entries.insert(0, Arc::new(entry));
        self.prune(false)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_deduplicate_keep_labels_and_remove_only_unprotected_history() -> Result<()> {
        let dir = std::env::current_dir()?.join("target").join(format!(
            "recall-fixture-{}-{}",
            std::process::id(),
            Utc::now().timestamp_micros()
        ));
        let mut db = Library::open(dir.clone())?;
        let content = Content::Text("line one\nCafé".into());
        let id = db.capture(content.clone())?;
        let mut pinned = (**db.resolve(id, 1)?).clone();
        pinned.title = "Reference".into();
        pinned.pinned = true;
        db.put(pinned)?;
        assert_eq!(db.capture(content)?, id);
        assert!(db.resolve(id, 1).is_err());
        assert_eq!(db.entries.len(), 1);
        assert!(db.entries[0].matches("Pinned", "café"));
        let mut old = db.create(Content::Text("Old".into()))?;
        old.at -= 2 * 86400;
        db.put(old)?;
        db.set_days(1)?;
        assert_eq!(db.entries.len(), 1);
        db.capture(Content::Files(vec![r"C:\test.txt".into()]))?;
        db.capture(Content::Snippet("Permanent".into()))?;
        db.prune(true)?;
        drop(db);
        let db = Library::open(dir.clone())?;
        assert_eq!(db.days, 1);
        assert_eq!(db.entries.len(), 2);
        assert_eq!(db.resolve(id, 3)?.title, "Reference");
        assert!(db.entries.iter().any(|e| e.matches("Snippet", "permanent")));
        drop(db);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
