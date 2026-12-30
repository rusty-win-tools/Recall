use crate::{
    compose::TextSource,
    library::{Command, Entry},
    smart::{Block, Destination, Line, Prepared},
};
use pulse_ui::{self as p, egui::*};
use std::sync::{Arc, mpsc::SyncSender};

pub struct SmartDialog {
    source: Arc<TextSource>,
    suggestion: Option<Destination>,
    destination: Destination,
    response: Option<Result<Box<Prepared>, String>>,
    fallback: bool,
}

impl SmartDialog {
    pub fn new(
        source: TextSource,
        suggestion: Option<Destination>,
        tx: &SyncSender<Command>,
    ) -> Self {
        let mut dialog = Self {
            source: Arc::new(source),
            suggestion,
            destination: suggestion.unwrap_or(Destination::Plain),
            response: None,
            fallback: false,
        };
        dialog.request(tx);
        dialog
    }

    fn request(&mut self, tx: &SyncSender<Command>) {
        self.fallback = false;
        self.response = tx
            .try_send(Command::SmartPreview(self.source.clone(), self.destination))
            .err()
            .map(|_| Err("Library busy. Choose a format again.".into()));
    }

    pub fn current(&self, items: &[Arc<Entry>], cutoff: i64) -> bool {
        self.source.resolve(items, cutoff).is_ok()
    }

    pub fn receive(
        &mut self,
        source: &Arc<TextSource>,
        destination: Destination,
        result: Result<Box<Prepared>, String>,
    ) {
        if Arc::ptr_eq(&self.source, source) && self.destination == destination {
            self.response = Some(result);
        }
    }

    fn copy(&mut self, tx: &SyncSender<Command>) -> bool {
        let Some(Ok(data)) = self.response.take() else {
            return false;
        };
        if tx
            .try_send(Command::SmartCopy(self.source.clone(), data))
            .is_ok()
        {
            return true;
        }
        self.response = Some(Err("Library busy. Try the preview again.".into()));
        false
    }

    pub fn show(&mut self, ui: &mut Ui, t: p::Palette, tx: &SyncSender<Command>) -> bool {
        ui.set_width((ui.ctx().content_rect().width() - 100.).clamp(380., 650.));
        let previous = self.destination;
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("destination")
                .selected_text(self.destination.label())
                .show_ui(ui, |ui| {
                    for dest in Destination::ALL {
                        ui.selectable_value(&mut self.destination, dest, dest.label());
                    }
                });
            let caption = match self.suggestion {
                Some(app) => format!("Suggested from Ctrl+Alt+V: {}", app.label()),
                None => "Choose the app you’ll paste into.".into(),
            };
            ui.label(p::small(t, caption));
        });
        if previous != self.destination {
            self.request(tx);
        }
        match &self.response {
            Some(Ok(data)) => {
                let caption = match data.destination {
                    Destination::Outlook | Destination::Word => {
                        "Formatted HTML and a plain-text fallback."
                    }
                    Destination::Excel if data.tables_only => {
                        "Only tables · Tab-separated cells. Formula-like text gets an apostrophe."
                    }
                    Destination::Excel => {
                        "No Markdown table · Keeping text rows and tabs. Formula-like text gets an apostrophe."
                    }
                    Destination::Markdown => "Original text, including Markdown markers.",
                    Destination::Teams => {
                        "Compact chat text with bullets and pipe-separated columns."
                    }
                    Destination::Plain => "Text without Markdown styling.",
                };
                ui.label(p::small(t, caption));
                ui.horizontal(|ui| {
                    ui.label(p::section("Preview"));
                    if data.html.is_some() {
                        ui.checkbox(&mut self.fallback, "Show plain-text fallback");
                    }
                });
                Frame::NONE
                    .inner_margin(12.)
                    .fill(t.base)
                    .corner_radius(8)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ScrollArea::vertical()
                            .id_salt(("smart", data.destination.label(), self.fallback))
                            .max_height((ui.ctx().content_rect().height() - 330.).clamp(110., 440.))
                            .show(ui, |ui| preview(ui, t, data, self.fallback));
                    });
            }
            Some(Err(reason)) => {
                ui.colored_label(t.warning, reason);
                if ui.button("Retry preview").clicked() {
                    self.request(tx);
                }
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Preparing preview…");
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            let label = format!("Copy for {}", self.destination.label());
            if ui
                .add_enabled_ui(matches!(self.response, Some(Ok(_))), |ui| {
                    p::primary(ui, t, &label)
                })
                .inner
                .clicked()
                && self.copy(tx)
            {
                return true;
            }
            let cancel = ui.button("Cancel").clicked();
            ui.label(p::small(t, "Then press Ctrl+V in your app."));
            cancel
        })
        .inner
    }
}

// Bound both characters and widgets, including empty cells, independently of the full copy.
fn excerpt<'a>(value: &'a str, remaining: &mut usize) -> &'a str {
    let end = value.floor_char_boundary(*remaining);
    *remaining = remaining.saturating_sub(end + 48);
    &value[..end]
}

fn rich_line(ui: &mut Ui, t: p::Palette, line: &Line, header: bool, remaining: &mut usize) {
    let mut job = text::LayoutJob::default();
    if line.bullet {
        job.append("•  ", 0., TextFormat::simple(p::bold(p::BODY), t.accent));
    }
    *remaining = remaining.saturating_sub(48);
    for run in &line.runs {
        let font_id = if line.heading > 0 {
            p::bold(if line.heading == 1 { 23. } else { 19. })
        } else if header || run.bold {
            p::bold(p::BODY)
        } else if run.code {
            FontId::monospace(14.)
        } else {
            FontId::proportional(p::BODY)
        };
        let format = TextFormat {
            font_id,
            color: if header { t.accent } else { t.ink },
            italics: run.italic,
            ..Default::default()
        };
        job.append(excerpt(&run.text, remaining), 0., format);
        if *remaining == 0 {
            break;
        }
    }
    ui.add(Label::new(job).wrap());
}

fn preview(ui: &mut Ui, t: p::Palette, data: &Prepared, fallback: bool) {
    let mut remaining = 24_000;
    if data.html.is_some() && !fallback {
        for (i, block) in data.preview.iter().enumerate() {
            match block {
                Block::Text(line) => rich_line(ui, t, line, false, &mut remaining),
                Block::Table(rows) => {
                    ScrollArea::horizontal()
                        .id_salt(("table", i))
                        .show(ui, |ui| {
                            Grid::new(("cells", i))
                                .striped(true)
                                .max_col_width(220.)
                                .show(ui, |ui| {
                                    for (r, row) in rows.iter().enumerate() {
                                        for cell in row {
                                            rich_line(ui, t, cell, r == 0, &mut remaining);
                                            if remaining == 0 {
                                                return;
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                }
            }
            if remaining == 0 {
                break;
            }
        }
    } else if data.destination == Destination::Excel {
        ScrollArea::horizontal().show(ui, |ui| {
            Grid::new("spreadsheet")
                .striped(true)
                .max_col_width(220.)
                .show(ui, |ui| {
                    for row in data.plain.lines() {
                        for cell in row.split('\t') {
                            ui.monospace(excerpt(cell, &mut remaining));
                            if remaining == 0 {
                                return;
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    } else {
        ui.add(Label::new(excerpt(&data.plain, &mut remaining)).wrap());
    }
    if remaining == 0 {
        ui.label(p::small(
            t,
            "Preview shortened. Copy includes the full conversion.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::Separator;
    use std::sync::mpsc;

    #[test]
    fn previewing_or_switching_format_never_queues_a_copy_until_confirmed() {
        let item = |id, text: &str| -> Arc<Entry> {
            Arc::new(
                serde_json::from_value(serde_json::json!({
                    "id": id, "at": 0, "pinned": false, "title": "Sizes",
                    "content": { "Snippet": text }
                }))
                .unwrap(),
            )
        };
        let items = [item(8, "Size | Price\n---|---"), item(9, "M | €5")];
        let selection = || TextSource::new(&[&items[0], &items[1]], Separator::Line);
        let (tx, rx) = mpsc::sync_channel(2);
        let mut dialog = SmartDialog::new(selection(), Some(Destination::Word), &tx);
        let Command::SmartPreview(source, Destination::Word) = rx.try_recv().unwrap() else {
            panic!("Expected the suggested preview");
        };
        let result = |dest| {
            Ok(Box::new(
                crate::smart::prepare(&source.text(&items, 0).unwrap(), dest).unwrap(),
            ))
        };
        dialog.destination = Destination::Excel;
        dialog.request(&tx);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Command::SmartPreview(_, Destination::Excel)
        ));
        dialog.receive(&source, Destination::Word, result(Destination::Word));
        dialog.receive(
            &Arc::new(selection()),
            Destination::Excel,
            result(Destination::Excel),
        );
        assert!(!dialog.copy(&tx));
        dialog.receive(&source, Destination::Excel, result(Destination::Excel));
        assert!(dialog.current(&items, 0));
        assert!(!dialog.current(&items[..1], 0));
        assert!(rx.try_recv().is_err());
        assert!(dialog.copy(&tx));
        let Command::SmartCopy(confirmed, data) = rx.try_recv().unwrap() else {
            panic!("Expected the confirmed conversion");
        };
        assert!(Arc::ptr_eq(&source, &confirmed));
        assert_eq!(data.plain, "Size\tPrice\r\nM\t€5");
        assert!(data.html.is_none());
        assert!(!dialog.copy(&tx));
    }
}
