use anyhow::{Result, ensure};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{fmt::Write, mem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Outlook,
    Word,
    Excel,
    Markdown,
    Teams,
    Plain,
}

impl Destination {
    pub const ALL: [Self; 6] = [
        Self::Outlook,
        Self::Word,
        Self::Excel,
        Self::Markdown,
        Self::Teams,
        Self::Plain,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Outlook => "Outlook",
            Self::Word => "Word",
            Self::Excel => "Excel",
            Self::Markdown => "Markdown",
            Self::Teams => "Teams",
            Self::Plain => "Plain text",
        }
    }

    fn from_executable(exe: &str) -> Option<Self> {
        match exe.to_ascii_lowercase().as_str() {
            "outlook.exe" | "olk.exe" | "hxoutlook.exe" => Some(Self::Outlook),
            "winword.exe" => Some(Self::Word),
            "excel.exe" => Some(Self::Excel),
            "teams.exe" | "ms-teams.exe" => Some(Self::Teams),
            "code.exe" | "code - insiders.exe" | "obsidian.exe" | "typora.exe" | "marktext.exe" => {
                Some(Self::Markdown)
            }
            "notepad.exe" => Some(Self::Plain),
            _ => None,
        }
    }

    pub fn from_window(hwnd: isize) -> Option<Self> {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd as _, &mut pid) };
        let path = pulse_ui::native::executable(pid)?;
        Self::from_executable(path.file_name()?.to_str()?)
    }
}

pub struct Prepared {
    pub destination: Destination,
    pub plain: String,
    pub html: Option<String>,
    pub preview: Vec<Block>,
    pub tables_only: bool,
}

pub enum Block {
    Text(Line),
    Table(Vec<Vec<Line>>),
}

#[derive(Default)]
pub struct Line {
    pub heading: u8,
    pub bullet: bool,
    pub runs: Vec<Run>,
}

pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

impl Line {
    fn flush(&mut self, blocks: &mut Vec<Block>) {
        if !self.runs.is_empty() {
            blocks.push(Block::Text(mem::take(self)));
        }
    }

    fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    fn html(&self, out: &mut String) {
        for run in &self.runs {
            if run.bold {
                out.push_str("<strong>");
            }
            if run.italic {
                out.push_str("<em>");
            }
            if run.code {
                out.push_str("<code>");
            }
            for ch in run.text.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '"' => out.push_str("&quot;"),
                    '\'' => out.push_str("&#39;"),
                    '\n' => out.push_str("<br>"),
                    ch => out.push(ch),
                }
            }
            if run.code {
                out.push_str("</code>");
            }
            if run.italic {
                out.push_str("</em>");
            }
            if run.bold {
                out.push_str("</strong>");
            }
        }
    }
}

// Keep only text and supported styles. Never pass through raw HTML, image sources or link targets.
fn parse(source: &str) -> Result<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut line = Line::default();
    let mut row = Vec::new();
    let mut table = Vec::new();
    let mut table_rows = 0;
    let mut lists = Vec::new();
    let (mut strong, mut emphasis, mut pre) = (0u32, 0u32, false);
    let events = Parser::new_ext(source, Options::ENABLE_TABLES).into_offset_iter();
    for (i, (event, span)) in events.enumerate() {
        // Wide, sparse Markdown tables can generate many more cells than the input contains.
        ensure!(
            i < 100_000,
            "Too much formatting. Choose Markdown or use Copy."
        );
        let mut add = |text: String, code: bool| {
            line.runs.push(Run {
                text,
                bold: strong > 0,
                italic: emphasis > 0,
                code: pre || code,
            });
        };
        match event {
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong -= 1,
            Event::Start(Tag::Emphasis) => emphasis += 1,
            Event::End(TagEnd::Emphasis) => emphasis -= 1,
            Event::Start(Tag::CodeBlock(_)) => pre = true,
            Event::End(TagEnd::CodeBlock) => {
                pre = false;
                line.flush(&mut blocks);
            }
            Event::Start(Tag::Heading { level, .. }) => line.heading = level as u8,
            Event::Start(Tag::List(start)) => {
                line.flush(&mut blocks);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                if let Some(Some(number)) = lists.last_mut() {
                    add(format!("{number}. "), false);
                    *number = number.saturating_add(1);
                } else {
                    line.bullet = true;
                }
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_) | TagEnd::HtmlBlock,
            ) => {
                line.flush(&mut blocks);
                line = Line::default();
            }
            Event::Start(Tag::TableHead) => table_rows = 1,
            Event::Start(Tag::TableRow) if source[span].contains('|') => {
                table_rows = table.len() + 1;
            }
            Event::End(TagEnd::TableCell) => row.push(mem::take(&mut line)),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => table.push(mem::take(&mut row)),
            Event::End(TagEnd::Table) => {
                // Without a blank line, Markdown treats a sign-off as rows padded with empty cells.
                let signature = table.split_off(table_rows);
                blocks.push(Block::Table(mem::take(&mut table)));
                for row in signature {
                    if let Some(text) = row.into_iter().next() {
                        blocks.push(Block::Text(text));
                    }
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                add(text.into_string(), false);
            }
            Event::Code(text) => add(text.into_string(), true),
            Event::SoftBreak | Event::HardBreak => add("\n".into(), false),
            Event::Rule => {
                add("———".into(), false);
                line.flush(&mut blocks);
            }
            _ => {}
        }
    }
    line.flush(&mut blocks);
    Ok(blocks)
}

fn html(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut list = false;
    for block in blocks {
        let bullet = matches!(block, Block::Text(line) if line.bullet);
        if list != bullet {
            out.push_str(if bullet { "<ul>" } else { "</ul>" });
            list = bullet;
        }
        match block {
            Block::Text(line) => {
                let tag = if bullet {
                    "li"
                } else {
                    ["p", "h1", "h2", "h3", "h4", "h5", "h6"][line.heading as usize]
                };
                write!(out, "<{tag}>").unwrap();
                line.html(&mut out);
                write!(out, "</{tag}>").unwrap();
            }
            Block::Table(rows) => {
                out.push_str("<table border=\"1\" cellspacing=\"0\" cellpadding=\"6\" style=\"border-collapse:collapse\">");
                for (i, row) in rows.iter().enumerate() {
                    out.push_str("<tr>");
                    for cell in row {
                        let (tag, style) = if i == 0 {
                            (
                                "th",
                                ";background-color:#eaf1fa;color:#132136;text-align:left",
                            )
                        } else {
                            ("td", "")
                        };
                        write!(
                            out,
                            "<{tag} style=\"border:1px solid #9aaabc;padding:4pt 8pt{style}\">"
                        )
                        .unwrap();
                        cell.html(&mut out);
                        write!(out, "</{tag}>").unwrap();
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
        }
    }
    if list {
        out.push_str("</ul>");
    }
    out
}

fn readable(blocks: &[Block], teams: bool) -> String {
    let mut out = String::new();
    let mut list = false;
    for block in blocks {
        let bullet = matches!(block, Block::Text(line) if line.bullet);
        if !out.is_empty() {
            out.push_str(if teams || list && bullet {
                "\n"
            } else {
                "\n\n"
            });
        }
        list = bullet;
        match block {
            Block::Text(line) => {
                if bullet {
                    out.push_str("• ");
                }
                out.push_str(&line.text());
            }
            Block::Table(rows) => {
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    let cells = row.iter().map(Line::text).collect::<Vec<_>>();
                    out.push_str(&cells.join(if teams { " | " } else { "\t" }));
                }
            }
        }
    }
    out
}

fn excel_cell(cell: &str) -> String {
    let cell = cell.replace(['\r', '\n', '\t'], " ");
    let trimmed = cell.trim();
    // A spreadsheet must not execute a formula embedded in a copied product description.
    if trimmed.starts_with(['=', '+', '-', '@'])
        && !trimmed.parse::<f64>().is_ok_and(f64::is_finite)
    {
        return format!("'{cell}");
    }
    if cell.starts_with('"') {
        return format!("\"{}\"", cell.replace('"', "\"\""));
    }
    cell
}

fn spreadsheet(blocks: &[Block], source: &str) -> (String, bool) {
    let mut tables = Vec::new();
    for block in blocks {
        if let Block::Table(rows) = block {
            let rows = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| excel_cell(&cell.text()))
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect::<Vec<_>>();
            tables.push(rows.join("\n"));
        }
    }
    if !tables.is_empty() {
        return (tables.join("\n\n"), true);
    }
    let rows = source
        .lines()
        .map(|line| {
            line.split('\t')
                .map(excel_cell)
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>();
    (rows.join("\n"), false)
}

pub fn prepare(source: &str, destination: Destination) -> Result<Prepared> {
    ensure!(
        !source.contains('\0'),
        "Cannot copy text containing a null character."
    );
    let source = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = if destination == Destination::Markdown {
        Vec::new()
    } else {
        parse(&source)?
    };
    let (plain, tables_only) = match destination {
        Destination::Excel => spreadsheet(&blocks, &source),
        Destination::Markdown => (source.clone(), false),
        _ => (readable(&blocks, destination == Destination::Teams), false),
    };
    let rich = matches!(destination, Destination::Outlook | Destination::Word);
    ensure!(
        !plain.trim().is_empty(),
        "No visible text in this format. Choose Markdown or use Copy."
    );
    let html = rich.then(|| html(&blocks));
    if !rich {
        blocks.clear();
    }
    Ok(Prepared {
        destination,
        plain: plain.replace('\n', "\r\n"),
        html,
        preview: blocks,
        tables_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIL: &str = "Hi Zoë 👋,\r\n\r\n## **Winter** products\r\n\r\n\
        | Product | Price | Notes |\r\n| :--- | ---: | --- |\r\n\
        | Café & 茶 | €12 | *Hot* \\| cold |\r\n| **Gloves** | £9 | <b>\"test\"</b> |\r\n\r\n\
        - Order by *Friday*\r\n- Ask **Sam**\r\n\r\nThanks!";

    #[test]
    fn office_keeps_the_email_and_builds_a_safe_formatted_table() {
        for dest in [Destination::Outlook, Destination::Word] {
            let data = prepare(MAIL, dest).unwrap();
            let html = data.html.unwrap();
            assert!(html.starts_with("<p>Hi Zoë 👋,</p><h2><strong>Winter</strong> products</h2>"));
            assert_eq!(html.matches("<tr>").count(), 3);
            assert_eq!(html.matches("<th ").count(), 3);
            assert_eq!(html.matches("<td ").count(), 6);
            assert!(!html.contains("---"));
            assert!(html.contains("Café &amp; 茶"));
            assert!(html.contains("<em>Hot</em> | cold"));
            assert!(html.contains("&lt;b&gt;&quot;test&quot;&lt;/b&gt;"));
            assert!(html.ends_with("<ul><li>Order by <em>Friday</em></li><li>Ask <strong>Sam</strong></li></ul><p>Thanks!</p>"));
            assert!(
                data.plain
                    .contains("Product\tPrice\tNotes\r\nCafé & 茶\t€12\tHot | cold")
            );
            assert!(
                data.plain
                    .ends_with("• Order by Friday\r\n• Ask Sam\r\n\r\nThanks!")
            );
        }
    }

    #[test]
    fn html_and_remote_content_are_inert() {
        let text = "<script>alert('x')</script>\n\n![label](https://example.invalid/image) <img src='x'> &lt;";
        let html = prepare(text, Destination::Word).unwrap().html.unwrap();
        assert!(!html.contains("<script"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("https:"));
        assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
        assert!(html.contains("label &lt;img src=&#39;x&#39;&gt; &lt;"));
    }

    #[test]
    fn a_table_between_greeting_and_signature_does_not_swallow_prose() {
        let message = "Hi,\n| Name | Qty |\n| --- | --- |\n| Pencil | 12 |\nThank you!";
        let office = prepare(message, Destination::Outlook).unwrap();
        let html = office.html.unwrap();
        assert!(html.ends_with("</table><p>Thank you!</p>"), "{html}");
        assert_eq!(
            prepare(message, Destination::Excel).unwrap().plain,
            "Name\tQty\r\nPencil\t12"
        );
    }

    #[test]
    fn excel_extracts_only_table_rows_and_does_not_offer_a_formula() {
        let table = prepare(MAIL, Destination::Excel).unwrap();
        assert!(table.tables_only);
        assert!(table.html.is_none());
        assert_eq!(
            table.plain,
            "Product\tPrice\tNotes\r\nCafé & 茶\t€12\tHot | cold\r\nGloves\t£9\t<b>\"test\"</b>"
        );
        let text = "A | B\n---|---\n=1+2 | -1.5\n@SUM(X) | +abc";
        assert_eq!(
            prepare(text, Destination::Excel).unwrap().plain,
            "A\tB\r\n'=1+2\t-1.5\r\n'@SUM(X)\t'+abc"
        );
        let tsv = prepare("One\tTwo\r\nX\t  =123", Destination::Excel).unwrap();
        assert!(!tsv.tables_only);
        assert_eq!(tsv.plain, "One\tTwo\r\nX\t'  =123");
    }

    #[test]
    fn text_destinations_are_distinct_and_do_not_publish_html() {
        let markdown = prepare(MAIL, Destination::Markdown).unwrap();
        assert_eq!(markdown.plain, MAIL);
        let plain = prepare(MAIL, Destination::Plain).unwrap();
        assert!(
            plain
                .plain
                .contains("Winter products\r\n\r\nProduct\tPrice")
        );
        let teams = prepare(MAIL, Destination::Teams).unwrap();
        assert!(
            teams
                .plain
                .contains("Winter products\r\nProduct | Price | Notes")
        );
        for data in [markdown, plain, teams] {
            assert!(data.html.is_none());
        }
        assert!(prepare("partial\0copy", Destination::Plain).is_err());
    }

    #[test]
    fn suggestions_match_process_names_not_browser_or_title_substrings() {
        for (name, dest) in [
            ("OUTLOOK.EXE", Destination::Outlook),
            ("olk.exe", Destination::Outlook),
            ("WINWORD.exe", Destination::Word),
            ("Excel.exe", Destination::Excel),
            ("ms-teams.exe", Destination::Teams),
            ("Code.exe", Destination::Markdown),
        ] {
            assert_eq!(Destination::from_executable(name), Some(dest));
        }
        assert_eq!(Destination::from_executable("msedge.exe"), None);
        assert_eq!(Destination::from_executable("not-outlook.exe"), None);
    }
}
