#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod clipboard;
mod compose;
mod compose_view;
mod library;
mod smart;
mod smart_view;
use compose::{Compose, Separator, TextSource};
use library::{Command, Content, Entry, Update, Updates};
use pulse_ui::{self as p, eframe, egui::*, native};
use smart::Destination;
use smart_view::SmartDialog;
use std::{
    path::Path,
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    time::Duration,
};

const PAGES: [(&str, &str); 7] = [
    ("\u{e77f}", "All history"),
    ("\u{e718}", "Pinned"),
    ("\u{e8d2}", "Text"),
    ("\u{eb9f}", "Images"),
    ("\u{e8b7}", "Files"),
    ("\u{e943}", "Snippets"),
    ("\u{e72e}", "Privacy"),
];

enum Dialog {
    Edit(Option<u64>, String, Option<String>),
    Delete(Option<u64>),
    Smart(SmartDialog),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Toggle,
    Smart,
    CopyCombined,
}
struct Recall {
    shell: p::Shell,
    page: usize,
    search: String,
    active: bool,
    days: u8,
    tx: SyncSender<Command>,
    rx: Arc<Updates>,
    worker: Option<std::thread::JoinHandle<()>>,
    hotkey: Option<native::Hotkey>,
    suggestion: Option<Destination>,
    items: Vec<Arc<Entry>>,
    shown: Arc<[Arc<Entry>]>,
    filter: Option<(usize, String)>,
    selected: Option<u64>,
    compose: Compose,
    composing: bool,
    picture: Option<(u64, Result<TextureHandle, String>)>,
    dialog: Option<Dialog>,
    focus_search: bool,
}
impl Drop for Recall {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Close);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Recall {
    fn new(cc: &eframe::CreationContext<'_>, shell: p::Shell) -> Self {
        let hwnd = native::window(cc);
        let hotkey = native::Hotkey::register(
            &cc.egui_ctx,
            hwnd,
            native::MOD_CONTROL | native::MOD_ALT,
            b'V' as u32,
        )
        .ok();
        let (tx, commands) = mpsc::sync_channel(24);
        let rx = Updates::new(&cc.egui_ctx);
        let (dir, updates, events) = (shell.dir.clone(), rx.clone(), tx.clone());
        let worker = Some(std::thread::spawn(move || {
            library::serve(dir, hwnd, events, commands, updates)
        }));
        Self {
            shell,
            tx,
            rx,
            worker,
            hotkey,
            suggestion: None,
            items: Vec::new(),
            shown: Arc::default(),
            filter: None,
            selected: None,
            compose: Compose::default(),
            composing: false,
            picture: None,
            dialog: None,
            page: 0,
            search: String::new(),
            active: false,
            days: 7,
            focus_search: true,
        }
    }
    fn send(&mut self, cmd: Command) {
        if self.tx.try_send(cmd).is_err() {
            self.shell.notice("Library busy. Try the action again.");
        }
    }
    fn smart_paste(&mut self, item: &Arc<Entry>) {
        if item.content.text().is_some() {
            self.open_smart(TextSource::new(&[item], Separator::None));
        }
    }
    fn open_smart(&mut self, source: TextSource) {
        self.dialog = Some(Dialog::Smart(SmartDialog::new(
            source,
            self.suggestion,
            &self.tx,
        )));
    }
    fn toggle_compose(&mut self, item: &Entry) {
        if let Err(error) = self.compose.toggle(item, library::cutoff(self.days)) {
            self.shell.notice(error.to_string());
        }
    }
    fn refresh_sources(&mut self, ctx: &Context) {
        let cutoff = library::cutoff(self.days);
        if self.shown.iter().any(|item| !item.available(cutoff)) {
            self.shown = Arc::default();
            self.filter = None;
        }
        if self.compose.reconcile(&self.items, cutoff) {
            self.shell
                .notice("Expired or removed items were dropped from Compose.");
        }
        if let Some(Dialog::Smart(dialog)) = &self.dialog
            && !dialog.current(&self.items, cutoff)
        {
            self.dialog = None;
            self.shell
                .notice("The selection changed or expired. Review it before copying.");
        }
        // Expire an open preview even between the library's periodic cleanup passes.
        if let Some(next) = self
            .items
            .iter()
            .filter(|item| !item.keep() && item.at >= cutoff)
            .map(|item| item.at)
            .min()
        {
            let seconds = next.saturating_sub(cutoff).min(86400) as u64 + 1;
            ctx.request_repaint_after(Duration::from_secs(seconds));
        }
    }
    fn action(&mut self, ui: &mut Ui, item: &Arc<Entry>, menu: bool) {
        let included = self.compose.position(item.id).is_some();
        let mut close = true;
        if p::primary(ui, self.shell.t, "Copy").clicked() {
            self.send(Command::Copy(item.id));
        } else if item.content.text().is_some()
            && ui
                .button("Smart Paste…")
                .on_hover_text("Preview for Outlook, Word, Excel or chat   Ctrl+Enter")
                .clicked()
        {
            self.smart_paste(item);
        } else if item.content.text().is_some()
            && ui
                .add(
                    Button::new(if included {
                        "Remove from Compose"
                    } else {
                        "Add to Compose"
                    })
                    .selected(included),
                )
                .on_hover_text("Toggle this item in the combined copy   Ctrl+Space")
                .clicked()
        {
            self.toggle_compose(item);
        } else if ui
            .button(if item.pinned { "Unpin" } else { "Pin" })
            .clicked()
        {
            self.send(Command::Pin(item.id));
        } else if ui
            .button(if matches!(item.content, Content::Snippet(_)) {
                "Edit"
            } else {
                "Rename"
            })
            .clicked()
        {
            self.dialog = Some(Dialog::Edit(
                Some(item.id),
                item.title.clone(),
                match &item.content {
                    Content::Snippet(s) => Some(s.clone()),
                    _ => None,
                },
            ));
        } else if ui
            .button(RichText::new("Remove").color(self.shell.t.danger))
            .clicked()
        {
            self.dialog = Some(Dialog::Delete(Some(item.id)));
        } else {
            close = false;
        }
        if menu && close {
            ui.close();
        }
    }
    fn editor(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let t = self.shell.t;
        let title = match &dialog {
            Dialog::Delete(Some(_)) => "Remove this item?",
            Dialog::Delete(None) => "Clear unpinned history?",
            Dialog::Edit(_, _, Some(_)) => "Snippet",
            Dialog::Edit(..) => "Item name",
            Dialog::Smart(_) if self.composing => "Smart Paste · Compose",
            Dialog::Smart(_) => "Smart Paste",
        };
        let closed = p::dialog(ctx, t, title, |ui| match &mut dialog {
            Dialog::Smart(smart) => smart.show(ui, t, &self.tx),
            Dialog::Delete(id) => {
                ui.label("This removes local copies from Recall. Original files and the Windows clipboard are unchanged.");
                if id.is_none() {
                    ui.label("Pins and snippets are kept.");
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new("Remove from Recall").color(t.danger))
                        .clicked()
                    {
                        self.send(id.map_or(Command::Clear, Command::Remove));
                        return true;
                    }
                    ui.button("Cancel").clicked()
                })
                .inner
            }
            Dialog::Edit(id, title, body) => {
                ui.add(
                    TextEdit::singleline(title)
                        .hint_text("Name")
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY)
                        .char_limit(120),
                );
                if let Some(text) = body {
                    ScrollArea::vertical().max_height(280.).show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(text)
                                .margin(Margin::same(10))
                                .hint_text("Snippet content")
                                .desired_rows(8)
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
                let valid = !title.trim().is_empty()
                    && body
                        .as_ref()
                        .is_none_or(|s| !s.trim().is_empty() && s.len() <= library::TEXT_LIMIT);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled_ui(valid, |ui| p::primary(ui, t, "Save"))
                        .inner
                        .clicked()
                    {
                        self.send(Command::Save(*id, title.clone(), body.clone()));
                        return true;
                    }
                    ui.button("Cancel").clicked()
                })
                .inner
            }
        });
        if !closed {
            self.dialog = Some(dialog);
        }
    }
    fn preview(&mut self, ui: &mut Ui, item: &Arc<Entry>) {
        let t = self.shell.t;
        p::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                p::badge(ui, t, item.kind());
                if item.pinned {
                    p::badge(ui, t, "Pinned");
                }
            });
            ui.add(Label::new(p::section(&item.title)).truncate())
                .on_hover_text(&item.title);
            ui.horizontal_wrapped(|ui| self.action(ui, item, false));
            ui.separator();
            ScrollArea::vertical()
                .id_salt(("preview", item.id))
                .max_height(ui.available_height() - 12.)
                .show(ui, |ui| match &item.content {
                    Content::Text(text) | Content::Snippet(text) => {
                        ui.set_max_width(ui.available_width());
                        ui.label(p::small(t, format!("{} characters", item.characters)));
                        let end = text.floor_char_boundary(24000);
                        ui.add(Label::new(&text[..end]).wrap().selectable(true));
                        if end < text.len() {
                            ui.label(p::small(
                                t,
                                "Preview shortened. Copy restores the entire text.",
                            ));
                        }
                    }
                    Content::Image { w, h, png } => {
                        ui.label(p::small(
                            t,
                            format!("{w} x {h}     PNG     {}", p::bytes(png.len() as u64)),
                        ));
                        if let Some((id, texture)) = &self.picture
                            && *id == item.id
                        {
                            match texture {
                                Ok(texture) => {
                                    ui.add(
                                        Image::new(texture)
                                            .max_width(ui.available_width())
                                            .shrink_to_fit(),
                                    );
                                }
                                Err(error) => {
                                    ui.colored_label(t.warning, error);
                                }
                            }
                        } else {
                            ui.spinner();
                        }
                    }
                    Content::Files(paths) => {
                        for file in paths {
                            if ui.button("Show in Explorer").clicked()
                                && let Err(e) = native::reveal(Path::new(file))
                            {
                                self.shell.notice(e.to_string());
                            }
                            ui.add(Label::new(file.as_str()).wrap());
                            ui.separator();
                        }
                    }
                });
        });
    }

    fn history(&mut self, ui: &mut Ui, shortcut: Option<Shortcut>) {
        let t = self.shell.t;
        let focused = ui.memory(|m| m.focused());
        let r = ui
            .horizontal(|ui| {
                let label = match self.compose.len() {
                    0 => "Compose".into(),
                    n => format!("Compose ({n})"),
                };
                if ui
                    .button(label)
                    .on_hover_text("Arrange and preview a combined copy   Ctrl+J")
                    .clicked()
                {
                    self.composing = true;
                }
                p::filter_bar(
                    ui,
                    t,
                    &mut self.search,
                    "Search text, labels and paths   Ctrl+F",
                    &format!("{} saved", self.items.len()),
                )
            })
            .inner;
        if self.focus_search {
            r.request_focus();
            self.focus_search = false;
        }
        if self
            .filter
            .as_ref()
            .is_none_or(|(page, s)| *page != self.page || s != &self.search)
        {
            let query = self.search.trim().to_lowercase();
            let cutoff = library::cutoff(self.days);
            self.shown = self
                .items
                .iter()
                .filter(|item| item.available(cutoff) && item.matches(self.page, &query))
                .cloned()
                .collect();
            self.filter = Some((self.page, self.search.clone()));
        }
        let items = self.shown.clone();
        if items.is_empty() {
            self.selected = None;
            self.picture = None;
            self.rx.select_preview(&self.tx, None);
            if self.page == 0 && self.search.is_empty() && !self.active {
                p::empty(
                    ui,
                    t,
                    "\u{e77f}",
                    "Your clipboard stays private",
                    "Enable capture to keep new copies on this PC. History is encrypted for your Windows account.",
                );
                ui.label(
                    "Use Privacy to change retention or pause. Snippets work without capture.",
                );
            } else {
                p::empty(
                    ui,
                    t,
                    "\u{e721}",
                    "No matching items",
                    "Try another filter, copy something new or save a snippet.",
                );
            }
            return;
        }
        let mut index = items
            .iter()
            .position(|i| Some(i.id) == self.selected)
            .unwrap_or(0);
        let mut scroll = false;
        let mut enter = false;
        // An action button can have keyboard focus, in which case Enter is not a list copy.
        let mut list_focus = focused.is_none() || focused == Some(r.id);
        if !self.composing && self.dialog.is_none() && !Popup::is_any_open(ui.ctx()) {
            let keys = ui.input(|i| {
                (
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.key_pressed(Key::Enter),
                )
            });
            if keys.0 {
                index = index.saturating_sub(1);
                scroll = true;
            }
            if keys.1 {
                index = (index + 1).min(items.len() - 1);
                scroll = true;
            }
            match shortcut {
                Some(Shortcut::Toggle) => self.toggle_compose(&items[index]),
                Some(Shortcut::Smart) => self.smart_paste(&items[index]),
                _ => enter = keys.2,
            }
        }
        ui.columns(2, |cols| {
            let mut list = ScrollArea::vertical()
                .id_salt(("library", self.page))
                .auto_shrink([false; 2]);
            if scroll {
                list = list.vertical_scroll_offset(
                    (index as f32 * 72. - cols[0].available_height() * 0.45).max(0.),
                );
            }
            list.show_rows(&mut cols[0], 62., items.len(), |ui, range| {
                for i in range {
                    let item = &items[i];
                    let order = self
                        .compose
                        .position(item.id)
                        .map(|pos| format!("Compose #{}    /    {}", pos + 1, item.subtitle));
                    let r = p::item(
                        ui,
                        t,
                        &item.title,
                        order.as_deref().unwrap_or(&item.subtitle),
                        i == index,
                    );
                    list_focus |= focused == Some(r.id);
                    if r.clicked() || r.secondary_clicked() {
                        index = i;
                    }
                    if r.double_clicked() {
                        self.send(Command::Copy(item.id));
                    }
                    r.context_menu(|ui| self.action(ui, item, true));
                }
            });
            let item = &items[index];
            if self.selected != Some(item.id) {
                self.selected = Some(item.id);
                self.picture = None;
            }
            let image = matches!(item.content, Content::Image { .. }).then_some(item.id);
            if self.picture.is_none() && !self.rx.select_preview(&self.tx, image) {
                self.picture = Some((
                    item.id,
                    Err("Library busy. Select this image again.".into()),
                ));
            }
            self.preview(&mut cols[1], item);
            if enter && list_focus && self.dialog.is_none() {
                self.send(Command::Copy(item.id));
            }
        });
    }
}

impl eframe::App for Recall {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        for update in self.rx.drain() {
            match update {
                Update::Entries(items, on, days) => {
                    let follow_first = self.selected == self.items.first().map(|item| item.id)
                        && self.selected != items.first().map(|item| item.id);
                    if follow_first
                        || self
                            .selected
                            .is_some_and(|id| !items.iter().any(|item| item.id == id))
                    {
                        self.selected = None;
                        self.picture = None;
                        self.rx.select_preview(&self.tx, None);
                    }
                    self.items = items;
                    self.shown = Arc::default();
                    self.filter = None;
                    self.active = on;
                    self.days = days;
                }
                Update::Notice(s) => self.shell.notice(s),
                Update::SmartPreview(source, destination, result) => {
                    if let Some(Dialog::Smart(dialog)) = &mut self.dialog {
                        dialog.receive(&source, destination, result);
                    }
                }
                Update::Preview(id, image) => {
                    if !minimized && !self.composing && self.page != 6 && self.selected == Some(id)
                    {
                        self.picture = Some((
                            id,
                            image.map(|image| {
                                ctx.load_texture("clipboard", image, TextureOptions::LINEAR)
                            }),
                        ));
                    }
                }
            }
        }
        self.refresh_sources(ctx);
        if minimized {
            self.rx.select_preview(&self.tx, None);
            self.picture = None;
            return;
        }
        if let Some(previous) = self.hotkey.as_ref().and_then(native::Hotkey::take) {
            self.suggestion = Destination::from_window(previous);
            self.page = 0;
            self.composing = false;
            self.search.clear();
            self.focus_search = true;
        }
        let shortcuts = self.page != 6 && self.dialog.is_none() && !Popup::is_any_open(ctx);
        if shortcuts && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::J)) {
            self.composing = !self.composing;
            self.focus_search = !self.composing;
        }
        if shortcuts
            && self.composing
            && ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Escape)
                    || i.consume_key(Modifiers::CTRL, Key::F)
            })
        {
            self.composing = false;
            self.focus_search = true;
        }
        let shortcut = if !shortcuts {
            None
        } else if self.composing
            && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Enter))
        {
            Some(Shortcut::CopyCombined)
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter)) {
            Some(Shortcut::Smart)
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Space)) {
            Some(Shortcut::Toggle)
        } else {
            None
        };
        let previous_page = self.page;
        self.shell.nav(
            ctx,
            &mut self.page,
            &PAGES,
            if self.hotkey.is_some() {
                "Ctrl+Alt+V    Recall"
            } else {
                "Shortcut in use"
            },
        );
        if self.page != previous_page {
            self.composing = false;
        }
        let t = self.shell.t;
        p::body(t).show(ctx, |ui| {
            if self.composing {
                self.rx.select_preview(&self.tx, None);
                self.picture = None;
                match self.compose.show(ui, t, &self.items, shortcuts, shortcut) {
                    Some(compose_view::Action::Back) => {
                        self.composing = false;
                        self.focus_search = true;
                    }
                    Some(compose_view::Action::Copy(source)) => {
                        self.send(Command::CopyCombined(source))
                    }
                    Some(compose_view::Action::Smart(source)) => self.open_smart(source),
                    None => {}
                }
                return;
            }
            p::header(ui, PAGES[self.page].1, |ui| {
                if p::primary(ui, t, "New snippet").clicked() {
                    self.dialog = Some(Dialog::Edit(None, String::new(), Some(String::new())));
                }
                if ui
                    .button(if self.active {
                        "Pause capture"
                    } else {
                        "Enable capture"
                    })
                    .clicked()
                {
                    self.send(Command::Watch(!self.active));
                }
                p::badge(ui, t, if self.active { "Capturing" } else { "Paused" });
            });
            if self.page == 6 {
                self.rx.select_preview(&self.tx, None);
                self.picture = None;
                ScrollArea::vertical().show(ui, |ui| self.privacy(ui));
            } else {
                self.history(ui, shortcut);
            }
        });
        self.editor(ctx);
        self.shell.finish(ctx);
    }
}
impl Recall {
    fn privacy(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::panel(ui, t, |ui| {
            ui.label(p::section("Local history"));
            ui.label("Capture saves new copies only. Some apps mark private items, but other copied secrets can still be saved.");
            ui.label(p::small(
                t,
                "Pause before copying sensitive material. Pins and snippets do not expire.",
            ));
            ui.horizontal(|ui| {
                ui.label("Keep history");
                for (days, label) in [(1, "24 hours"), (7, "7 days"), (30, "30 days")] {
                    if ui.selectable_label(self.days == days, label).clicked() {
                        self.send(Command::Days(days));
                    }
                }
            });
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Encrypted storage"));
            let used = self.items.iter().map(|i| i.size as u64).sum::<u64>();
            let kept = self.items.iter().filter(|i| i.keep()).count();
            ui.label(format!(
                "{} of {} items   /   {} retained   /   {} of {}",
                self.items.len(),
                library::CAPACITY,
                kept,
                p::bytes(used),
                p::bytes(library::BUDGET as u64)
            ));
            p::meter(
                ui,
                t,
                (used as f32 / library::BUDGET as f32)
                    .max(self.items.len() as f32 / library::CAPACITY as f32),
                t.accent,
            );
            ui.label(p::small(
                t,
                "Protected with Windows DPAPI for this Windows account.",
            ));
            if ui
                .add_enabled(
                    kept < self.items.len(),
                    Button::new("Clear unpinned history"),
                )
                .clicked()
            {
                self.dialog = Some(Dialog::Delete(None));
            }
        });
    }
}
fn main() {
    p::run("Recall", Recall::new)
}
