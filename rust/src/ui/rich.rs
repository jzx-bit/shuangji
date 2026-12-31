mod code;
pub(super) mod live;
use super::*;
use egui::{
    TextBuffer, TextFormat,
    text::{CCursor, CCursorRange, LayoutJob},
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{ops::Range, sync::Arc};

pub(super) fn strong_family() -> FontFamily {
    FontFamily::Name("plan-bold".into())
}

fn load_bold(ctx: &Context) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let id = egui::Id::new("bold_font_requested");
    if ctx.data(|data| data.get_temp::<bool>(id)).is_some() {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(id, true));
    #[cfg(not(windows))]
    let (file, index) = (
        PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"),
        2,
    );
    #[cfg(windows)]
    let (file, index) = (
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or_default()).join("Fonts/msyhbd.ttc"),
        0,
    );
    if let Ok(bytes) = fs::read(file) {
        let mut font = FontData::from_owned(bytes);
        font.index = index;
        ctx.add_font(FontInsert::new(
            "plan-bold",
            font,
            vec![InsertFontFamily {
                family: strong_family(),
                priority: FontPriority::Highest,
            }],
        ));
        ctx.request_repaint();
    }
}

pub(super) fn snippet(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return String::new();
    };
    let excerpt = |line: &str| line.chars().take(100).collect::<String>();
    if first.starts_with("```") || first.starts_with("~~~") {
        let token = first
            .trim_start_matches(['`', '~'])
            .split_whitespace()
            .next()
            .unwrap_or_default();
        let label = code::LANGUAGES
            .iter()
            .find(|(_, key)| !token.is_empty() && key.eq_ignore_ascii_case(token))
            .map_or(
                if token.is_empty() { "代码" } else { token },
                |&(name, _)| name,
            );
        let code = lines.next().unwrap_or_default();
        return format!("{label} · {}", excerpt(code));
    }
    let text = &excerpt(first);
    let options = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut snippet = String::new();
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Text(part) | Event::Code(part) | Event::Html(part) | Event::InlineHtml(part) => {
                snippet.push_str(&part)
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item)
                if !snippet.is_empty() =>
            {
                break;
            }
            _ => {}
        }
    }
    snippet
}

#[derive(Clone, Copy)]
enum Format {
    Wrap(&'static str),
    Prefix(&'static str),
    Fence(&'static str),
}

fn apply(text: &mut dyn TextBuffer, range: Range<usize>, format: Format) -> Range<usize> {
    let start = text.byte_index_from_char_index(range.start);
    let end = text.byte_index_from_char_index(range.end);
    if let Format::Fence(language) = format
        && let Some(updated) = code::retag(text, start, end, &range, language)
    {
        return updated;
    }
    let raw = text.as_str();
    match format {
        Format::Wrap(marker) => {
            let n = marker.len();
            if raw[..start].ends_with(marker) && raw[end..].starts_with(marker) {
                text.delete_char_range(range.end..range.end + n);
                text.delete_char_range(range.start - n..range.start);
                return range.start - n..range.end - n;
            }
            text.insert_text(marker, range.end);
            text.insert_text(marker, range.start);
            range.start + n..range.end + n
        }
        Format::Fence(language) => {
            let selected = &raw[start..end];
            let length = selected
                .split(|ch| ch != '`')
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = "`".repeat(3.max(length + 1));
            let before = if start == 0 || raw[..start].ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let after = if end == raw.len() || raw[end..].starts_with('\n') {
                ""
            } else {
                "\n"
            };
            let open = format!("{before}{fence}{language}\n");
            let close = format!("\n{fence}{after}");
            text.insert_text(&close, range.end);
            let added = text.insert_text(&open, range.start);
            range.start + added..range.end + added
        }
        Format::Prefix(prefix) => {
            let first = raw[..start].rfind('\n').map_or(0, |i| i + 1);
            let last = if end > start && raw[..end].ends_with('\n') {
                end - 1
            } else {
                end + raw[end..].find('\n').unwrap_or(raw.len() - end)
            };
            let lines = &raw[first..last];
            let marker = |i: usize| {
                if prefix == "1. " {
                    format!("{}. ", i + 1)
                } else {
                    prefix.to_owned()
                }
            };
            let remove = lines
                .split('\n')
                .enumerate()
                .all(|(i, line)| line.starts_with(&marker(i)));
            let replacement = lines
                .split('\n')
                .enumerate()
                .map(|(i, line)| {
                    if remove {
                        line[marker(i).len()..].to_owned()
                    } else {
                        format!("{}{line}", marker(i))
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let from = raw[..first].chars().count();
            let to = from + lines.chars().count();
            text.delete_char_range(from..to);
            let length = text.insert_text(&replacement, from);
            if range.is_empty() {
                from + length..from + length
            } else {
                from..from + length
            }
        }
    }
}

fn toolbar_action(ui: &mut Ui, id: egui::Id, shortcut: &str, in_code: bool) -> Option<Format> {
    let mut command = None;
    let focused = !in_code && ui.memory(|m| m.has_focus(id));
    ui.horizontal_wrapped(|ui| {
        let narrow = ui.available_width() < 446.;
        ui.spacing_mut().item_spacing.x = if narrow { 2. } else { 5. };
        ui.spacing_mut().button_padding = vec2(if narrow { 3. } else { 6. }, 4.);
        let mut overflow = Vec::new();
        for (label, hint, format) in [
            ("H", "标题", Format::Prefix("## ")),
            ("B", "加粗 · Ctrl+B", Format::Wrap("**")),
            ("I", "斜体 · Ctrl+I", Format::Wrap("*")),
            ("S", "删除线", Format::Wrap("~~")),
            ("•", "无序列表", Format::Prefix("- ")),
            ("1.", "编号列表", Format::Prefix("1. ")),
            ("清单", "可勾选清单", Format::Prefix("- [ ] ")),
            ("引用", "引用", Format::Prefix("> ")),
            ("<>", "行内代码", Format::Wrap("`")),
        ] {
            if narrow && matches!(label, "S" | "1." | "引用" | "<>") {
                overflow.push((hint, format));
                continue;
            }
            let text = RichText::new(label).size(14.);
            let text = match label {
                "S" => text.strikethrough(),
                "I" => text.italics(),
                "B" | "H" => text.font(style::heading_font(14.)),
                _ => text,
            };
            if ui
                .add_enabled(
                    !in_code,
                    Button::new(text)
                        .min_size(vec2(if narrow { 26. } else { 30. }, 30.))
                        .corner_radius(7)
                        .frame_when_inactive(false)
                        .stroke(Stroke::NONE),
                )
                .on_hover_text(hint)
                .on_disabled_hover_text("在正文中使用此格式")
                .clicked()
            {
                command = Some(format);
            }
        }
        if narrow {
            ui.add_enabled_ui(!in_code, |ui| {
                ui.menu_button("···", |ui| {
                    for (hint, format) in overflow {
                        if ui.button(hint).clicked() {
                            command = Some(format);
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("更多格式");
            });
        }
        if ui
            .add(
                Button::new(RichText::new("代码块").color(palette().accent))
                    .min_size(vec2(58., 30.))
                    .fill(palette().selected)
                    .stroke(Stroke::NONE),
            )
            .on_hover_text(if in_code {
                format!(
                    "插入代码块 · {shortcut}\nTab 缩进，Shift+Tab 取消缩进\n在代码末尾按 ↓ 回到正文"
                )
            } else {
                format!("插入代码块 · {shortcut}")
            })
            .clicked()
        {
            command = Some(Format::Fence(""));
        }
    });
    ui.separator();
    if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::B)) {
        command = Some(Format::Wrap("**"));
    }
    if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::I)) {
        command = Some(Format::Wrap("*"));
    }
    command
}

pub(super) fn toolbar(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut dyn TextBuffer,
    insert: bool,
    shortcut: &str,
) -> bool {
    let button = toolbar_action(ui, id, shortcut, false);
    let Some(command) = button.or_else(|| insert.then_some(Format::Fence(""))) else {
        return false;
    };
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let len = text.as_str().chars().count();
    let range = state
        .cursor
        .char_range()
        .map_or(len..len, |c| c.as_sorted_char_range());
    let range = apply(text, range.start.min(len)..range.end.min(len), command);
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(range.start),
        CCursor::new(range.end),
    )));
    TextEdit::store_state(ui.ctx(), id, state);
    ui.memory_mut(|m| m.request_focus(id));
    true
}

pub(super) fn editor(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut dyn TextBuffer,
    rows: usize,
    limit: usize,
) -> bool {
    let bands = ui.painter().add(egui::Shape::Noop);
    let output = TextEdit::multiline(text)
        .layouter(&mut code::layout)
        .id(id)
        .font(FontId::proportional(15.))
        .hint_text(RichText::new("输入 Markdown…").weak())
        .frame(false)
        .margin(Margin::symmetric(10, 7))
        .char_limit(limit)
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .show(ui);
    ui.painter().set(bands, code::source_bands(&output));
    output.response.changed()
}

#[derive(Default)]
struct Block {
    job: LayoutJob,
    prefix: String,
    check: Option<(usize, bool)>,
    indent: usize,
    quote: bool,
    code: Option<String>,
    rule: bool,
}

fn blocks(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut result = Vec::new();
    let mut block = Block::default();
    if !text.contains("```")
        && !text.contains("~~~")
        && let Some(language) = code::detect(text)
    {
        block.code = Some(code::append(&mut block.job, text, language));
        return vec![block];
    }
    let mut lists = Vec::new();
    let mut inline = Vec::new();
    let mut quote_depth = 0;
    let mut font_size = 15.;
    let mut links = Vec::new();
    let flush = |block: &mut Block, out: &mut Vec<Block>| {
        if !block.job.text.is_empty() || block.check.is_some() || block.rule {
            if let Some(language) = block.code.take() {
                let source = std::mem::take(&mut block.job.text);
                block.code = Some(code::append(&mut block.job, &source, &language));
            }
            out.push(std::mem::take(block));
        } else {
            *block = Block::default();
        }
    };
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        let mut code = false;
        let content = match event {
            Event::Start(Tag::Heading { level, .. }) => {
                font_size = match level as u8 {
                    1 => 24.,
                    2 => 20.,
                    _ => 17.,
                };
                continue;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                quote_depth += 1;
                continue;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut block, &mut result);
                quote_depth -= 1;
                continue;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut block, &mut result);
                block.code = Some(code::tag(&kind));
                continue;
            }
            Event::Start(Tag::List(first)) => {
                flush(&mut block, &mut result);
                lists.push(first);
                continue;
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut block, &mut result);
                lists.pop();
                continue;
            }
            Event::Start(Tag::Item) => {
                block.indent = lists.len().saturating_sub(1);
                block.prefix = match lists.last_mut().unwrap() {
                    Some(n) => {
                        let label = format!("{n}.");
                        *n += 1;
                        label
                    }
                    None => "•".into(),
                };
                continue;
            }
            Event::TaskListMarker(checked) => {
                block.check = Some((range.start + 1, checked));
                continue;
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::Item,
            ) => {
                flush(&mut block, &mut result);
                font_size = 15.;
                continue;
            }
            Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) => {
                inline.push(tag.to_end());
                continue;
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                inline.pop();
                continue;
            }
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                links.push(dest_url);
                continue;
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let url = links.pop().unwrap();
                if block.job.text.ends_with(url.as_ref()) {
                    continue;
                }
                format!(" ({url})").into()
            }
            Event::Text(value) | Event::Html(value) | Event::InlineHtml(value) => value,
            Event::Code(value) => {
                code = true;
                value
            }
            Event::SoftBreak | Event::HardBreak => "\n".into(),
            Event::Rule => {
                block.rule = true;
                flush(&mut block, &mut result);
                continue;
            }
            _ => continue,
        };
        if block.code.is_some() {
            block.job.text.push_str(&content);
            continue;
        }
        let theme = palette();
        block.quote = quote_depth > 0;
        let done = block.check.is_some_and(|(_, checked)| checked);
        let strong = inline.contains(&TagEnd::Strong);
        let size = font_size;
        let color = if done || block.quote {
            theme.muted
        } else if code || !links.is_empty() || strong {
            theme.accent
        } else {
            theme.ink
        };
        let format = TextFormat {
            font_id: if code {
                FontId::monospace(14.)
            } else if strong || font_size > 15. {
                FontId::new(size, strong_family())
            } else {
                FontId::proportional(size)
            },
            line_height: Some(size * 1.6),
            color,
            background: if code {
                theme.code
            } else {
                Color32::TRANSPARENT
            },
            italics: inline.contains(&TagEnd::Emphasis),
            strikethrough: if done || inline.contains(&TagEnd::Strikethrough) {
                Stroke::new(1., color)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        block.job.append(&content, 0., format);
    }
    flush(&mut block, &mut result);
    result
}

#[derive(Default)]
struct Markdown;
impl egui::cache::ComputerMut<(&str, Color32, Color32), Arc<Vec<Block>>> for Markdown {
    fn compute(&mut self, (text, _, _): (&str, Color32, Color32)) -> Arc<Vec<Block>> {
        Arc::new(blocks(text))
    }
}

pub(super) fn show(ui: &mut Ui, text: &mut dyn TextBuffer) -> bool {
    let mut toggled = None;
    let content = ui.memory_mut(|mem| {
        mem.caches
            .cache::<egui::cache::FrameCache<Arc<Vec<Block>>, Markdown>>()
            .get((text.as_str(), palette().ink, palette().accent))
    });
    if content.iter().any(|b| {
        b.job
            .sections
            .iter()
            .any(|s| matches!(s.format.font_id.family, FontFamily::Name(_)))
    }) {
        load_bold(ui.ctx());
    }
    for (index, block) in content.iter().enumerate() {
        if block.rule {
            ui.separator();
            continue;
        }
        if let Some(language) = &block.code {
            ui.push_id(index, |ui| code::show(ui, language, &block.job));
            continue;
        }
        let mut frame = Frame::new();
        if block.quote {
            frame = frame
                .fill(palette().side)
                .inner_margin(Margin::same(10))
                .corner_radius(7);
        }
        let response = frame.show(ui, |ui| {
            ui.horizontal_top(|ui| {
                if block.indent > 0 {
                    ui.add_space(14. * block.indent.min(5) as f32);
                }
                if let Some((index, mut checked)) = block.check {
                    if ui.checkbox(&mut checked, "").changed() {
                        toggled = Some((index, checked));
                    }
                } else if !block.prefix.is_empty() {
                    ui.label(
                        RichText::new(&block.prefix)
                            .color(palette().accent)
                            .size(14.),
                    );
                }
                ui.add(egui::Label::new(block.job.clone()).wrap().selectable(true));
            });
        });
        if block.quote {
            ui.painter().vline(
                response.response.rect.left() + 2.,
                response.response.rect.y_range(),
                Stroke::new(3., palette().accent),
            );
        }
    }
    if let Some((byte, checked)) = toggled {
        let index = text.as_str()[..byte].chars().count();
        text.delete_char_range(index..index + 1);
        text.insert_text(if checked { "x" } else { " " }, index);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_display_keeps_unicode_and_strikes_checked_items() {
        assert_eq!(snippet("## **发布**安排"), "发布安排");
        assert_eq!(snippet("~~~sql\nSELECT 1;\n~~~"), "SQL · SELECT 1;");
        let parsed = blocks("- [x] 完成\n- [ ] 继续\n\n[![图](a.png)](https://example.org)");
        assert!(!parsed[0].job.sections[0].format.strikethrough.is_empty());
        assert!(parsed[1].job.sections[0].format.strikethrough.is_empty());
        assert!(parsed[2].job.text.contains("example.org"));
    }

    #[test]
    fn code_copy_keeps_indentation_without_markdown_fences() {
        let parsed = blocks("~~~sql\nSELECT 1\n  FROM 表;\n~~~\n\n~~~\n~~~\n\n说明");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].code.as_deref(), Some("SQL"));
        assert_eq!(parsed[0].job.text, "SELECT 1\n  FROM 表;\n");
        assert!(parsed[1].code.is_none());
    }

    #[test]
    fn unicode_selection_and_check_positions() {
        let mut text = String::from("中文标题\n第一项\n第二项");
        let selected = apply(&mut text, 5..12, Format::Prefix("- [ ] "));
        assert_eq!(text, "中文标题\n- [ ] 第一项\n- [ ] 第二项");
        let parsed = blocks(&text);
        let markers = parsed
            .iter()
            .filter_map(|block| block.check)
            .collect::<Vec<_>>();
        assert_eq!(markers.len(), 2);
        for (index, _) in markers {
            assert_eq!(&text[index - 1..index + 2], "[ ]");
        }
        apply(&mut text, selected, Format::Prefix("- [ ] "));
        let selected = apply(&mut text, 5..12, Format::Prefix("1. "));
        assert_eq!(text, "中文标题\n1. 第一项\n2. 第二项");
        apply(&mut text, selected, Format::Prefix("1. "));
        let inner = apply(&mut text, 0..4, Format::Wrap("**"));
        assert!(text.starts_with("**中文标题**"));
        apply(&mut text, inner, Format::Wrap("**"));
        assert_eq!(text, "中文标题\n第一项\n第二项");
    }
}
