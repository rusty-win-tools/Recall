use crate::library::{CAPACITY, Entry, TEXT_LIMIT};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, Weak};

const UNAVAILABLE: &str = "An item changed, expired or was removed. Review the selection again.";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Separator {
    #[default]
    Line,
    Paragraph,
    Space,
    Comma,
    Tab,
    None,
}

impl Separator {
    pub const ALL: [Self; 6] = [
        Self::Line,
        Self::Paragraph,
        Self::Space,
        Self::Comma,
        Self::Tab,
        Self::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "New line",
            Self::Paragraph => "Blank line",
            Self::Space => "Space",
            Self::Comma => "Comma and space",
            Self::Tab => "Tab",
            Self::None => "None",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Line => "\r\n",
            Self::Paragraph => "\r\n\r\n",
            Self::Space => " ",
            Self::Comma => ", ",
            Self::Tab => "\t",
            Self::None => "",
        }
    }
}

#[derive(Default)]
pub struct Compose {
    ids: Vec<u64>,
    pub selected: usize,
    pub separator: Separator,
    pub reveal: bool,
}

impl Compose {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn position(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|&other| other == id)
    }

    pub fn toggle(&mut self, item: &Entry, cutoff: i64) -> Result<()> {
        if let Some(index) = self.position(item.id) {
            self.remove(index);
        } else {
            ensure!(
                item.content.text().is_some(),
                "Choose text or a snippet to add to Compose."
            );
            ensure!(item.available(cutoff), UNAVAILABLE);
            ensure!(self.len() < CAPACITY, "The selection is full.");
            self.selected = self.len();
            self.ids.push(item.id);
            self.reveal = true;
        }
        Ok(())
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.len() {
            self.ids.remove(index);
            if index < self.selected || self.selected == self.len() {
                self.selected = self.selected.saturating_sub(1);
            }
            self.reveal = true;
        }
    }

    pub fn step(&mut self, offset: isize, reorder: bool) {
        let next = self.selected.saturating_add_signed(offset);
        if next < self.len() {
            if reorder {
                self.ids.swap(self.selected, next);
            }
            self.selected = next;
            self.reveal = true;
        }
    }

    pub fn reconcile(&mut self, items: &[Arc<Entry>], cutoff: i64) -> bool {
        let before = self.len();
        for index in (0..before).rev() {
            if !items.iter().any(|item| {
                item.id == self.ids[index]
                    && item.available(cutoff)
                    && item.content.text().is_some()
            }) {
                self.remove(index);
            }
        }
        before != self.len()
    }

    pub fn ordered<'a>(&self, items: &'a [Arc<Entry>]) -> Result<Vec<&'a Arc<Entry>>> {
        self.ids
            .iter()
            .map(|&id| items.iter().find(|item| item.id == id).context(UNAVAILABLE))
            .collect()
    }
}

// A queued preview/copy must refer to the exact versions the user reviewed, without
// holding deleted clips alive or accepting a newer snippet with the same ID.
pub struct TextSource {
    parts: Vec<Weak<Entry>>,
    separator: Separator,
}

impl TextSource {
    pub fn new(parts: &[&Arc<Entry>], separator: Separator) -> Self {
        Self {
            parts: parts.iter().map(|item| Arc::downgrade(item)).collect(),
            separator,
        }
    }

    pub fn resolve<'a>(&self, items: &'a [Arc<Entry>], cutoff: i64) -> Result<Vec<&'a Arc<Entry>>> {
        ensure!(!self.parts.is_empty(), "Select some text first.");
        self.parts
            .iter()
            .map(|part| {
                items
                    .iter()
                    .find(|item| {
                        Arc::as_ptr(item) == part.as_ptr()
                            && item.available(cutoff)
                            && item.content.text().is_some()
                    })
                    .context(UNAVAILABLE)
            })
            .collect()
    }

    pub fn text(&self, items: &[Arc<Entry>], cutoff: i64) -> Result<String> {
        let parts = self.resolve(items, cutoff)?;
        Ok(combine(&parts, self.separator, TEXT_LIMIT)?.0)
    }
}

// Check the full UTF-8 size even when the UI only needs a short, bounded prefix.
pub fn combine(
    parts: &[&Arc<Entry>],
    separator: Separator,
    preview_limit: usize,
) -> Result<(String, usize)> {
    ensure!(!parts.is_empty(), "Select some text first.");
    ensure!(parts.len() <= CAPACITY, "Too many items selected.");
    let mut text = String::new();
    let mut bytes = 0;
    for (index, item) in parts.iter().enumerate() {
        let body = item.content.text().context(UNAVAILABLE)?;
        let between = if index == 0 { "" } else { separator.text() };
        ensure!(
            body.len() + between.len() <= TEXT_LIMIT - bytes,
            "Over 1 MiB including separators. Remove an item or choose a shorter separator."
        );
        ensure!(
            !body.is_empty() && !body.contains('\0'),
            "Cannot combine empty text or text containing a null character."
        );
        for chunk in [between, body] {
            let end = chunk.floor_char_boundary(preview_limit.saturating_sub(bytes));
            text.push_str(&chunk[..end]);
            bytes += chunk.len();
        }
    }
    Ok((text, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Content;

    fn item(id: u64, content: Content) -> Arc<Entry> {
        Arc::new(
            serde_json::from_value(serde_json::json!({
                "id": id, "at": 100, "pinned": false, "title": "Example",
                "content": content
            }))
            .unwrap(),
        )
    }

    #[test]
    fn order_follows_picks_not_history_and_tracks_the_moved_item() {
        let a = item(1, Content::Text("A".into()));
        let b = item(2, Content::Snippet("B".into()));
        let c = item(3, Content::Text("C".into()));
        let mut draft = Compose::default();
        for pick in [&b, &c, &a] {
            draft.toggle(pick, 100).unwrap();
        }
        let history = [c.clone(), a.clone(), b.clone()];
        assert!(!draft.reconcile(&history, 100));
        let joined = |draft: &Compose| {
            TextSource::new(&draft.ordered(&history).unwrap(), Separator::Space)
                .text(&history, 100)
                .unwrap()
        };
        assert_eq!(joined(&draft), "B C A");
        draft.step(1, true);
        draft.step(-1, true);
        assert_eq!(joined(&draft), "B A C");
        draft.remove(draft.selected);
        assert_eq!(joined(&draft), "B C");
        draft.toggle(&b, 100).unwrap();
        draft.toggle(&b, 100).unwrap();
        assert_eq!(joined(&draft), "C B");
    }

    #[test]
    fn preview_is_a_unicode_prefix_of_the_exact_copy_for_each_separator() {
        let a = item(1, Content::Snippet(" Hi\n".into()));
        let b = item(2, Content::Text("茶! ".into()));
        let history = [a, b];
        let parts = [&history[0], &history[1]];
        for (separator, between) in [
            (Separator::Line, "\r\n"),
            (Separator::Paragraph, "\r\n\r\n"),
            (Separator::Space, " "),
            (Separator::Comma, ", "),
            (Separator::Tab, "\t"),
            (Separator::None, ""),
        ] {
            let expected = format!(" Hi\n{between}茶! ");
            let (preview, bytes) = combine(&parts, separator, 5 + between.len()).unwrap();
            assert_eq!(preview, format!(" Hi\n{between}"));
            assert_eq!(bytes, expected.len());
            let copy = TextSource::new(&parts, separator)
                .text(&history, 100)
                .unwrap();
            assert_eq!(copy, expected);
        }
    }

    #[test]
    fn limits_include_separators_and_invalid_items_beyond_the_preview() {
        let a = item(1, Content::Snippet("a".repeat(TEXT_LIMIT - 5)));
        let b = item(2, Content::Text("茶".into()));
        let nul = item(3, Content::Text("a\0b".into()));
        let files = item(4, Content::Files(vec![r"C:\example.txt".into()]));
        let image = item(
            5,
            Content::Image {
                w: 1,
                h: 1,
                png: vec![],
            },
        );
        assert_eq!(
            combine(&[&a, &b], Separator::Line, 10).unwrap().1,
            TEXT_LIMIT
        );
        assert!(combine(&[&a, &b], Separator::Paragraph, 10).is_err());
        assert!(combine(&[], Separator::None, 10).is_err());
        assert!(combine(&[&b; CAPACITY + 1], Separator::None, 10).is_err());
        for invalid in [&nul, &files, &image] {
            assert!(combine(&[&a, invalid], Separator::None, 10).is_err());
        }
        let mut draft = Compose::default();
        assert!(draft.toggle(&files, 100).is_err());
        assert!(draft.toggle(&image, 100).is_err());
        assert_eq!(draft.len(), 0);
    }

    #[test]
    fn removed_expired_or_replaced_sources_invalidate_the_whole_pending_copy() {
        let text = item(1, Content::Text("Transient".into()));
        let snippet = item(2, Content::Snippet("Retained".into()));
        let mut draft = Compose::default();
        draft.toggle(&text, 100).unwrap();
        draft.toggle(&snippet, 100).unwrap();
        let source = TextSource::new(&[&text, &snippet], Separator::Line);
        let history = [text.clone(), snippet.clone()];
        assert!(source.text(&history[..1], 100).is_err());
        assert!(source.text(&history, 101).is_err());
        let edited = [text, item(2, Content::Snippet("Edited".into()))];
        assert!(source.text(&edited, 100).is_err());
        assert!(draft.reconcile(&history, 101));
        let remaining = draft.ordered(&history).unwrap();
        assert_eq!(
            combine(&remaining, Separator::Line, 100).unwrap().0,
            "Retained"
        );
        assert!(draft.reconcile(&[], 101));
        assert_eq!(draft.len(), 0);
    }
}
