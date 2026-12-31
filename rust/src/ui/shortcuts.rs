use super::{Icon, palette, style};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail, ensure};
use eframe::egui::{self, Context, Event, Key, Modifiers, RichText, vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Month,
    Week,
    Day,
    Gantt,
    Previous,
    Next,
    Today,
    NewTask,
    Search,
    Find,
    MemoPreview,
    CodeBlock,
    SaveTask,
    Settings,
    Sidebar,
    Board,
}

impl Action {
    const ALL: [Self; 16] = [
        Self::Month,
        Self::Week,
        Self::Day,
        Self::Gantt,
        Self::Previous,
        Self::Next,
        Self::Today,
        Self::NewTask,
        Self::Search,
        Self::Find,
        Self::MemoPreview,
        Self::CodeBlock,
        Self::SaveTask,
        Self::Settings,
        Self::Sidebar,
        Self::Board,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Month => "月视图",
            Self::Week => "周视图",
            Self::Day => "日视图",
            Self::Gantt => "甘特图",
            Self::Previous => "上一个时间段",
            Self::Next => "下一个时间段",
            Self::Today => "回到今天",
            Self::NewTask => "新建任务或备忘录",
            Self::Search => "当前列表搜索",
            Self::Find => "全局搜索",
            Self::MemoPreview => "备忘录编辑与预览",
            Self::CodeBlock => "插入代码块",
            Self::SaveTask => "保存任务或备忘录",
            Self::Settings => "快捷键设置",
            Self::Sidebar => "收起或展开侧栏",
            Self::Board => "项目列表与看板",
        }
    }

    fn default_binding(self) -> Chord {
        let (modifiers, key) = match self {
            Self::Month => (Modifiers::CTRL, Key::Num1),
            Self::Week => (Modifiers::CTRL, Key::Num2),
            Self::Day => (Modifiers::CTRL, Key::Num4),
            Self::Gantt => (Modifiers::CTRL, Key::Num3),
            Self::Previous => (Modifiers::ALT, Key::ArrowLeft),
            Self::Next => (Modifiers::ALT, Key::ArrowRight),
            Self::Today => (Modifiers::ALT, Key::Home),
            Self::NewTask => (Modifiers::CTRL, Key::N),
            Self::Search => (Modifiers::CTRL, Key::F),
            Self::Find => (Modifiers::CTRL, Key::K),
            Self::MemoPreview => (Modifiers::CTRL, Key::E),
            Self::CodeBlock => (Modifiers::CTRL | Modifiers::SHIFT, Key::K),
            Self::SaveTask => (Modifiers::CTRL, Key::Enter),
            Self::Settings => (Modifiers::NONE, Key::F1),
            Self::Sidebar => (Modifiers::ALT, Key::L),
            Self::Board => (Modifiers::ALT, Key::B),
        };
        Chord::from_key(modifiers, key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord {
    key: Key,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl Chord {
    fn from_key(modifiers: Modifiers, key: Key) -> Self {
        Self {
            key,
            ctrl: modifiers.ctrl || modifiers.command,
            alt: modifiers.alt,
            shift: modifiers.shift,
        }
    }

    fn from_event(event: &Event) -> Option<Self> {
        if let Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
        {
            Some(Self::from_key(*modifiers, *key))
        } else {
            None
        }
    }

    fn validate(self) -> Result<()> {
        ensure!(self.key != Key::Escape, "Esc 用于取消录入");
        ensure!(
            self.ctrl
                || self.alt
                || matches!(
                    self.key,
                    Key::F1
                        | Key::F2
                        | Key::F3
                        | Key::F4
                        | Key::F5
                        | Key::F6
                        | Key::F7
                        | Key::F8
                        | Key::F9
                        | Key::F10
                        | Key::F11
                        | Key::F12
                ),
            "请使用 Ctrl 或 Alt 加一个按键，也可以单独使用 F1–F12"
        );
        Ok(())
    }

    fn parse(value: &str) -> Result<Self> {
        let mut parts = value.rsplit('+');
        let key = parts
            .next()
            .and_then(Key::from_name)
            .context("无法识别快捷键")?;
        let mut chord = Self::from_key(Modifiers::NONE, key);
        for modifier in parts {
            match modifier {
                "Ctrl" => chord.ctrl = true,
                "Alt" => chord.alt = true,
                "Shift" => chord.shift = true,
                _ => bail!("无法识别修饰键"),
            }
        }
        chord.validate()?;
        Ok(chord)
    }

    fn text(self, symbol: bool) -> String {
        let mut text = String::new();
        if self.ctrl {
            text.push_str("Ctrl+");
        }
        if self.alt {
            text.push_str("Alt+");
        }
        if self.shift {
            text.push_str("Shift+");
        }
        text.push_str(if symbol {
            match self.key {
                Key::ArrowLeft => "←",
                Key::ArrowRight => "→",
                Key::ArrowUp => "↑",
                Key::ArrowDown => "↓",
                key => key.name(),
            }
        } else {
            self.key.name()
        });
        text
    }
}

#[derive(Clone, Default, PartialEq)]
struct Bindings(BTreeMap<Action, Option<Chord>>);

impl Bindings {
    fn get(&self, action: Action) -> Option<Chord> {
        self.0
            .get(&action)
            .copied()
            .unwrap_or_else(|| Some(action.default_binding()))
    }

    fn conflict(&self, action: Action, chord: Chord) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|&other| other != action && self.get(other) == Some(chord))
    }

    fn load(path: &Path) -> Result<Self> {
        let raw = match fs::read(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        };
        let saved: BTreeMap<Action, Option<String>> = serde_json::from_slice(&raw)?;
        let overrides: BTreeMap<_, _> = saved
            .into_iter()
            .map(|(action, value)| Ok((action, value.as_deref().map(Chord::parse).transpose()?)))
            .collect::<Result<_>>()?;
        let mut bindings = Self(overrides);
        // Existing custom shortcuts take precedence over new default bindings.
        for action in [
            Action::Find,
            Action::MemoPreview,
            Action::Day,
            Action::CodeBlock,
            Action::Sidebar,
            Action::Board,
        ] {
            if !bindings.0.contains_key(&action)
                && bindings
                    .conflict(action, action.default_binding())
                    .is_some()
            {
                bindings.0.insert(action, None);
            }
        }
        for action in Action::ALL {
            if let Some(chord) = bindings.get(action) {
                ensure!(
                    bindings.conflict(action, chord).is_none(),
                    "快捷键配置存在重复"
                );
            }
        }
        Ok(bindings)
    }

    fn save(&self, path: &Path, expected: &Self) -> Result<()> {
        let saved: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|(&action, chord)| (action, chord.map(|chord| chord.text(false))))
            .collect();
        let parent = path.parent().context("找不到快捷键设置目录")?;
        fs::create_dir_all(parent)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().context("其他窗口正在保存快捷键")?;
        ensure!(
            Self::load(path)? == *expected,
            "快捷键已在其他窗口修改，请重新打开设置。"
        );
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&serde_json::to_vec_pretty(&saved)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}

pub(crate) fn preferences(change: Option<(String, String)>) -> Result<serde_json::Value> {
    let path = crate::platform::config_home()
        .context("找不到用户设置目录")?
        .join("plan/shortcuts.json");
    let mut bindings = Bindings::load(&path)?;
    if let Some((name, value)) = change {
        let previous = bindings.clone();
        let action: Action = serde_json::from_value(name.into())?;
        let chord = match value.as_str() {
            "disabled" => None,
            "default" => Some(action.default_binding()),
            _ => Some(Chord::parse(&value)?),
        };
        if let Some(chord) = chord
            && let Some(conflict) = bindings.conflict(action, chord)
        {
            bail!("快捷键已用于「{}」", conflict.label());
        }
        if chord == Some(action.default_binding()) {
            bindings.0.remove(&action);
        } else {
            bindings.0.insert(action, chord);
        }
        bindings.save(&path, &previous)?;
    }
    let shortcuts=Action::ALL.map(|a|serde_json::json!({"action":a,"label":a.label(),"binding":bindings.get(a).map(|key|key.text(false))}));
    Ok(serde_json::json!(shortcuts))
}

pub(super) struct Shortcuts {
    bindings: Bindings,
    path: Option<PathBuf>,
    open: bool,
    recording: Option<Action>,
    error: Option<String>,
}

impl Shortcuts {
    pub fn sync_external(&mut self) {
        if !self.open
            && let Some(path) = &self.path
            && let Ok(bindings) = Bindings::load(path)
            && bindings != self.bindings
        {
            self.bindings = bindings;
        }
    }
    pub fn load() -> Self {
        let path =
            crate::platform::config_home().map(|base| base.join("plan").join("shortcuts.json"));
        let result = path
            .as_deref()
            .map(Bindings::load)
            .unwrap_or_else(|| Ok(Bindings::default()));
        let (bindings, error) = match result {
            Ok(bindings) => (bindings, None),
            Err(error) => (
                Bindings::default(),
                Some(format!("快捷键配置读取失败，已加载默认值（{error}）")),
            ),
        };
        Self {
            bindings,
            path,
            open: false,
            recording: None,
            error,
        }
    }

    pub fn open(&mut self) {
        self.sync_external();
        self.open = true;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn label(&self, action: Action) -> String {
        self.bindings
            .get(action)
            .map_or_else(|| "未设置".to_owned(), |chord| chord.text(true))
    }

    pub fn consume(&self, ctx: &Context, action: Action) -> bool {
        self.bindings.get(action).is_some_and(|binding| {
            ctx.input_mut(|input| {
                let matched = input
                    .events
                    .iter()
                    .position(|event| Chord::from_event(event) == Some(binding));
                if let Some(index) = matched {
                    input.events.remove(index);
                    true
                } else {
                    false
                }
            })
        })
    }

    pub fn settings_input(&mut self, ctx: &Context) {
        if let Some(action) = self.recording {
            let chord = ctx.input_mut(|input| {
                let chord = input.events.iter().find_map(Chord::from_event);
                if chord.is_some() {
                    input
                        .events
                        .retain(|event| !matches!(event, Event::Key { .. } | Event::Text(_)));
                }
                chord
            });
            if let Some(chord) = chord {
                if chord.key == Key::Escape {
                    self.recording = None;
                    self.error = None;
                } else if let Err(error) = chord.validate() {
                    self.error = Some(error.to_string());
                } else if let Some(other) = self.bindings.conflict(action, chord) {
                    self.error = Some(format!("{} 已用于「{}」", chord.text(true), other.label()));
                } else {
                    self.set(action, Some(chord));
                }
            }
            return;
        }
        if self.consume(ctx, Action::Settings) {
            self.open = !self.open;
        }
        if self.open && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.open = false;
        }
    }

    fn set(&mut self, action: Action, chord: Option<Chord>) {
        let mut next = Bindings(self.bindings.0.clone());
        if chord == Some(action.default_binding()) {
            next.0.remove(&action);
        } else {
            next.0.insert(action, chord);
        }
        self.persist(next);
    }

    fn persist(&mut self, bindings: Bindings) {
        match self
            .path
            .as_deref()
            .context("找不到快捷键设置目录")
            .and_then(|path| bindings.save(path, &self.bindings))
        {
            Ok(()) => {
                self.bindings = bindings;
                self.recording = None;
                self.error = None;
            }
            Err(error) => self.error = Some(format!("无法保存快捷键（{error}）")),
        }
    }

    pub fn show(&mut self, ctx: &Context, drawer: &mut super::drawer::SettingsDrawer) {
        if !self.open {
            return;
        }
        let mut close = false;
        let modal = drawer.show(ctx, "shortcut_settings", 448., |ui| {
            close = style::dialog_title(ui, Icon::Help, "快捷键设置");
            ui.add_space(8.);
            if let Some(action) = self.recording {
                ui.label(RichText::new(format!("为「{}」按下新的组合键", action.label())).strong());
                ui.label(RichText::new("Esc 取消录入").color(palette().muted));
            } else {
                ui.label(RichText::new("点击快捷键，录入新组合").color(palette().muted));
            }
            if let Some(error) = &self.error {
                ui.label(RichText::new(error).color(palette().danger));
            }
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("keymap_rows")
                .max_height((ui.available_height() - 88.).max(130.))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for action in Action::ALL {
                        ui.push_id(action, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_height(34.);
                                ui.label(action.label());
                                let bound = self.bindings.get(action).is_some();
                                let editing = self.recording == Some(action);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled_ui(bound, |ui| {
                                                style::icon_button(
                                                    ui,
                                                    Icon::Close,
                                                    &format!("清除「{}」快捷键", action.label()),
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            self.set(action, None);
                                        }
                                        let label = if editing {
                                            "取消录入".into()
                                        } else {
                                            self.label(action)
                                        };
                                        let p = palette();
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(label)
                                                        .monospace()
                                                        .size(13.)
                                                        .color(if bound || editing {
                                                            p.accent
                                                        } else {
                                                            p.muted
                                                        }),
                                                )
                                                .selected(editing)
                                                .min_size(vec2(99., 30.)),
                                            )
                                            .on_hover_text(format!(
                                                "修改「{}」快捷键",
                                                action.label()
                                            ))
                                            .clicked()
                                        {
                                            self.recording = (!editing).then_some(action);
                                            self.error = None;
                                        }
                                    },
                                );
                            });
                        });
                    }
                });
            ui.add_space(5.0);
            ui.label(
                RichText::new("任务列表   ↑ ↓ 浏览   空格切换完成   Ctrl+A 多选")
                    .size(12.)
                    .color(palette().muted),
            );
            if ui.button("恢复默认").clicked() {
                self.persist(Bindings::default());
            }
        });
        if close || modal.should_close() {
            self.open = false;
            self.recording = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_block_shortcut_is_distinct_from_search_and_respects_overrides() {
        let keys = Bindings::default();
        assert_eq!(
            keys.get(Action::CodeBlock),
            Some(Chord::parse("Ctrl+Shift+K").unwrap())
        );
        assert_ne!(keys.get(Action::CodeBlock), keys.get(Action::Find));
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), r#"{"week":"Ctrl+Shift+K"}"#).unwrap();
        assert_eq!(
            Bindings::load(file.path()).unwrap().get(Action::CodeBlock),
            None
        );
    }

    #[test]
    fn old_bindings_can_own_the_new_navigation_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("shortcuts.json");
        std::fs::write(&config, r#"{"find":"Alt+B","search":"Alt+L"}"#)?;
        let bindings = Bindings::load(&config)?;
        assert!(bindings.get(Action::Board).is_none());
        assert!(bindings.get(Action::Sidebar).is_none());
        assert_eq!(bindings.get(Action::Find), Some(Chord::parse("Alt+B")?));
        assert_eq!(bindings.get(Action::Search), Some(Chord::parse("Alt+L")?));
        Ok(())
    }

    #[test]
    fn older_custom_shortcuts_keep_precedence() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(
            file.path(),
            r#"{"month":"Ctrl+K","week":"Ctrl+E","gantt":"Ctrl+4"}"#,
        )
        .unwrap();
        let keys = Bindings::load(file.path()).unwrap();
        assert_eq!(
            keys.get(Action::Month),
            Some(Action::Find.default_binding())
        );
        assert_eq!(
            keys.get(Action::Week),
            Some(Action::MemoPreview.default_binding())
        );
        assert_eq!(keys.get(Action::Day), None);
        assert_eq!(keys.get(Action::Gantt), Some(Action::Day.default_binding()));
        assert_eq!(keys.get(Action::Find), None);
        assert_eq!(keys.get(Action::MemoPreview), None);
    }

    #[test]
    fn shortcut_format_round_trips_and_modifier_conflicts_are_exact() {
        let bindings = Bindings::default();
        for action in Action::ALL {
            let binding = bindings.get(action).unwrap();
            assert_eq!(Chord::parse(&binding.text(false)).unwrap(), binding);
            assert_eq!(bindings.conflict(action, binding), None);
        }
        let default = Chord::parse("Ctrl+3").unwrap();
        assert_eq!(
            bindings.conflict(Action::Month, default),
            Some(Action::Gantt)
        );
        assert_eq!(
            bindings.conflict(Action::Month, Chord::parse("Ctrl+Shift+3").unwrap()),
            None
        );
        assert!(Chord::parse("N").is_err());
    }

    #[test]
    fn stale_shortcut_window_must_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shortcuts.json");
        let original = Bindings::load(&path)?;
        let mut one = original.clone();
        one.0.insert(Action::Find, None);
        one.save(&path, &original)?;
        let mut two = original.clone();
        two.0.insert(Action::SaveTask, None);
        assert!(two.save(&path, &original).is_err());
        assert!(Bindings::load(&path)? == one);
        Ok(())
    }
}
