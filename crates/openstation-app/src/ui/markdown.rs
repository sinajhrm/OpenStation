//! The assistant's answers as Markdown (M8-2a9): OpenStation's own small
//! reader, no crate. It knows what models write in a chat answer:
//! paragraphs, `#` headings, `-` / `*` / `1.` lists (nested by indent),
//! `**bold**`, `` `code` ``, fenced code blocks and `---` rules. No tables,
//! no links, no pictures: their text is shown as written.
//!
//! Speed: an answer is read and laid out once ([`MdView`] keeps the laid-out
//! text by the answer's contents, the width and the look), so a frame with a
//! long answer on screen only hashes the text and paints what was laid out.
//! Only a different width or theme, or text still arriving, lays it out
//! again.
//!
//! A code block has Copy; a RAPID block (its fence says `rapid`, or its text
//! starts with `MODULE`) has "Open in Code tab" as well, which hands the
//! text to the Code tab's editor: a window action that changes nothing in
//! the station, so it has no engine command. A code block keeps its lines
//! (a wrapped RAPID statement would read as two) and scrolls sideways when
//! a line is wider than the panel.

use eframe::egui;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// A piece of a line: plain, **bold** or `code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    /// Plain text.
    Text(String),
    /// `**bold**`.
    Bold(String),
    /// `` `code` ``.
    Code(String),
}

/// One block of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// `# Heading` (level 1 to 6).
    Heading {
        /// How many `#`.
        level: u8,
        /// Its text.
        spans: Vec<Span>,
    },
    /// Lines of text, joined.
    Paragraph(Vec<Span>),
    /// A list item: its marker (`•` or `3.`), how deep it is nested
    /// (0 = not), its text.
    Item {
        /// `•` for `-` / `*` / `+`, else the number with its dot.
        marker: String,
        /// Nesting, by two spaces of indent.
        depth: usize,
        /// Its text.
        spans: Vec<Span>,
    },
    /// A fenced code block: the fence's first word (lower case, maybe
    /// empty) and its lines.
    Code {
        /// The language the fence names.
        lang: String,
        /// The code, without the fences.
        text: String,
    },
    /// `---`.
    Rule,
}

/// The text of `**bold**` and `` `code` `` spans within a line. An opening
/// mark with no closing one is text as written.
#[must_use]
pub fn spans(line: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let mut rest = line;
    let flush = |plain: &mut String, out: &mut Vec<Span>| {
        if !plain.is_empty() {
            out.push(Span::Text(std::mem::take(plain)));
        }
    };
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            flush(&mut plain, &mut out);
            out.push(Span::Code(after[..end].to_owned()));
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            flush(&mut plain, &mut out);
            out.push(Span::Bold(after[..end].to_owned()));
            rest = &after[end + 2..];
            continue;
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            plain.push(c);
        }
        rest = chars.as_str();
    }
    flush(&mut plain, &mut out);
    out
}

/// A list item's marker and text, if `line` (its indent taken off) starts
/// one.
fn item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(text) = line.strip_prefix(bullet) {
            return Some(("•".to_owned(), text));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        for end in [". ", ") "] {
            if let Some(text) = rest.strip_prefix(end) {
                return Some((format!("{}.", &line[..digits]), text));
            }
        }
    }
    None
}

/// A heading's level and text, if `line` is one.
fn heading(line: &str) -> Option<(u8, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let text = line[level..].strip_prefix(' ')?;
    Some((
        u8::try_from(level).unwrap_or(6),
        text.trim().trim_end_matches('#').trim_end(),
    ))
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

/// An answer's blocks. Lines of one paragraph (or one list item) are joined
/// with a space, as Markdown does; a blank line ends them. A fence that is
/// not closed (an answer still arriving) runs to the end.
#[must_use]
pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    // The paragraph or item being gathered: its lines so far.
    let mut open: Option<(Option<(String, usize)>, String)> = None;
    let close = |open: &mut Option<(Option<(String, usize)>, String)>, blocks: &mut Vec<Block>| {
        if let Some((kind, text)) = open.take() {
            let s = spans(text.trim());
            blocks.push(match kind {
                Some((marker, depth)) => Block::Item {
                    marker,
                    depth,
                    spans: s,
                },
                None => Block::Paragraph(s),
            });
        }
    };
    let mut lines = text.lines();
    while let Some(raw) = lines.next() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(fence) = trimmed.strip_prefix("```") {
            close(&mut open, &mut blocks);
            let lang = fence
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('`')
                .to_ascii_lowercase();
            let mut code: Vec<&str> = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                code.push(l.strip_prefix(&" ".repeat(indent)[..]).unwrap_or(l));
            }
            blocks.push(Block::Code {
                lang,
                text: code.join("\n"),
            });
            continue;
        }
        if trimmed.is_empty() {
            close(&mut open, &mut blocks);
            continue;
        }
        if let Some((level, t)) = heading(trimmed) {
            close(&mut open, &mut blocks);
            blocks.push(Block::Heading {
                level,
                spans: spans(t),
            });
            continue;
        }
        if is_rule(trimmed) && item(trimmed).is_none() {
            close(&mut open, &mut blocks);
            blocks.push(Block::Rule);
            continue;
        }
        if let Some((marker, t)) = item(trimmed) {
            close(&mut open, &mut blocks);
            open = Some((Some((marker, indent / 2)), t.to_owned()));
            continue;
        }
        match open.as_mut() {
            // A line that goes on: the paragraph or the item it follows.
            Some((_, text)) => {
                text.push(' ');
                text.push_str(trimmed);
            }
            None => open = Some((None, trimmed.to_owned())),
        }
    }
    close(&mut open, &mut blocks);
    blocks
}

/// A code block the Code tab can take: its fence says RAPID, or its text is
/// a RAPID module.
#[must_use]
pub fn opens_in_code_tab(lang: &str, text: &str) -> bool {
    lang.eq_ignore_ascii_case("rapid")
        || text
            .trim_start()
            .get(..6)
            .is_some_and(|w| w.eq_ignore_ascii_case("MODULE"))
}

/// What a click in an answer asks of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdAct {
    /// Copy this code.
    Copy(String),
    /// Open this RAPID in the Code tab.
    OpenInCode(String),
}

/// One block laid out.
enum Laid {
    Text {
        galley: Arc<egui::Galley>,
        /// A list item's marker, laid out, and the indent before it.
        marker: Option<(Arc<egui::Galley>, f32)>,
        /// Space above it.
        gap: f32,
    },
    Code {
        galley: Arc<egui::Galley>,
        lang: String,
        text: String,
        code_tab: bool,
    },
    Rule,
}

/// What an answer was laid out for: its width and its look.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    width: f32,
    size: f32,
    text: egui::Color32,
    strong: egui::Color32,
}

struct Entry {
    look: Look,
    used: u64,
    blocks: Vec<Laid>,
}

/// Answers laid out once and kept, by their contents (see the module
/// comment).
#[derive(Default)]
pub struct MdView {
    entries: HashMap<u64, Entry>,
    frame: u64,
    layouts: usize,
}

fn key(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl MdView {
    /// Call once a frame before showing answers: what the last frame did
    /// not show is let go.
    pub fn begin_frame(&mut self) {
        let last = self.frame;
        self.entries.retain(|_, e| e.used >= last);
        self.frame += 1;
    }

    /// How many answers were laid out since this view was made (a test
    /// reads it: frames that only show what was laid out add nothing).
    #[must_use]
    pub fn layouts(&self) -> usize {
        self.layouts
    }

    /// Show `text` as Markdown at the full width; what a click asks.
    pub fn show(&mut self, ui: &mut egui::Ui, text: &str) -> Option<MdAct> {
        let v = ui.visuals();
        let look = Look {
            width: ui.available_width().max(40.0),
            size: egui::TextStyle::Body.resolve(ui.style()).size,
            text: v.text_color(),
            strong: v.strong_text_color(),
        };
        let k = key(text);
        let fresh = self.entries.get(&k).is_none_or(|e| e.look != look);
        if fresh {
            let blocks = lay_out(ui, &parse(text), look);
            self.layouts += 1;
            self.entries.insert(
                k,
                Entry {
                    look,
                    used: self.frame,
                    blocks,
                },
            );
        }
        let entry = self.entries.get_mut(&k)?;
        entry.used = self.frame;
        paint(ui, k, &entry.blocks)
    }
}

/// The text format of a span in a block of body size `size`.
fn format_of(ui: &egui::Ui, span: &Span, size: f32, color: egui::Color32) -> egui::TextFormat {
    let v = ui.visuals();
    match span {
        Span::Text(_) => egui::TextFormat::simple(egui::FontId::proportional(size), color),
        Span::Bold(_) => {
            egui::TextFormat::simple(egui::FontId::proportional(size), v.strong_text_color())
        }
        Span::Code(_) => egui::TextFormat {
            font_id: egui::FontId::monospace(size * 0.92),
            color,
            background: v.extreme_bg_color,
            ..Default::default()
        },
    }
}

fn job_of(
    ui: &egui::Ui,
    spans: &[Span],
    size: f32,
    color: egui::Color32,
    width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for s in spans {
        let (Span::Text(t) | Span::Bold(t) | Span::Code(t)) = s;
        job.append(t, 0.0, format_of(ui, s, size, color));
    }
    job.wrap.max_width = width.max(20.0);
    job
}

/// Lay the blocks out for `look` (the expensive part, done once).
fn lay_out(ui: &egui::Ui, blocks: &[Block], look: Look) -> Vec<Laid> {
    let painter = ui.painter();
    let mut out = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        let gap = if i == 0 { 0.0 } else { 4.0 };
        out.push(match b {
            Block::Heading { level, spans } => {
                let size = look.size
                    * match level {
                        1 => 1.35,
                        2 => 1.2,
                        _ => 1.05,
                    };
                Laid::Text {
                    galley: painter.layout_job(job_of(ui, spans, size, look.strong, look.width)),
                    marker: None,
                    gap: gap + 2.0,
                }
            }
            Block::Paragraph(spans) => Laid::Text {
                galley: painter.layout_job(job_of(ui, spans, look.size, look.text, look.width)),
                marker: None,
                gap,
            },
            Block::Item {
                marker,
                depth,
                spans,
            } => {
                let indent = 4.0 + 14.0 * (*depth as f32);
                let m = painter.layout_job(job_of(
                    ui,
                    &[Span::Text(marker.clone())],
                    look.size,
                    look.text,
                    look.width,
                ));
                let used = indent + m.size().x + 6.0;
                Laid::Text {
                    galley: painter.layout_job(job_of(
                        ui,
                        spans,
                        look.size,
                        look.text,
                        look.width - used,
                    )),
                    marker: Some((m, indent)),
                    gap: if matches!(blocks.get(i.wrapping_sub(1)), Some(Block::Item { .. })) {
                        1.0
                    } else {
                        gap
                    },
                }
            }
            Block::Code { lang, text } => {
                let mut job = job_of(
                    ui,
                    &[Span::Text(text.clone())],
                    look.size * 0.92,
                    look.text,
                    look.width - 16.0,
                );
                for s in &mut job.sections {
                    s.format.font_id = egui::FontId::monospace(look.size * 0.92);
                }
                // Code keeps its lines: a wrapped RAPID statement would
                // read as two. The block scrolls sideways instead.
                job.wrap.max_width = f32::INFINITY;
                Laid::Code {
                    galley: painter.layout_job(job),
                    lang: lang.clone(),
                    text: text.clone(),
                    code_tab: opens_in_code_tab(lang, text),
                }
            }
            Block::Rule => Laid::Rule,
        });
    }
    out
}

/// Paint what was laid out (cheap: no text is laid out here); `answer` is
/// the answer's key, which keeps each code block's sideways scroll apart.
fn paint(ui: &mut egui::Ui, answer: u64, blocks: &[Laid]) -> Option<MdAct> {
    use crate::i18n::{WorkText as W, tw};
    let mut act = None;
    for (i, b) in blocks.iter().enumerate() {
        match b {
            Laid::Text {
                galley,
                marker,
                gap,
            } => {
                ui.add_space(*gap);
                match marker {
                    Some((m, indent)) => {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_space(*indent);
                            ui.add(egui::Label::new(Arc::clone(m)));
                            ui.add(egui::Label::new(Arc::clone(galley)).selectable(true));
                        });
                    }
                    None => {
                        ui.add(egui::Label::new(Arc::clone(galley)).selectable(true));
                    }
                }
            }
            Laid::Code {
                galley,
                lang,
                text,
                code_tab,
            } => {
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if !lang.is_empty() {
                                ui.label(egui::RichText::new(lang.as_str()).small().weak());
                            }
                            if ui.small_button(tw(W::MdCopy)).clicked() {
                                act = Some(MdAct::Copy(text.clone()));
                            }
                            if *code_tab
                                && ui
                                    .small_button(tw(W::MdOpenCode))
                                    .on_hover_text(tw(W::MdOpenCodeTip))
                                    .clicked()
                            {
                                act = Some(MdAct::OpenInCode(text.clone()));
                            }
                        });
                        // Lines longer than the panel scroll sideways.
                        egui::ScrollArea::horizontal()
                            .id_salt(("md_code", answer, i))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(Arc::clone(galley)).selectable(true));
                            });
                    });
            }
            Laid::Rule => {
                ui.add_space(2.0);
                ui.separator();
            }
        }
    }
    act
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn t(s: &str) -> Span {
        Span::Text(s.to_owned())
    }

    /// Headings, paragraphs joined over lines, both kinds of list with
    /// nesting, inline code and bold, fences with and without a language, a
    /// rule; marks without their pair stay text.
    #[test]
    fn markdown_blocks_parse() {
        let text = "# Reach check\n\nAll **12 targets** are in\nreach; see `Path_10`.\n\n\
                    - first\n- second goes\n  on here\n  - nested\n1. one\n12) twelve\n\n\
                    ```rapid\nMODULE M\n  PROC main()\n  ENDPROC\nENDMODULE\n```\n---\n\
                    ### Notes ###\nA * star, a lone ` tick and **unclosed\n```\nplain code";
        let blocks = parse(text);
        assert_eq!(
            blocks,
            [
                Block::Heading {
                    level: 1,
                    spans: vec![t("Reach check")]
                },
                Block::Paragraph(vec![
                    t("All "),
                    Span::Bold("12 targets".into()),
                    t(" are in reach; see "),
                    Span::Code("Path_10".into()),
                    t("."),
                ]),
                Block::Item {
                    marker: "•".into(),
                    depth: 0,
                    spans: vec![t("first")]
                },
                Block::Item {
                    marker: "•".into(),
                    depth: 0,
                    spans: vec![t("second goes on here")]
                },
                Block::Item {
                    marker: "•".into(),
                    depth: 1,
                    spans: vec![t("nested")]
                },
                Block::Item {
                    marker: "1.".into(),
                    depth: 0,
                    spans: vec![t("one")]
                },
                Block::Item {
                    marker: "12.".into(),
                    depth: 0,
                    spans: vec![t("twelve")]
                },
                Block::Code {
                    lang: "rapid".into(),
                    text: "MODULE M\n  PROC main()\n  ENDPROC\nENDMODULE".into()
                },
                Block::Rule,
                Block::Heading {
                    level: 3,
                    spans: vec![t("Notes")]
                },
                Block::Paragraph(vec![t("A * star, a lone ` tick and **unclosed")]),
                // Not closed: runs to the end (an answer still arriving).
                Block::Code {
                    lang: String::new(),
                    text: "plain code".into()
                },
            ]
        );
        // A `#` without a space is text; `**` with nothing inside too.
        assert_eq!(
            parse("#hashtag ****"),
            [Block::Paragraph(vec![t("#hashtag ****")])]
        );
        assert_eq!(parse(""), []);
        assert_eq!(parse("\n\n  \n"), []);
    }

    /// A RAPID block offers the Code tab: by its fence, or by its text
    /// starting with MODULE; other code does not.
    #[test]
    fn rapid_block_offers_code_tab() {
        assert!(opens_in_code_tab("rapid", "PROC x()\nENDPROC"));
        assert!(opens_in_code_tab("RAPID", ""));
        assert!(opens_in_code_tab("", "\n  MODULE Plate\nENDMODULE"));
        assert!(opens_in_code_tab("text", "module lower\nendmodule"));
        assert!(!opens_in_code_tab("python", "print('MODULE')"));
        assert!(!opens_in_code_tab("", "MoveL p10, v100, z1, tool0;"));
        assert!(!opens_in_code_tab("", "MOD"));
        let blocks = parse("```\nMODULE M\nENDMODULE\n```\n```json\n{}\n```");
        let offers: Vec<bool> = blocks
            .iter()
            .map(|b| match b {
                Block::Code { lang, text } => opens_in_code_tab(lang, text),
                _ => panic!("{b:?}"),
            })
            .collect();
        assert_eq!(offers, [true, false]);
    }

    /// In a narrow panel a paragraph wraps, but a code block keeps one row
    /// per line: its long lines scroll sideways instead.
    #[test]
    fn code_lines_are_not_wrapped_in_a_narrow_panel() {
        let text = "A paragraph long enough to wrap more than once in a panel this narrow.\n\n\
                    ```rapid\nMoveL Offs(pTable, 100, 200, 50), v1000, z10, tTorch\\WObj:=wTable;\nENDPROC\n```";
        let ctx = egui::Context::default();
        let mut rows = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let look = Look {
                width: 120.0,
                size: 13.0,
                text: egui::Color32::WHITE,
                strong: egui::Color32::WHITE,
            };
            let laid = lay_out(ui, &parse(text), look);
            let count = |l: &Laid| match l {
                Laid::Text { galley, .. } | Laid::Code { galley, .. } => galley.rows.len(),
                Laid::Rule => 0,
            };
            rows = Some((count(&laid[0]), count(&laid[1])));
        });
        // Nothing draws the font textures here.
        out.textures_delta.clear();
        let (paragraph, code) = rows.unwrap();
        assert!(paragraph > 1, "the paragraph has {paragraph} rows");
        assert_eq!(code, 2, "one row per line of code");
    }

    /// Multi-byte characters are never split by the span reader.
    #[test]
    fn spans_keep_every_character() {
        assert_eq!(
            spans("° **à** `é`ü"),
            [
                t("° "),
                Span::Bold("à".into()),
                t(" "),
                Span::Code("é".into()),
                t("ü")
            ]
        );
    }
}
