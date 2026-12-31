use super::*;
use egui::{Id, Modifiers};
use pulldown_cmark::CodeBlockKind;

pub(in crate::ui) struct Options<'a> {
    pub insert: bool,
    pub composing: bool,
    pub shortcut: &'a str,
    pub limit: usize,
}

#[derive(Default)]
pub(in crate::ui) struct Live {
    too_long: bool,
    deferred: Option<Format>,
    history: Option<egui::util::undoer::Undoer<Arc<str>>>,
    previous_edit: Option<(usize, f64)>,
    active: usize,
    generation: u64,
    // Keep an unfenced JSON document editable while its syntax is temporarily invalid.
    implicit: Option<&'static str>,
    initialized: bool,
    focus: bool,
}

#[derive(Debug)]
struct Part {
    span: Range<usize>,
    body: Range<usize>,
    language: Option<String>,
}

impl Part {
    fn prose(range: Range<usize>) -> Self {
        Self {
            span: range.clone(),
            body: range,
            language: None,
        }
    }

    fn code(&self) -> bool {
        self.language.is_some()
    }

    fn replace(&self, raw: &str, value: &str) -> String {
        let mut output = raw.to_owned();
        if !self.code() {
            if self.span.is_empty()
                && self.span.start > 0
                && !raw[..self.span.start].ends_with('\n')
                && !value.is_empty()
            {
                output.insert_str(self.span.start, &format!("\n{value}"));
            } else {
                output.replace_range(self.body.clone(), value);
            }
            return output;
        }
        if self.span == self.body {
            return value.to_owned();
        }
        let open = &raw[self.span.start..self.body.start];
        let close = &raw[self.body.end..self.span.end];
        let marker = open.chars().next().unwrap();
        let old_len = open.chars().take_while(|c| *c == marker).count();
        let needed = value
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                (trimmed.len() >= old_len && trimmed.chars().all(|c| c == marker))
                    .then_some(trimmed.len() + 1)
            })
            .max()
            .unwrap_or(old_len);
        let separator = if close.starts_with(['\n', '\r']) || value.is_empty() {
            ""
        } else if open.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        if needed > old_len {
            let fence = marker.to_string().repeat(needed);
            let head = open.trim_start_matches(marker);
            let tail = close.trim_start();
            let replacement = format!(
                "{fence}{head}{value}{separator}{}{fence}{}",
                &close[..close.len() - tail.len()],
                tail.trim_start_matches(marker)
            );
            output.replace_range(self.span.clone(), &replacement);
        } else {
            output.replace_range(self.body.clone(), &format!("{value}{separator}"));
        }
        output
    }
}

#[derive(Default)]
struct Parsed;
impl egui::cache::ComputerMut<&str, Arc<Vec<Part>>> for Parsed {
    fn compute(&mut self, raw: &str) -> Arc<Vec<Part>> {
        Arc::new(parts(raw))
    }
}

fn parts(raw: &str) -> Vec<Part> {
    let mut result = Vec::new();
    let mut pos = 0;
    let mut depth = 0;
    if raw.contains("```") || raw.contains("~~~") {
        for (event, span) in Parser::new(raw).into_offset_iter() {
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth -= 1,
                _ => continue,
            }
            let Event::Start(Tag::CodeBlock(kind @ CodeBlockKind::Fenced(_))) = event else {
                continue;
            };
            // Nested list and quote prefixes belong to Markdown, never to editable code.
            if depth != 1 || span.start > 0 && !raw[..span.start].ends_with('\n') {
                continue;
            }
            let block = &raw[span.clone()];
            let Some((open, _)) = block.split_once('\n') else {
                continue;
            };
            let marker = open.chars().next().unwrap();
            let fence_len = open.chars().take_while(|c| *c == marker).count();
            let close = block.rsplit_once('\n').unwrap().1;
            if close.trim().len() < fence_len || !close.trim().chars().all(|c| c == marker) {
                continue;
            }
            let begin = span.start + open.len() + 1;
            let mut end = span.end - close.len();
            if end > begin {
                end -= 1;
                if end > begin && raw.as_bytes()[end - 1] == b'\r' {
                    end -= 1;
                }
            }
            let before = raw[pos..span.start]
                .strip_suffix('\n')
                .unwrap_or(&raw[pos..span.start]);
            let before = before.strip_suffix('\r').unwrap_or(before);
            if !before.trim().is_empty() {
                result.push(Part::prose(pos..pos + before.len()));
            }
            pos = span.end;
            if raw[pos..].starts_with("\r\n") {
                pos += 2;
            } else if raw[pos..].starts_with('\n') {
                pos += 1;
            }
            result.push(Part {
                span,
                body: begin..end,
                language: Some(code::tag(&kind)),
            });
        }
    }
    result.push(Part::prose(pos..raw.len()));
    result
}

fn selection(ctx: &Context, id: Id, value: &str) -> Range<usize> {
    let len = value.chars().count();
    TextEdit::load_state(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .map_or(len..len, |c| {
            let r = c.as_sorted_char_range();
            r.start.min(len)..r.end.min(len)
        })
}

fn focus(ctx: &Context, id: Id, range: Range<usize>) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(range.start),
        CCursor::new(range.end),
    )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

fn indent(value: &mut String, range: Range<usize>, key: Key, shift: bool) -> Range<usize> {
    let start = value.byte_index_from_char_index(range.start);
    let end = value.byte_index_from_char_index(range.end);
    let line = value[..start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = &value[line..start];
    let (bytes, insert, selection) = if key == Key::Enter {
        let margin = &prefix[..prefix.len() - prefix.trim_start_matches([' ', '\t']).len()];
        let deeper = prefix.trim_end().ends_with(['{', '[', '(']);
        let mut add = format!("\n{margin}{}", if deeper { "  " } else { "" });
        let cursor = range.start + add.chars().count();
        if deeper && value[end..].starts_with(['}', ']', ')']) {
            add.push('\n');
            add.push_str(margin);
        }
        (start..end, add, cursor..cursor)
    } else if range.is_empty() && !shift {
        let at = range.start + 2;
        (start..end, "  ".to_owned(), at..at)
    } else {
        let last = if end > start && value[..end].ends_with('\n') {
            end - 1
        } else {
            end + value[end..].find('\n').unwrap_or(value.len() - end)
        };
        let original = &value[line..last];
        let replacement = original
            .split('\n')
            .map(|line| {
                if shift {
                    line.strip_prefix("  ")
                        .or_else(|| line.strip_prefix([' ', '\t']))
                        .unwrap_or(line)
                        .to_owned()
                } else {
                    format!("  {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let from = value[..line].chars().count();
        let to = from + replacement.chars().count();
        let cursor = if range.is_empty() {
            let at = range
                .start
                .saturating_sub(original.len() - replacement.len())
                .max(from);
            at..at
        } else {
            from..to
        };
        (line..last, replacement, cursor)
    };
    value.replace_range(bytes, &insert);
    selection
}

// Validate separately, then change only whitespace. A JSON value round-trip can
// reorder or drop duplicate keys and round large numbers.
fn format_json(input: &str, pretty: bool) -> Result<String, serde_json::Error> {
    serde_json::from_str::<serde_json::Value>(input)?;
    let mut result = String::with_capacity(input.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut last = ' ';
    let newline = |s: &mut String, depth: usize| {
        if pretty {
            s.push('\n');
            s.push_str(&"  ".repeat(depth));
        }
    };
    for c in input.chars() {
        if quoted {
            result.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        let closing = matches!(c, ']' | '}');
        let opened = matches!(last, '[' | '{');
        if closing {
            depth -= 1;
            if !opened {
                newline(&mut result, depth);
            }
        } else if opened || last == ',' {
            newline(&mut result, depth);
        }
        result.push(c);
        match c {
            '"' => quoted = true,
            '{' | '[' => depth += 1,
            ':' if pretty => result.push(' '),
            _ => {}
        }
        last = c;
    }
    Ok(result)
}

#[derive(Default)]
struct Highlight;
impl egui::cache::ComputerMut<(&str, &str, Color32), Arc<LayoutJob>> for Highlight {
    fn compute(&mut self, (text, tag, _): (&str, &str, Color32)) -> Arc<LayoutJob> {
        let mut job = LayoutJob::default();
        code::append(&mut job, text, tag);
        Arc::new(job)
    }
}

#[derive(Default)]
struct Check;
impl egui::cache::ComputerMut<&str, Option<(usize, usize)>> for Check {
    fn compute(&mut self, text: &str) -> Option<(usize, usize)> {
        serde_json::from_str::<serde_json::Value>(text)
            .err()
            .map(|e| (e.line(), e.column()))
    }
}

enum Edit {
    Replace(String),
    Language(&'static str),
    Remove,
    Next,
}

fn has_text_event(ui: &Ui) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Text(_)
                    | egui::Event::Paste(_)
                    | egui::Event::Cut
                    | egui::Event::Ime(_)
            )
        })
    })
}

fn code_box(ui: &mut Ui, id: Id, source: &str, tag: &str, composing: bool) -> Option<Edit> {
    let mut value = source.to_owned();
    let mut action = None;
    let focused = ui.memory(|m| m.has_focus(id));
    let auto = matches!(tag, "" | "auto");
    let lang = if auto && value.trim_start().starts_with(['{', '[']) {
        "json"
    } else if auto {
        code::detect(&value).unwrap_or("")
    } else {
        tag
    };
    let label = code::LANGUAGES
        .iter()
        .find(|(_, key)| *key == lang && !lang.is_empty())
        .map_or(
            if lang.is_empty() {
                "选择语言"
            } else {
                lang
            },
            |&(name, _)| name,
        )
        .to_owned();
    let json = lang == "json";
    let lang = lang.to_owned();
    if focused && !composing && ui.is_enabled() && !has_text_event(ui) {
        let range = selection(ui.ctx(), id, &value);
        let key = ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                Some((Key::Enter, false))
            } else if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                Some((Key::Tab, true))
            } else if i.consume_key(Modifiers::NONE, Key::Tab) {
                Some((Key::Tab, false))
            } else {
                None
            }
        });
        if let Some((key, shift)) = key {
            let range = indent(&mut value, range, key, shift);
            focus(ui.ctx(), id, range);
        } else if source.is_empty()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace))
        {
            return Some(Edit::Remove);
        } else if range.is_empty()
            && range.start == value.chars().count()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))
        {
            return Some(Edit::Next);
        }
    }
    code::frame(focused).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut layouter = |ui: &Ui, t: &dyn TextBuffer, width: f32| {
            let job = ui.memory_mut(|m| {
                m.caches
                    .cache::<egui::cache::FrameCache<Arc<LayoutJob>, Highlight>>()
                    .get((t.as_str(), lang.as_str(), palette().ink))
            });
            let mut job = (*job).clone();
            job.wrap.max_width = width;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        ui.horizontal_top(|ui| {
            let left = ui.next_widget_position();
            let gutter = if ui.available_width() >= 345. {
                30.
            } else {
                0.
            };
            if gutter > 0. {
                ui.add_space(gutter);
            }
            let output = TextEdit::multiline(&mut value)
                .id(id)
                .frame(false)
                .lock_focus(true)
                .desired_width(f32::INFINITY)
                .desired_rows(2)
                .font(FontId::monospace(15.))
                .margin(Margin::symmetric(2, 3))
                .layouter(&mut layouter)
                .hint_text(RichText::new("输入或粘贴代码").weak())
                .show(ui);
            if gutter > 0. {
                let mut number = 1;
                let mut first = true;
                for row in &output.galley.rows {
                    let y = output.galley_pos.y + row.rect().center().y;
                    if first && ui.clip_rect().y_range().contains(y) {
                        ui.painter().text(
                            pos2(left.x + gutter - 10., y),
                            Align2::RIGHT_CENTER,
                            number,
                            FontId::monospace(12.),
                            palette().muted,
                        );
                    }
                    if row.ends_with_newline {
                        number += 1;
                    }
                    first = row.ends_with_newline;
                }
                ui.painter().vline(
                    left.x + gutter - 3.,
                    output.response.rect.y_range(),
                    Stroke::new(1., palette().code_border),
                );
            }
        });
        if !value.is_empty() {
            ui.separator();
        }
        let error = if json && !value.trim().is_empty() {
            ui.memory_mut(|m| {
                m.caches
                    .cache::<egui::cache::FrameCache<Option<(usize, usize)>, Check>>()
                    .get(value.as_str())
            })
        } else {
            None
        };
        if let Some((line, byte)) = error {
            let row = value.split('\n').nth(line.saturating_sub(1)).unwrap_or("");
            let col = row[..row.floor_char_boundary(byte.saturating_sub(1).min(row.len()))]
                .chars()
                .count()
                + 1;
            if ui
                .add(
                    Button::new(
                        RichText::new(format!("JSON 格式错误 · 第 {line} 行，第 {col} 列"))
                            .size(12.)
                            .color(palette().danger),
                    )
                    .frame(false),
                )
                .on_hover_text("定位到出错的位置")
                .clicked()
            {
                let at = value
                    .split_inclusive('\n')
                    .take(line.saturating_sub(1))
                    .map(|s| s.chars().count())
                    .sum::<usize>()
                    + col
                    - 1;
                focus(ui.ctx(), id, at..at);
            }
        }
        ui.spacing_mut().item_spacing.x = 5.;
        ui.spacing_mut().button_padding = vec2(8., 5.);
        ui.horizontal_wrapped(|ui| {
            if json && !value.is_empty() {
                for (pretty, name) in [(true, "格式化"), (false, "压缩")] {
                    if ui
                        .add_enabled(
                            error.is_none() && !value.trim().is_empty(),
                            Button::new(RichText::new(name).size(12.5)),
                        )
                        .clicked()
                    {
                        let result = format_json(&value, pretty).expect("validated JSON");
                        let at = result.chars().count();
                        value = result;
                        focus(ui.ctx(), id, at..at);
                    }
                }
                if error.is_none() && !value.is_empty() && ui.available_width() > 300. {
                    ui.label(RichText::new("✓").size(12.).color(palette().accent))
                        .on_hover_text("JSON 格式正确");
                }
            } else if !value.is_empty() {
                field_label(ui, &format!("{} 行", value.lines().count().max(1)));
            }
            if ui.available_width() < 208. {
                ui.end_row();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(
                    RichText::new(label.chars().take(14).collect::<String>())
                        .size(12.5)
                        .color(palette().accent),
                    |ui| {
                        egui::Grid::new(id.with("lang"))
                            .num_columns(2)
                            .show(ui, |ui| {
                                for (n, &(title, tag)) in code::LANGUAGES.iter().enumerate() {
                                    if ui.selectable_label(tag == lang, title).clicked() {
                                        action = Some(Edit::Language(tag));
                                        ui.close();
                                    }
                                    if n % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                        ui.separator();
                        if ui.button("转为正文，保留内容").clicked() {
                            action = Some(Edit::Remove);
                            ui.close();
                        }
                    },
                )
                .response
                .on_hover_text("选择语言");
                if value.is_empty() {
                    return;
                }
                let copy = id.with("copy");
                let now = ui.input(|i| i.time);
                let copied = ui.data(|d| d.get_temp::<f64>(copy).is_some_and(|t| now < t));
                if ui
                    .add_enabled(
                        !value.is_empty(),
                        Button::new(
                            RichText::new(if copied { "已复制" } else { "复制" }).size(12.5),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    ui.ctx().copy_text(value.clone());
                    ui.data_mut(|d| d.insert_temp(copy, now + 1.5));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(1500));
                }
                if ui.available_width() > 68.
                    && ui
                        .button(RichText::new("退出").size(12.5))
                        .on_hover_text("退出代码块，也可在末尾按 ↓")
                        .clicked()
                {
                    action = Some(Edit::Next);
                }
            });
        });
    });
    if source != value {
        Some(Edit::Replace(value))
    } else {
        action
    }
}
impl Live {
    pub(in crate::ui) fn focus(&mut self) {
        self.focus = true;
    }

    fn segments(&self, raw: &str) -> Vec<Part> {
        if let Some(tag) = &self.implicit {
            vec![
                Part {
                    span: 0..raw.len(),
                    body: 0..raw.len(),
                    language: Some((*tag).to_owned()),
                },
                Part::prose(raw.len()..raw.len()),
            ]
        } else {
            parts(raw)
        }
    }

    fn undo_or_redo(&mut self, ui: &mut Ui, id: Id, text: &mut dyn TextBuffer) -> bool {
        let raw = text.as_str();
        let undo = ui.input_mut(|input| {
            if input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || input.consume_key(Modifiers::COMMAND, Key::Y)
            {
                Some(false)
            } else if input.consume_key(Modifiers::COMMAND, Key::Z) {
                Some(true)
            } else {
                None
            }
        });
        if let Some(undo) = undo
            && let Some(history) = &mut self.history
        {
            let now = Arc::<str>::from(raw);
            let restored = if undo {
                history.undo(&now)
            } else {
                history.redo(&now)
            };
            if let Some(previous) = restored.cloned() {
                let offset = raw
                    .bytes()
                    .zip(previous.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                self.implicit = None;
                self.initialized = false;
                self.previous_edit = None;
                self.generation += 1;
                let blocks = parts(&previous);
                self.active = blocks
                    .iter()
                    .position(|p| p.span.contains(&offset))
                    .unwrap_or(blocks.len() - 1);
                let range = &blocks[self.active].body;
                let pos = previous.floor_char_boundary(offset.clamp(range.start, range.end));
                let cursor = previous[range.start..pos].chars().count();
                focus(
                    ui.ctx(),
                    id.with(("live", self.generation)).with(self.active),
                    cursor..cursor,
                );
                self.focus = true;
                text.replace_with(&previous);
                return true;
            }
        }
        false
    }

    pub(in crate::ui) fn edit(
        &mut self,
        ui: &mut Ui,
        id: Id,
        text: &mut dyn TextBuffer,
        footer: f32,
        options: Options<'_>,
    ) -> bool {
        let Options {
            insert,
            composing,
            shortcut,
            limit,
        } = options;
        if self.too_long {
            ui.colored_label(
                palette().danger,
                format!("超过 {limit} 字限制，此次改动未写入。"),
            );
        }
        let raw = text.as_str();
        if !self.initialized {
            if !raw.contains("```") && !raw.contains("~~~") {
                self.implicit = code::detect(raw);
            }
            self.initialized = true;
        }
        let segments = if self.implicit.is_none() {
            ui.memory_mut(|m| {
                m.caches
                    .cache::<egui::cache::FrameCache<Arc<Vec<Part>>, Parsed>>()
                    .get(raw)
            })
        } else {
            Arc::new(self.segments(raw))
        };
        let base = id.with(("live", self.generation));
        if let Some(i) = segments
            .iter()
            .enumerate()
            .position(|(i, _)| ui.memory(|m| m.has_focus(base.with(i))))
        {
            self.active = i;
        }
        self.active = self.active.min(segments.len() - 1);
        let active = base.with(self.active);
        let reveal = self.focus;
        if self.focus {
            ui.memory_mut(|m| m.request_focus(active));
            self.focus = false;
        }
        if !composing
            && ui.is_enabled()
            && ui.memory(|m| m.has_focus(active))
            && self.undo_or_redo(ui, id, text)
        {
            return true;
        }
        let raw = text.as_str();
        let mut command = insert.then_some(Format::Fence("")).or(self.deferred.take());
        command = toolbar_action(ui, active, shortcut, segments[self.active].code()).or(command);
        if command.is_some() && (has_text_event(ui) || composing) {
            self.deferred = command.take();
            ui.ctx().request_repaint();
        }
        let mut replacement = None;
        let mut refocus = None;
        if let Some(format) = command {
            let part = &segments[self.active];
            if let Some(tag) = self.implicit.take() {
                let mut new = raw.to_owned();
                apply(&mut new, 0..raw.chars().count(), Format::Fence(tag));
                let selected = selection(ui.ctx(), active, raw);
                if !part.code() || selected.is_empty() {
                    new.push_str("\n\n```\n\n```");
                    refocus = Some((new.len() - 4, 0));
                } else {
                    refocus = Some((0, 0));
                }
                replacement = Some(new);
            } else if part.code() {
                let mut new = raw.to_owned();
                let insert = "\n\n```\n\n```";
                new.insert_str(part.span.end, insert);
                refocus = Some((part.span.end + insert.len() - 4, 0));
                replacement = Some(new);
            } else {
                let mut value = raw[part.body.clone()].to_owned();
                let range = selection(ui.ctx(), active, &value);
                let selected = apply(&mut value, range, format);
                let new = part.replace(raw, &value);
                if matches!(format, Format::Fence(_)) {
                    let offset = part.body.start
                        + value.byte_index_from_char_index(selected.start)
                        + new.len()
                        - value.len()
                        - (raw.len() - part.body.len());
                    refocus = Some((offset, selected.len()));
                } else {
                    focus(ui.ctx(), active, selected);
                }
                replacement = Some(new);
            }
        }
        let height = (ui.available_height() - footer).max(45.);
        egui::ScrollArea::vertical()
            .id_salt(id.with("live_scroll"))
            .auto_shrink([false, false])
            .min_scrolled_height(40.)
            .max_height(height)
            .show(ui, |ui| {
                for (i, part) in segments.iter().enumerate() {
                    let widget = base.with(i);
                    if reveal && widget == active {
                        let area = Rect::from_min_size(
                            ui.next_widget_position(),
                            vec2(ui.available_width(), height.min(112.)),
                        );
                        ui.scroll_to_rect(area, None);
                    }
                    let source = &raw[part.body.clone()];
                    let result = if let Some(tag) = &part.language {
                        code_box(ui, widget, source, tag, composing)
                    } else {
                        let mut value = source.to_owned();
                        let focused = ui.memory(|m| m.has_focus(widget));
                        if !focused
                            && !source.trim().is_empty()
                            && !source.contains("```")
                            && !source.contains("~~~")
                            && source.contains(['#', '*', '`', '>', '[', '~', '-', '_'])
                        {
                            let preview = ui.scope(|ui| {
                                ui.set_min_width(ui.available_width());
                                show(ui, &mut value)
                            });
                            if ui.rect_contains_pointer(preview.response.rect)
                                && !preview.inner
                                && ui.is_enabled()
                                && ui.input(|i| i.pointer.primary_clicked())
                            {
                                self.active = i;
                                self.focus = true;
                                ui.ctx().request_repaint();
                            }
                        } else {
                            let rows = if segments.len() == 1 {
                                ((height - 14.) / 24.).floor().max(2.) as usize
                            } else {
                                1
                            };
                            let response = ui.add(
                                TextEdit::multiline(&mut value)
                                    .id(widget)
                                    .font(FontId::proportional(15.))
                                    .layouter(&mut |ui, text, width| {
                                        let mut job = LayoutJob::simple(
                                            text.as_str().to_owned(),
                                            FontId::proportional(15.),
                                            palette().ink,
                                            width,
                                        );
                                        job.sections[0].format.line_height = Some(24.);
                                        ui.fonts_mut(|fonts| fonts.layout_job(job))
                                    })
                                    .frame(false)
                                    .hint_text(
                                        RichText::new(if i == 0 {
                                            "写下内容…"
                                        } else {
                                            "继续写正文…"
                                        })
                                        .weak(),
                                    )
                                    .margin(Margin::symmetric(2, 6))
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(rows),
                            );
                            if response.changed()
                                && !composing
                                && ui.input(|input| input.key_pressed(Key::Enter))
                            {
                                let cursor = selection(ui.ctx(), widget, &value).end;
                                let at = value.byte_index_from_char_index(cursor);
                                if let Some(line) = value[..at]
                                    .strip_suffix('\n')
                                    .and_then(|s| s.lines().next_back())
                                    && let Some(info) = line.strip_prefix("```")
                                    && info.chars().all(|c| {
                                        c.is_ascii_alphanumeric()
                                            || matches!(c, '+' | '#' | '-' | '_')
                                    })
                                {
                                    value.insert_str(at, "\n```\n");
                                    refocus = Some((part.body.start + at, 0));
                                }
                            }
                        }
                        (value != source).then_some(Edit::Replace(value))
                    };
                    if ui.memory(|m| m.has_focus(widget)) {
                        self.active = i;
                    }
                    if replacement.is_some() {
                        continue;
                    }
                    match result {
                        Some(Edit::Replace(value)) => {
                            let new = if !part.code() && self.implicit.is_some() {
                                let tag = self.implicit.take().unwrap();
                                let mut marked = raw.to_owned();
                                apply(&mut marked, 0..raw.chars().count(), Format::Fence(tag));
                                format!("{marked}\n{value}")
                            } else {
                                part.replace(raw, &value)
                            };
                            if !part.code()
                                && segments.len() == 1
                                && ui.input(|i| {
                                    i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))
                                })
                                && !new.contains("```")
                                && !new.contains("~~~")
                                && let Some(tag) = code::detect(&new)
                            {
                                self.implicit = Some(tag);
                                refocus = Some((0, value.chars().count()));
                            }
                            replacement = Some(new);
                        }
                        Some(Edit::Language(tag)) => {
                            let mut new = raw.to_owned();
                            if part.span == part.body {
                                let mut marked = String::from(raw);
                                apply(&mut marked, 0..raw.chars().count(), Format::Fence(tag));
                                new = marked;
                                self.implicit = None;
                            } else {
                                let at = raw[..part.span.start].chars().count();
                                apply(&mut new, at..at, Format::Fence(tag));
                            }
                            self.active = i;
                            self.focus = true;
                            replacement = Some(new);
                        }
                        Some(Edit::Remove) => {
                            let mut new = raw.to_owned();
                            new.replace_range(part.span.clone(), source);
                            self.implicit = None;
                            refocus = Some((part.span.start, 0));
                            replacement = Some(new);
                        }
                        Some(Edit::Next) => {
                            self.active = i + 1;
                            focus(ui.ctx(), base.with(self.active), 0..0);
                            self.focus = true;
                            ui.ctx().request_repaint();
                        }
                        None => {}
                    }
                }
            });
        // A mode button click can release focus while the new TextEdit is being laid out.
        if reveal && ui.is_enabled() && !composing {
            ui.memory_mut(|m| m.request_focus(active));
        }
        let Some(new) = replacement else { return false };
        self.too_long = limit != usize::MAX && new.chars().count() > limit;
        if self.too_long {
            self.initialized = false;
            self.implicit = None;
            ui.ctx().request_repaint();
            return false;
        }
        let now = ui.input(|i| i.time);
        let boundary = command.is_some()
            || refocus.is_some()
            || ui.input(|i| {
                i.pointer.any_click()
                    || i.key_pressed(Key::Enter)
                    || i.key_pressed(Key::Tab)
                    || i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::Cut))
            });
        if raw != new {
            let history = self.history.get_or_insert_with(|| {
                egui::util::undoer::Undoer::with_settings(egui::util::undoer::Settings {
                    max_undos: 24,
                    ..Default::default()
                })
            });
            if boundary
                || self
                    .previous_edit
                    .is_none_or(|(block, time)| block != self.active || now - time > 0.7)
            {
                history.add_undo(&Arc::from(raw));
            }
            history.feed_state(now, &Arc::from(new.as_str()));
            self.previous_edit = if boundary {
                None
            } else {
                Some((self.active, now))
            };
        }
        let updated = self.segments(&new);
        if refocus.is_some() || updated.len() != segments.len() {
            self.generation += 1;
            let (offset, cursor) = refocus.unwrap_or((new.len(), 0));
            self.active = updated
                .iter()
                .position(|p| p.span.contains(&offset) || p.body.start == offset)
                .unwrap_or(updated.len() - 1);
            let next = id.with(("live", self.generation)).with(self.active);
            focus(ui.ctx(), next, cursor..cursor);
            self.focus = true;
        }
        ui.ctx().request_repaint();
        if raw == new {
            return false;
        }
        text.replace_with(&new);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_local_and_keep_unchanged_markdown_byte_for_byte() {
        let doc =
            "前言\r\n\r\n~~~json title\r\n{\"键\":1}\r\n~~~\r\n\r\n下文\n```sql\nSELECT 42;\n```";
        let sections = parts(doc);
        assert_eq!(sections.len(), 5);
        for section in &sections {
            assert_eq!(section.replace(doc, &doc[section.body.clone()]), doc);
        }
        let changed = sections[1].replace(doc, "{\"键\":2}");
        assert_eq!(changed, doc.replacen(":1", ":2", 1));
        assert_eq!(sections[4].replace(doc, "结束"), format!("{doc}\n结束"));
        for s in [
            "> ~~~json\n> []\n> ~~~",
            "~~~json\n还没有结束",
            "这是 `text`",
        ] {
            assert_eq!(parts(s).len(), 1);
            assert!(!parts(s)[0].code());
        }
    }

    #[test]
    fn formatting_is_lexically_lossless_and_invalid_input_is_rejected() {
        let src = r#"{"z":"\\\" , : ] }","a":-1.00e+3,"z":1234567890123456789012345,"中 文":[[],{},true,null,"\u0041"]}"#;
        let pretty = format_json(src, true).unwrap();
        assert!(pretty.contains("\n  \"z\": "));
        assert_eq!(format_json(&pretty, false).unwrap(), src);
        assert_eq!(format_json("{\n \"a\": 2,\n}", true).unwrap_err().line(), 3);
        assert!(format_json("多少度", true).is_err());
    }

    #[test]
    fn indent_respects_unicode_and_selection() {
        let mut text = String::from("键: {}");
        let pos = indent(&mut text, 4..4, Key::Enter, false);
        assert_eq!(text, "键: {\n  \n}");
        assert_eq!(pos, 7..7);
        let mut text = String::from("一\n二\n三");
        let selected = indent(&mut text, 0..4, Key::Tab, false);
        assert_eq!(text, "  一\n  二\n三");
        indent(&mut text, selected, Key::Tab, true);
        assert_eq!(text, "一\n二\n三");
    }

    #[test]
    fn pasted_markers_do_not_split_code_or_swallow_trailing_lines() {
        let empty = "```json\n```";
        let changed = parts(empty)[0].replace(empty, "{}");
        assert_eq!(changed, "```json\n{}\n```");
        let new = parts(&changed)[0].replace(&changed, "head\n```\ntail");
        let pieces = parts(&new);
        assert_eq!(pieces.len(), 2);
        assert_eq!(&new[pieces[0].body.clone()], "head\n```\ntail");
        for original in ["中文\n", "中文\n\n下一段"] {
            let mut doc = original.to_owned();
            apply(&mut doc, 0..3, Format::Fence("json"));
            let block = &parts(&doc)[0];
            assert_eq!(&doc[block.body.clone()], "中文\n");
            let mut plain = doc.clone();
            plain.replace_range(block.span.clone(), &doc[block.body.clone()]);
            assert_eq!(plain, original);
        }
    }
}
