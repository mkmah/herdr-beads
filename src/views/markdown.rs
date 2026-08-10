//! A small markdown → styled-line renderer used by the Detail section-builder.
//!
//! `bd` stores bead bodies (descriptions, notes, comments) as markdown; this
//! renderer parses them with pulldown-cmark and turns the events into styled
//! terminal `Line`s — headings, lists, emphasis/strong, inline + fenced code
//! (fenced blocks get a tinted background, no per-language highlighting),
//! links shown as plain text, blockquotes, and simple tables as aligned
//! columns. Raw `##`/`*`/backtick source markers never surface.

use crate::ui::theme;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// Fenced-code block background tint (Catppuccin `surface1`).
const CODE_BG: ratatui::style::Color = theme::SURFACE1;

pub fn render_markdown(md: &str) -> Vec<Line<'static>> {
    MdRenderer::default().render(md)
}

struct ListCtx {
    ordered: bool,
    next: u64,
}

#[derive(Default)]
struct MdRenderer {
    lines: Vec<Line<'static>>,
    cur: Vec<Span<'static>>,
    bold: usize,
    italic: usize,
    strike: usize,
    heading: Option<u8>,
    quote: usize,
    lists: Vec<ListCtx>,
    in_code: bool,
    code_buf: String,
    table_active: bool,
    table: Vec<Vec<String>>,
    row: Vec<String>,
    in_cell: bool,
    cell: String,
}

impl MdRenderer {
    fn render(&mut self, md: &str) -> Vec<Line<'static>> {
        for event in Parser::new_ext(md, Options::ENABLE_TABLES) {
            self.event(event);
        }
        self.flush();
        let mut out = std::mem::take(&mut self.lines);
        while out.last().is_some_and(|l| l.spans.is_empty()) {
            out.pop();
        }
        out
    }

    fn event(&mut self, ev: Event<'_>) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(tag_end) => self.end(tag_end),
            Event::Text(t) => {
                if self.in_code {
                    self.code_buf.push_str(&t);
                } else if self.in_cell {
                    self.cell.push_str(&t);
                } else {
                    self.cur.push(Span::styled(t.to_string(), self.style()));
                }
            }
            Event::Code(t) => {
                if self.in_cell {
                    self.cell.push_str(&t);
                } else {
                    self.cur.push(Span::styled(
                        t.to_string(),
                        Style::default().fg(theme::GREEN),
                    ));
                }
            }
            Event::SoftBreak => {
                if self.in_cell {
                    self.cell.push(' ');
                } else {
                    self.cur.push(Span::raw(" "));
                }
            }
            Event::HardBreak => {
                if self.in_cell {
                    self.cell.push(' ');
                } else {
                    self.flush();
                }
            }
            Event::Rule => {
                self.gap();
                self.lines.push(Line::from(Span::styled(
                    "∕".repeat(40),
                    Style::default().fg(theme::OVERLAY0),
                )));
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.gap();
                self.heading = Some(level as u8);
            }
            Tag::Paragraph => {}
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::BlockQuote(_) => {
                self.gap();
                self.quote += 1;
            }
            Tag::CodeBlock(_) => {
                self.gap();
                self.in_code = true;
                self.code_buf.clear();
            }
            Tag::List(start) => {
                self.gap();
                self.lists.push(ListCtx {
                    ordered: start.is_some(),
                    next: start.unwrap_or(1),
                });
            }
            Tag::Item => self.start_item(),
            Tag::Link { .. } => {} // links render as plain text
            Tag::Image { .. } => {}
            Tag::Table(_) => {
                self.gap();
                self.table_active = true;
                self.table.clear();
                self.row.clear();
            }
            Tag::TableHead => self.row.clear(),
            Tag::TableRow => self.row.clear(),
            Tag::TableCell => {
                self.in_cell = true;
                self.cell.clear();
            }
            _ => {}
        }
    }

    fn end(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::Paragraph => self.gap(),
            TagEnd::Heading(_) => {
                self.heading = None;
                self.gap();
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::BlockQuote(_) => {
                self.quote = self.quote.saturating_sub(1);
                self.gap();
            }
            TagEnd::List(_) => {
                self.lists.pop();
                self.gap();
            }
            TagEnd::Item => self.flush(),
            TagEnd::CodeBlock => {
                for ln in self.code_buf.trim_end_matches('\n').split('\n') {
                    self.lines.push(Line::from(Span::styled(
                        ln.to_string(),
                        Style::default().fg(theme::TEXT).bg(CODE_BG),
                    )));
                }
                self.code_buf.clear();
                self.in_code = false;
                self.gap();
            }
            TagEnd::TableCell => {
                self.in_cell = false;
                self.row.push(std::mem::take(&mut self.cell));
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if !self.row.is_empty() {
                    self.table.push(std::mem::take(&mut self.row));
                }
            }
            TagEnd::Table => {
                self.table_active = false;
                self.lines.extend(render_table(&self.table));
                self.table.clear();
                self.gap();
            }
            _ => {}
        }
    }

    fn start_item(&mut self) {
        self.flush();
        let depth = self.lists.len().saturating_sub(1);
        let indent = "  ".repeat(depth);
        let marker = match self.lists.last_mut() {
            Some(ctx) if ctx.ordered => {
                let n = ctx.next;
                ctx.next += 1;
                format!("{n}. ")
            }
            _ => "• ".to_string(),
        };
        let glyph = Span::styled(
            format!("{indent}{marker}"),
            Style::default().fg(theme::MAUVE),
        );
        self.cur.push(glyph);
    }

    fn flush(&mut self) {
        if self.cur.is_empty() {
            return;
        }
        let mut spans: Vec<Span> = Vec::new();
        for _ in 0..self.quote {
            spans.push(Span::styled("▍ ", Style::default().fg(theme::OVERLAY1)));
        }
        spans.append(&mut self.cur);
        self.lines.push(Line::from(spans));
    }

    /// Push a blank line marking the `\n\n` gap between markdown blocks, unless
    /// one already sits at the end (keeps code blocks' interior tight).
    fn gap(&mut self) {
        self.flush();
        if !self.lines.last().is_some_and(|l| l.spans.is_empty()) {
            self.lines.push(Line::raw(""));
        }
    }

    fn style(&self) -> Style {
        let mut s = match self.heading {
            Some(1) => Style::default()
                .fg(theme::YELLOW)
                .add_modifier(Modifier::BOLD),
            Some(_) => Style::default().fg(theme::YELLOW),
            None => Style::default().fg(theme::TEXT),
        };
        if self.bold > 0 {
            s = s.add_modifier(Modifier::BOLD);
        }
        if self.italic > 0 {
            s = s.add_modifier(Modifier::ITALIC);
        }
        if self.strike > 0 {
            s = s.add_modifier(Modifier::CROSSED_OUT);
        }
        if self.quote > 0 && self.heading.is_none() {
            s = s.fg(theme::SUBTEXT).add_modifier(Modifier::ITALIC);
        }
        s
    }
}

/// Right-pad a table's cells into aligned columns and return them as lines, the
/// header row bolded.
fn render_table(rows: &[Vec<String>]) -> Vec<Line<'static>> {
    if rows.is_empty() {
        return Vec::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut widths = vec![0usize; cols];
    for r in rows {
        for (c, cell) in r.iter().enumerate() {
            widths[c] = widths[c].max(display_width(cell));
        }
    }
    let mut out = Vec::new();
    for (ri, r) in rows.iter().enumerate() {
        let mut spans = Vec::new();
        for (c, w) in widths.iter().enumerate() {
            let cell = r.get(c).cloned().unwrap_or_default();
            let pad = w.saturating_sub(display_width(&cell));
            let text = format!("{cell}{}", " ".repeat(pad));
            let style = if ri == 0 {
                Style::default()
                    .fg(theme::MAUVE)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::SUBTEXT)
            };
            spans.push(Span::styled(text, style));
            if c + 1 < cols {
                spans.push(Span::raw("  "));
            }
        }
        out.push(Line::from(spans));
    }
    out
}

/// Display width of a string in terminal cells (CJK wide chars count as 2).
fn display_width(s: &str) -> usize {
    use ratatui::buffer::CellWidth;
    s.chars()
        .map(|c| (c.to_string().cell_width() as usize).max(1))
        .sum()
}
