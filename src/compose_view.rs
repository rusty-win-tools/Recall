use crate::{
    Shortcut,
    compose::{Compose, Separator, TextSource, combine},
    library::Entry,
};
use pulse_ui::{self as p, egui::*};
use std::sync::Arc;

pub enum Action {
    Back,
    Copy(TextSource),
    Smart(TextSource),
}

impl Compose {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: p::Palette,
        items: &[Arc<Entry>],
        keys_enabled: bool,
        shortcut: Option<Shortcut>,
    ) -> Option<Action> {
        let mut action = None;
        p::header(ui, "Compose", |ui| {
            if ui
                .button("Back to results")
                .on_hover_text("Keep this selection and find more items   Esc")
                .clicked()
            {
                action = Some(Action::Back);
            }
            if ui
                .add_enabled(self.len() > 0, Button::new("Clear selection"))
                .on_hover_text("Leave all saved items unchanged")
                .clicked()
            {
                *self = Self::default();
            }
        });
        if keys_enabled {
            ui.input_mut(|i| {
                for (key, offset) in [(Key::ArrowUp, -1), (Key::ArrowDown, 1)] {
                    if i.consume_key(Modifiers::ALT, key) {
                        self.step(offset, true);
                    } else if i.consume_key(Modifiers::NONE, key) {
                        self.step(offset, false);
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Delete) {
                    self.remove(self.selected);
                }
            });
        }
        if self.len() == 0 {
            p::empty(
                ui,
                t,
                "\u{e8d2}",
                "Build a combined copy",
                "Back in results, choose Add to Compose on text or snippets, or press Ctrl+Space. Search again to add more.",
            );
            return action;
        }
        let previous = self.separator;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.selected > 0, Button::new("Move up"))
                .on_hover_text("Alt+Up")
                .clicked()
            {
                self.step(-1, true);
            }
            if ui
                .add_enabled(self.selected + 1 < self.len(), Button::new("Move down"))
                .on_hover_text("Alt+Down")
                .clicked()
            {
                self.step(1, true);
            }
            if ui
                .button("Remove")
                .on_hover_text("Remove from Compose only   Delete")
                .clicked()
            {
                self.remove(self.selected);
            }
            ui.separator();
            ui.label("Separator");
            ComboBox::from_id_salt("compose separator")
                .selected_text(self.separator.label())
                .show_ui(ui, |ui| {
                    for separator in Separator::ALL {
                        ui.selectable_value(&mut self.separator, separator, separator.label());
                    }
                });
        });
        if self.len() == 0 {
            return action;
        }
        let parts = match self.ordered(items) {
            Ok(parts) => parts,
            Err(error) => {
                ui.colored_label(t.warning, error.to_string());
                return action;
            }
        };
        let preview = combine(&parts, self.separator, 24_000);
        let reveal = std::mem::take(&mut self.reveal);
        ui.columns(2, |cols| {
            p::panel(&mut cols[0], t, |ui| {
                ui.label(p::section(format!("Order · {} selected", parts.len())));
                ui.label(p::small(
                    t,
                    "↑ / ↓ select    Alt+↑ / ↓ move    Delete removes",
                ));
                ScrollArea::vertical()
                    .id_salt("compose order")
                    .max_height((ui.available_height() - 12.).max(64.))
                    .show(ui, |ui| {
                        for (i, item) in parts.iter().enumerate() {
                            let title = format!("{}. {}", i + 1, item.title);
                            let r = p::item(ui, t, &title, &item.subtitle, self.selected == i);
                            if r.clicked() {
                                self.selected = i;
                            }
                            if reveal && self.selected == i {
                                r.scroll_to_me(Some(Align::Center));
                            }
                        }
                    });
            });
            p::panel(&mut cols[1], t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(p::section("Preview"));
                    if let Ok((_, bytes)) = &preview {
                        ui.label(p::small(t, format!("{} of 1 MiB", p::bytes(*bytes as u64))));
                    }
                });
                ui.add_enabled_ui(preview.is_ok(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let copy = p::primary(ui, t, "Copy combined")
                            .on_hover_text("Ctrl+Shift+Enter")
                            .clicked();
                        let smart = ui
                            .button("Smart Paste…")
                            .on_hover_text("Ctrl+Enter")
                            .clicked();
                        if preview.is_err() {
                            return;
                        }
                        if copy || shortcut == Some(Shortcut::CopyCombined) {
                            action = Some(Action::Copy(TextSource::new(&parts, self.separator)));
                        } else if smart || shortcut == Some(Shortcut::Smart) {
                            action = Some(Action::Smart(TextSource::new(&parts, self.separator)));
                        }
                    });
                });
                match preview {
                    Ok((text, bytes)) => {
                        if text.len() < bytes {
                            ui.label(p::small(
                                t,
                                "Preview shortened. Copy includes all the text.",
                            ));
                        }
                        let mut area = ScrollArea::vertical()
                            .id_salt("combined preview")
                            .max_height((ui.available_height() - 12.).max(64.));
                        if previous != self.separator || reveal {
                            area = area.vertical_scroll_offset(0.);
                        }
                        area.show(ui, |ui| {
                            ui.set_max_width(ui.available_width());
                            ui.add(Label::new(text).wrap().selectable(false));
                        });
                    }
                    Err(error) => {
                        ui.colored_label(t.warning, error.to_string());
                    }
                }
            });
        });
        action
    }
}
