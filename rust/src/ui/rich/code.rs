use super::*;
use pulldown_cmark::CodeBlockKind;
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, ThemeItem, ThemeSet},
    parsing::SyntaxSet,
};

pub(super) const LANGUAGES: &[(&str, &str)] = &[
    ("自动识别", ""),
    ("SQL", "sql"),
    ("JSON", "json"),
    ("Shell", "bash"),
    ("Python", "python"),
    ("JavaScript", "js"),
    ("Java", "java"),
    ("Rust", "rust"),
    ("Go", "go"),
    ("YAML", "yaml"),
    ("HTML", "html"),
    ("CSS", "css"),
    ("C++", "cpp"),
    ("纯文本", "text"),
];

pub(super) fn tag(kind: &CodeBlockKind<'_>) -> String {
    match kind {
        CodeBlockKind::Fenced(info) => info
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase(),
        CodeBlockKind::Indented => String::new(),
    }
}

// Only infer whole, unmarked snippets when there is a strong signal.
pub(super) fn detect(text: &str) -> Option<&'static str> {
    let text = text.trim();
    if text.starts_with(['{', '['])
        && text.ends_with(['}', ']'])
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
    {
        return Some("json");
    }
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))?;
    let mut words = first.split_ascii_whitespace();
    let a = words.next()?.to_ascii_uppercase();
    let b = words.next()?.to_ascii_uppercase();
    match (a.as_str(), b.as_str()) {
        ("CREATE" | "ALTER" | "DROP", "TABLE" | "INDEX" | "VIEW" | "DATABASE" | "SCHEMA")
        | ("INSERT" | "REPLACE", "INTO")
        | ("DELETE", "FROM") => Some("sql"),
        ("SELECT", _)
            if text.ends_with(';')
                || text
                    .split_ascii_whitespace()
                    .any(|w| w.eq_ignore_ascii_case("from")) =>
        {
            Some("sql")
        }
        ("UPDATE", _)
            if text
                .split_ascii_whitespace()
                .any(|w| w.eq_ignore_ascii_case("set")) =>
        {
            Some("sql")
        }
        _ => None,
    }
}

fn code_format(color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::monospace(15.),
        line_height: Some(23.),
        color,
        ..Default::default()
    }
}

fn themes() -> ThemeSet {
    let mut themes = ThemeSet::load_defaults();
    // JSON keys and values share the same string scope in the stock themes.
    for (name, [r, g, b]) in [
        ("base16-eighties.dark", [131, 198, 255]),
        ("InspiredGitHub", [21, 78, 159]),
    ] {
        themes
            .themes
            .get_mut(name)
            .expect("bundled syntax theme")
            .scopes
            .push(ThemeItem {
                scope: "meta.structure.dictionary.key.json string.quoted.double.json"
                    .parse()
                    .expect("JSON key scope"),
                style: StyleModifier {
                    foreground: Some(Color { r, g, b, a: 255 }),
                    ..Default::default()
                },
            });
    }
    themes
}

pub(super) fn frame(focused: bool) -> Frame {
    let p = palette();
    Frame::new()
        .fill(p.code)
        .stroke(Stroke::new(
            if focused { 1.5 } else { 1. },
            if focused { p.accent } else { p.code_border },
        ))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 11))
}

pub(super) fn append(job: &mut LayoutJob, text: &str, language: &str) -> String {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    let token = match language {
        "" | "auto" => detect(text).unwrap_or("text"),
        "mysql" | "postgres" | "postgresql" | "sqlite" | "plsql" | "pgsql" => "sql",
        "shell" | "sh" | "zsh" => "bash",
        other => other,
    };
    let p = palette();
    let plain = code_format(p.ink);
    if matches!(token, "text" | "plaintext" | "txt") {
        job.append(text, 0., plain);
        return "纯文本".into();
    }
    let syntaxes = SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines);
    let Some(syntax) = syntaxes.find_syntax_by_token(token) else {
        job.append(text, 0., plain);
        return format!("{} · 纯文本", token.chars().take(12).collect::<String>());
    };
    let label = if token == "bash" {
        "Shell"
    } else {
        &syntax.name
    };
    let dark = p.code.r() < 128;
    let themes = THEMES.get_or_init(themes);
    let theme = &themes.themes[if dark {
        "base16-eighties.dark"
    } else {
        "InspiredGitHub"
    }];
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        // Bound regex work on pasted dumps and minified files; keep every byte for copying.
        if offset + line.len() > 64 * 1024 || line.len() > 4096 {
            job.append(&text[offset..], 0., plain);
            return format!("{label} · 部分高亮");
        }
        let Ok(tokens) = highlighter.highlight_line(line, syntaxes) else {
            job.append(&text[offset..], 0., plain);
            return format!("{label} · 高亮中断");
        };
        for (style, part) in tokens {
            let c = style.foreground;
            let color = appearance::readable(Color32::from_rgb(c.r, c.g, c.b), p.code, p.ink);
            job.append(part, 0., code_format(color));
        }
        offset += line.len();
    }
    label.to_string()
}

fn source(text: &str) -> LayoutJob {
    let body = TextFormat {
        line_height: Some(24.),
        ..TextFormat::simple(FontId::proportional(15.), palette().ink)
    };
    let mut job = LayoutJob::default();
    if !text.contains("```") && !text.contains("~~~") {
        if let Some(language) = detect(text) {
            append(&mut job, text, language);
        } else {
            job.append(text, 0., body);
        }
        return job;
    }
    let mut pos = 0;
    let mut current = None;
    let mut span: Option<Range<usize>> = None;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => current = Some(tag(&kind)),
            Event::Text(_) if current.is_some() => {
                span.get_or_insert(range.clone()).end = range.end;
            }
            Event::End(TagEnd::CodeBlock) => {
                let language = current.take().unwrap();
                if let Some(range) = span.take() {
                    job.append(&text[pos..range.start], 0., body.clone());
                    append(&mut job, &text[range.clone()], &language);
                    pos = range.end;
                }
            }
            _ => {}
        }
    }
    job.append(&text[pos..], 0., body);
    job
}

#[derive(Default)]
struct Source;
impl egui::cache::ComputerMut<(&str, Color32), Arc<LayoutJob>> for Source {
    fn compute(&mut self, (text, _): (&str, Color32)) -> Arc<LayoutJob> {
        Arc::new(source(text))
    }
}

pub(super) fn layout(ui: &Ui, text: &dyn TextBuffer, width: f32) -> Arc<egui::Galley> {
    let cached = ui.memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<LayoutJob>, Source>>()
            .get((text.as_str(), palette().ink))
    });
    let mut job = (*cached).clone();
    job.wrap.max_width = width;
    ui.fonts_mut(|f| f.layout_job(job))
}

// Source mode must keep exactly one text buffer and its original offsets.
// Group soft-wrapped rows into bands below the selection and cursor.
pub(super) fn source_bands(output: &egui::text_edit::TextEditOutput) -> egui::Shape {
    let galley = &output.galley;
    let mut spans = galley
        .job
        .sections
        .iter()
        .filter(|s| s.format.font_id.family == FontFamily::Monospace)
        .peekable();
    let mut shapes = Vec::new();
    let mut byte = 0;
    let mut band = Rect::NOTHING;
    for row in &galley.rows {
        while spans.peek().is_some_and(|s| s.byte_range.end <= byte) {
            spans.next();
        }
        if spans.peek().is_some_and(|s| s.byte_range.contains(&byte)) {
            let row = row.rect().translate(output.galley_pos.to_vec2());
            let r = Rect::from_x_y_ranges(output.response.rect.x_range(), row.y_range());
            band = band.union(r);
        } else if band.is_positive() {
            shapes.push(egui::Shape::rect_filled(
                band.expand2(vec2(0., 3.)),
                6,
                palette().code,
            ));
            band = Rect::NOTHING;
        }
        if spans.peek().is_none() {
            break;
        }
        byte += row.glyphs.iter().map(|g| g.chr.len_utf8()).sum::<usize>()
            + usize::from(row.ends_with_newline);
    }
    if band.is_positive() {
        shapes.push(egui::Shape::rect_filled(
            band.expand2(vec2(0., 3.)),
            6,
            palette().code,
        ));
    }
    egui::Shape::Vec(shapes)
}

pub(super) fn show(ui: &mut Ui, language: &str, job: &LayoutJob) {
    let id = ui.id().with(("code", &job.text));
    let lines = job.text.lines().count();
    let fold_id = id.with("collapsed");
    let mut collapsed = ui.data(|d| d.get_temp::<bool>(fold_id)).unwrap_or(false);
    let wrap_id = id.with("wrap");
    let mut wrap = ui
        .data(|d| d.get_temp::<bool>(wrap_id))
        .unwrap_or(ui.available_width() < 460.);
    let copied_id = id.with("copied");
    let now = ui.input(|i| i.time);
    let copied = ui.data(|d| d.get_temp::<f64>(copied_id).is_some_and(|end| end > now));
    frame(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(6., 4.);
            ui.spacing_mut().item_spacing.x = 5.;
            let width = ui.available_width();
            if lines > 1 {
                let (rect, _) = ui.allocate_exact_size(vec2(14., 24.), Sense::hover());
                let angle = style::transition(ui.ctx(), id.with("chevron"), !collapsed)
                    * std::f32::consts::FRAC_PI_2;
                let axis = egui::Vec2::angled(angle);
                let cross = axis.rot90();
                let center = rect.center();
                ui.painter().add(egui::Shape::line(
                    vec![
                        center - 2. * axis - 4. * cross,
                        center + 2. * axis,
                        center - 2. * axis + 4. * cross,
                    ],
                    Stroke::new(1.5, palette().muted),
                ));
            }
            if width >= 370. {
                ui.label(
                    RichText::new("</>")
                        .monospace()
                        .size(13.)
                        .color(palette().accent),
                );
            }
            let label = if width >= 370. {
                format!("{language}  ·  {lines} 行")
            } else {
                language.to_owned()
            };
            let (rect, resp) = ui.allocate_exact_size(
                vec2((ui.available_width() - 131.).max(30.), 24.),
                Sense::hover(),
            );
            text_line(ui, rect, &label, 12.5, palette().muted);
            if lines > 1 {
                let hit = Rect::from_min_max(pos2(ui.min_rect().left(), rect.top()), rect.max);
                if ui
                    .interact(hit, fold_id, Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{language} · {}",
                        if collapsed {
                            "展开代码"
                        } else {
                            "折叠代码"
                        }
                    ))
                    .clicked()
                {
                    collapsed = !collapsed;
                    ui.data_mut(|d| d.insert_temp(fold_id, collapsed));
                    ui.ctx().request_repaint();
                }
            } else {
                resp.on_hover_text(&label);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button(
                        RichText::new(if copied { "已复制" } else { "复制" })
                            .size(12.5)
                            .color(palette().accent),
                    )
                    .clicked()
                {
                    ui.ctx().copy_text(job.text.clone());
                    ui.data_mut(|d| d.insert_temp(copied_id, now + 1.6));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(1600));
                }
                if !collapsed
                    && ui
                        .selectable_label(wrap, RichText::new("换行").size(12.5))
                        .on_hover_text("切换自动换行和横向滚动")
                        .clicked()
                {
                    wrap = !wrap;
                    ui.data_mut(|d| d.insert_temp(wrap_id, wrap));
                }
            });
        });
        if collapsed {
            return;
        }
        ui.separator();
        if wrap {
            body(ui, job, true);
        } else {
            egui::ScrollArea::horizontal()
                .id_salt(id)
                .auto_shrink([false, true])
                .show(ui, |ui| body(ui, job, false));
        }
    });
}

fn body(ui: &mut Ui, code: &LayoutJob, wrap: bool) {
    let mut job = code.clone();
    // Markdown includes the newline before the closing fence. Keep it on the clipboard.
    if job.text.ends_with('\n') {
        job.text.pop();
        let len = job.text.len();
        job.sections.retain(|s| s.byte_range.start < len);
        if let Some(last) = job.sections.last_mut() {
            last.byte_range.end = len;
        }
    }
    let lines = job.text.lines().count();
    let gutter = if lines > 1 && ui.available_width() >= 350. {
        18. + lines.to_string().len() as f32 * 7.
    } else {
        0.
    };
    if wrap {
        job.wrap.max_width = ui.available_width() - gutter - ui.spacing().item_spacing.x;
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.horizontal_top(|ui| {
        if gutter > 0. {
            let left = ui.next_widget_position();
            let mut number = 1;
            let mut first = true;
            for row in &galley.rows {
                let y = left.y + row.rect().center().y;
                if first && ui.clip_rect().y_range().contains(y) {
                    ui.painter().text(
                        pos2(left.x + gutter - 12., y),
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
                left.x + gutter - 5.,
                left.y..=left.y + galley.size().y,
                Stroke::new(1., palette().code_border),
            );
            ui.add_space(gutter);
        }
        ui.add(egui::Label::new(galley).selectable(true));
    });
}

// A language picked inside an existing fence changes its tag without nesting fences.
pub(super) fn retag(
    text: &mut dyn TextBuffer,
    start: usize,
    end: usize,
    range: &Range<usize>,
    language: &str,
) -> Option<Range<usize>> {
    let raw = text.as_str();
    if !raw.contains("```") && !raw.contains("~~~") {
        return None;
    }
    let fence = Parser::new(raw)
        .into_offset_iter()
        .find_map(|(event, span)| {
            if let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) = event
                && span.start <= start
                && start < span.end
                && end <= span.end
            {
                Some(span.start)
            } else {
                None
            }
        })?;
    let line = raw[fence..].lines().next()?;
    let opening = line.trim_start();
    let marker = opening.chars().next()?;
    let old = opening.trim_start_matches(marker).trim_start();
    let token = old.split_whitespace().next().unwrap_or_default();
    let language = if language.is_empty() && !old[token.len()..].trim().is_empty() {
        "auto"
    } else {
        language
    };
    let offset = raw[..fence + line.len() - old.len()].chars().count();
    let until = offset + token.chars().count();
    let shift = |at: usize| {
        if at < offset {
            at
        } else {
            offset + language.len() + at.saturating_sub(until)
        }
    };
    let result = shift(range.start)..shift(range.end);
    text.delete_char_range(offset..until);
    text.insert_text(language, offset);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_code_themes_keep_tokens_legible_and_json_keys_distinct() {
        for dark in [false, true] {
            appearance::test_theme(dark);
            let p = palette();
            for (lang, sample) in [
                ("json", r#"{"key": "value", "count": 2, "done": false}"#),
                ("sql", "-- 查询\nSELECT * FROM tasks WHERE id = 21;"),
                ("rust", "fn main() { let n = 3; } // hello"),
                ("python", "# example\nprint('中文')"),
                ("bash", "echo \"$message\""),
                ("text", "plain text"),
            ] {
                let mut job = LayoutJob::default();
                append(&mut job, sample, lang);
                assert_eq!(job.text, sample);
                for span in &job.sections {
                    assert!(
                        appearance::contrast(span.format.color, p.code) >= 4.5,
                        "{dark} {lang} {:?}",
                        span.format.color
                    );
                }
                if lang == "json" {
                    let color = |s: &str| {
                        job.sections
                            .iter()
                            .find(|section| section.byte_range.contains(&sample.find(s).unwrap()))
                            .unwrap()
                            .format
                            .color
                    };
                    assert_ne!(color("key"), color("value"));
                }
            }
        }
        appearance::test_theme(false);
    }

    #[test]
    fn source_layout_preserves_all_editor_offsets() {
        for input in [
            "说明 **测试**\n\n```sql\nSELECT '中文';\n```\n\n后记",
            "~单行~\r\n~~~json\r\n{\"备注\":123}\r\n~~~\r\n",
            "> ```rust\n> fn main() {}\n> ```",
            "开始\n```py\nprint('未结束')",
            "~~~js\n~~~\n后续正文",
            "SELECT * FROM tasks;",
            "~~~nolang\n✨!\n~~~",
        ] {
            let job = source(input);
            assert_eq!(job.text, input);
            let joined: String = job
                .sections
                .iter()
                .map(|s| &job.text[s.byte_range.clone()])
                .collect();
            assert_eq!(joined, input);
        }
    }

    #[test]
    fn sql_is_coloured_in_edit_and_preview_without_altering_copy_text() {
        let sql = "-- 当日任务\nSELECT title FROM tasks WHERE id = 42 AND name = '你好';\n";
        for input in [sql.to_string(), format!("~~~MySQL title\n{sql}~~~")] {
            let preview = blocks(&input);
            assert_eq!(preview[0].job.text, sql);
            assert_eq!(preview[0].code.as_deref(), Some("SQL"));
            for job in [&preview[0].job, &source(&input)] {
                let colours: std::collections::HashSet<_> =
                    job.sections.iter().map(|s| s.format.color).collect();
                assert!(colours.len() >= 4, "{input}");
            }
        }
        assert_eq!(detect("记得把 SELECT 写完"), None);
        assert_eq!(detect("{\"ok\":true}"), Some("json"));
        assert_eq!(detect("普通备忘录"), None);
    }

    #[test]
    fn menu_languages_resolve_and_long_lines_stay_copyable() {
        for &(_, token) in LANGUAGES {
            let mut job = LayoutJob::default();
            let label = append(&mut job, "a = 1", token);
            assert!(!label.contains(" · "), "{label}");
            assert_eq!(job.text, "a = 1");
        }
        let long = "行".repeat(3000);
        let mut job = LayoutJob::default();
        assert!(append(&mut job, &long, "sql").contains("部分高亮"));
        assert_eq!(job.text, long);
    }

    #[test]
    fn changing_language_preserves_text_and_cursor() {
        let mut input = String::from("说明\n~~~js title\n内容\n~~~");
        let caret = input.chars().position(|c| c == '内').unwrap();
        let cursor = apply(&mut input, caret..caret, Format::Fence("python"));
        assert_eq!(input, "说明\n~~~python title\n内容\n~~~");
        assert_eq!(input.chars().nth(cursor.start), Some('内'));
        apply(&mut input, cursor, Format::Fence(""));
        assert_eq!(input, "说明\n~~~auto title\n内容\n~~~");
        let mut indented = String::from("  ~~~sql\n  SELECT 1;\n  ~~~");
        apply(&mut indented, 13..13, Format::Fence("text"));
        assert_eq!(indented, "  ~~~text\n  SELECT 1;\n  ~~~");
    }

    #[test]
    fn inserting_fences_keeps_selection_and_embedded_backticks() {
        let mut input = String::from("示例\nSELECT '```';\n后记");
        let range = apply(&mut input, 3..16, Format::Fence("sql"));
        assert_eq!(
            &input
                .chars()
                .skip(range.start)
                .take(range.len())
                .collect::<String>(),
            "SELECT '```';"
        );
        assert_eq!(blocks(&input)[1].job.text, "SELECT '```';\n");
        let mut empty = String::new();
        let cursor = apply(&mut empty, 0..0, Format::Fence("rust"));
        assert_eq!(cursor, 8..8);
        assert_eq!(empty, "```rust\n\n```");
    }
}
