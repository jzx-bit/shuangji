use super::*;
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use std::{cell::Cell, io::Write};

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub ink: Color32,
    pub soft: Color32,
    pub compact: bool,
    page_fill: Color32,
    pub on_accent: Color32,
    pub control: Color32,
    pub online: Color32,
    pub muted: Color32,
    pub border: Color32,
    pub side: Color32,
    pub nav: Color32,
    pub canvas: Color32,
    pub surface: Color32,
    pub code: Color32,
    pub code_border: Color32,
    pub accent: Color32,
    pub selected: Color32,
    pub danger: Color32,
    pub danger_bg: Color32,
    pub amber: Color32,
    pub amber_bg: Color32,
    pub project_colors: [Color32; 5],
}

// The UI and its custom painters share the palette selected at the start of each frame.
thread_local! {
    static ACTIVE: Cell<Palette> = Cell::new(Settings::default().colors(false));
}

pub(super) fn palette() -> Palette {
    ACTIVE.get()
}

const PRESETS: [(&str, [u8; 3]); 7] = [
    ("晴空蓝", [57, 85, 219]),
    ("青柠", [191, 237, 71]),
    ("紫罗兰", [125, 76, 194]),
    ("玫瑰", [184, 55, 109]),
    ("琥珀", [178, 89, 23]),
    ("松青", [20, 103, 83]),
    ("石墨", [78, 89, 110]),
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
enum Mode {
    Light,
    Dark,
    System,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
enum Tone {
    #[default]
    Slate,
    Ocean,
    Sand,
    Iris,
}

const TONES: [(Tone, &str); 4] = [
    (Tone::Slate, "雾灰"),
    (Tone::Ocean, "海湾"),
    (Tone::Sand, "暖砂"),
    (Tone::Iris, "鸢尾"),
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Settings {
    mode: Mode,
    #[serde(default)]
    tone: Tone,
    accent: [u8; 3],
    #[serde(default)]
    reduce_motion: bool,
    #[serde(default)]
    scene: art::Scene,
    #[serde(default)]
    compact: bool,
    #[serde(default)]
    pub(super) background: Option<u64>,
    #[serde(default = "initial_transparency")]
    pub(super) transparency: u8,
    #[serde(default)]
    pub(super) keep_scene: bool,
}

fn initial_transparency() -> u8 {
    50
}

impl Palette {
    pub(super) fn page(self) -> Color32 {
        self.page_fill
    }

    pub(super) fn picture(self) -> bool {
        self.page_fill.a() < 255
    }

    fn use_wallpaper(&mut self, transparency: u8, dark: bool) {
        if transparency == 100 {
            return;
        }
        let alpha = 1. - f32::from(transparency) / 100.;
        // Keep a readable foreground even on a white image in dark mode or vice versa.
        self.page_fill = self.canvas.gamma_multiply(0.42 + 0.26 * alpha);
        let extreme = if dark { Color32::WHITE } else { Color32::BLACK };
        let worst = self
            .canvas
            .lerp_to_gamma(extreme, alpha)
            .blend(self.page_fill);
        for color in [
            &mut self.muted,
            &mut self.accent,
            &mut self.amber,
            &mut self.danger,
        ] {
            *color = readable(*color, worst, self.ink);
        }
    }

    pub(super) fn panel(self) -> Color32 {
        if self.picture() {
            self.surface.gamma_multiply(0.74)
        } else {
            self.surface
        }
    }
    pub(super) fn sidebar(self) -> Color32 {
        if self.picture() {
            self.nav.gamma_multiply(0.75)
        } else {
            self.nav
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Light,
            tone: Tone::default(),
            accent: PRESETS[0].1,
            reduce_motion: false,
            scene: art::Scene::Auto,
            compact: false,
            background: None,
            transparency: initial_transparency(),
            keep_scene: false,
        }
    }
}

pub(super) fn contrast(a: Color32, b: Color32) -> f32 {
    fn luminance(c: Color32) -> f32 {
        let [r, g, b, _] = egui::Rgba::from(c).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

// Keep hue where possible, including for custom accents and syntax themes.
pub(super) fn readable(color: Color32, background: Color32, ink: Color32) -> Color32 {
    for i in 0..20 {
        let candidate = color.lerp_to_gamma(ink, i as f32 / 20.);
        if contrast(candidate, background) >= 4.5 {
            return candidate;
        }
    }
    ink
}

impl Settings {
    fn colors(&self, dark: bool) -> Palette {
        let pair = |day: [u8; 3], night: [u8; 3]| {
            let [r, g, b] = if dark { night } else { day };
            Color32::from_rgb(r, g, b)
        };
        // The page, rail, raised surfaces and controls have independent lightness.
        // A different base tint is independent of the user's accent and follows OS mode.
        let tint = match self.tone {
            Tone::Slate => pair([116, 139, 175], [101, 128, 173]),
            Tone::Ocean => pair([37, 145, 178], [18, 134, 180]),
            Tone::Sand => pair([192, 137, 67], [180, 121, 65]),
            Tone::Iris => pair([144, 98, 198], [134, 91, 195]),
        };
        let layer = |light, night, strength| {
            Color32::from_gray(if dark { night } else { light }).lerp_to_gamma(tint, strength)
        };
        let canvas = layer(253, 9, 0.11);
        let nav = layer(249, 0, if dark { 0.085 } else { 0.15 });
        let surface = layer(255, 25, if dark { 0.12 } else { 0. });
        let side = layer(249, 39, 0.18);
        let ink = layer(18, 251, 0.07);
        let [r, g, b] = self.accent;
        let mut accent = Color32::from_rgb(r, g, b);
        // A custom swatch has to work for text on selected rows as well as buttons.
        let selected_bg = |a| surface.lerp_to_gamma(a, if dark { 0.14 } else { 0.09 });
        while [selected_bg(accent), side, nav, canvas]
            .into_iter()
            .any(|bg| contrast(accent, bg) < 4.6)
        {
            accent = accent.lerp_to_gamma(ink, 0.12);
        }
        Palette {
            ink,
            accent,
            surface,
            nav,
            canvas,
            side,
            selected: selected_bg(accent),
            compact: self.compact,
            page_fill: canvas,
            on_accent: pair([255, 255, 255], [15, 18, 26]),
            soft: layer(254, 39, 0.12),
            code: pair([231, 238, 248], [9, 14, 24]),
            code_border: pair([168, 186, 211], [77, 94, 121]),
            online: pair([8, 120, 74], [58, 217, 141]),
            control: pair([108, 119, 140], [135, 148, 173]),
            muted: pair([79, 92, 114], [176, 188, 209]),
            border: layer(235, 48, 0.23),
            danger: pair([185, 49, 65], [255, 143, 153]),
            danger_bg: pair([255, 237, 240], [73, 38, 50]),
            amber: pair([152, 80, 9], [255, 194, 118]),
            amber_bg: pair([255, 244, 221], [65, 49, 32]),
            project_colors: [
                pair([46, 89, 185], [138, 178, 255]),
                pair([13, 111, 116], [107, 212, 196]),
                pair([156, 75, 20], [255, 176, 123]),
                pair([110, 73, 175], [196, 168, 255]),
                pair([169, 57, 114], [249, 159, 205]),
            ],
        }
    }

    pub(super) fn path() -> anyhow::Result<PathBuf> {
        Ok(crate::platform::config_home()
            .ok_or_else(|| anyhow::anyhow!("找不到应用配置目录"))?
            .join("plan/appearance.json"))
    }

    fn decode(bytes: Option<&[u8]>) -> anyhow::Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(Self::default());
        };
        let options: Self = serde_json::from_slice(bytes)?;
        anyhow::ensure!(
            options.transparency <= 100,
            "背景透明度须在 0% 至 100% 之间"
        );
        Ok(options)
    }

    fn read(path: &std::path::Path) -> anyhow::Result<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, path: &std::path::Path, snapshot: &mut Option<Vec<u8>>) -> anyhow::Result<()> {
        let parent = path.parent().expect("appearance directory");
        fs::create_dir_all(parent)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|e| anyhow::anyhow!("无法锁定外观设置，请稍后重试 · {e}"))?;
        anyhow::ensure!(
            Self::read(path)? == *snapshot,
            "其他窗口已修改外观，请取消后重新打开外观设置。"
        );
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        *snapshot = Some(bytes);
        Ok(())
    }
}

pub(super) struct Appearance {
    saved: Settings,
    snapshot: Option<Vec<u8>>,
    current: Settings,
    applied: Option<(Settings, egui::Theme)>,
    pub open: bool,
    background_tab: bool,
    wallpaper: wallpaper::Wallpaper,
    error: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ThemePatch {
    mode: Option<Mode>,
    tone: Option<Tone>,
    /// Three RGB byte values.
    accent: Option<[u8; 3]>,
    reduce_motion: Option<bool>,
    compact: Option<bool>,
    scene: Option<art::Scene>,
    /// Existing wallpaper transparency, 0 to 100.
    transparency: Option<u8>,
    keep_scene: Option<bool>,
}

pub(crate) fn preferences(patch: Option<ThemePatch>) -> anyhow::Result<serde_json::Value> {
    let path = Settings::path()?;
    let mut snapshot = Settings::read(&path)?;
    let mut current = Settings::decode(snapshot.as_deref())?;
    if let Some(change) = patch {
        if let Some(v) = change.mode {
            current.mode = v;
        }
        if let Some(v) = change.tone {
            current.tone = v;
        }
        if let Some(v) = change.accent {
            current.accent = v;
        }
        if let Some(v) = change.reduce_motion {
            current.reduce_motion = v;
        }
        if let Some(v) = change.compact {
            current.compact = v;
        }
        if let Some(v) = change.scene {
            current.scene = v;
        }
        if let Some(v) = change.transparency {
            anyhow::ensure!(v <= 100, "图片透明度应为 0 到 100");
            current.transparency = v;
        }
        if let Some(v) = change.keep_scene {
            current.keep_scene = v;
        }
        current.save(&path, &mut snapshot)?;
    }
    let mut data = serde_json::to_value(current)?;
    data["background"] = current.background.is_some().into();
    Ok(data)
}

impl Appearance {
    pub fn sync_external(&mut self, ctx: &Context) {
        if !self.open
            && !self.wallpaper.busy()
            && let Ok(bytes) = Settings::path().and_then(|p| Settings::read(&p))
            && bytes != self.snapshot
        {
            *self = Self::load(ctx);
        }
    }
    pub fn load(ctx: &Context) -> Self {
        let mut snapshot = None;
        let load = Settings::path()
            .and_then(|path| Settings::read(&path))
            .and_then(|bytes| {
                snapshot = bytes;
                Settings::decode(snapshot.as_deref())
            });
        let (saved, error) = match load {
            Ok(settings) => (settings, None),
            Err(e) => (
                Settings::default(),
                Some(format!("读取外观设置失败，已使用默认配色。{e}")),
            ),
        };
        let mut state = Self {
            saved,
            snapshot,
            current: saved,
            applied: None,
            open: error.is_some(),
            background_tab: false,
            wallpaper: Default::default(),
            error,
        };
        if let Some(id) = saved.background {
            state.wallpaper.load(ctx, id);
        }
        state.begin_frame(ctx);
        state
    }
    pub fn begin_frame(&mut self, ctx: &Context) {
        if let Some(id) = self.wallpaper.poll(ctx) {
            if self.current.background != Some(id) && self.current.transparency == 100 {
                self.current.transparency = initial_transparency();
            }
            self.current.background = Some(id);
            self.applied = None;
        }
        if self.wallpaper.error.is_some() && !self.open {
            self.open = true;
            self.background_tab = true;
        }
        let mode = match self.current.mode {
            Mode::Light => egui::ThemePreference::Light,
            Mode::Dark => egui::ThemePreference::Dark,
            Mode::System => egui::ThemePreference::System,
        };
        if self
            .applied
            .is_none_or(|(old, _)| old.mode != self.current.mode)
        {
            ctx.set_theme(mode);
        }
        let key = (self.current, ctx.theme());
        if self.applied != Some(key) {
            let dark = key.1 == egui::Theme::Dark;
            let mut colors = self.current.colors(dark);
            if self.wallpaper.available() {
                colors.use_wallpaper(self.current.transparency, dark);
            }
            ACTIVE.set(colors);
            configure_style(ctx);
            if self.current.reduce_motion {
                ctx.style_mut(|style| {
                    style.animation_time = 0.;
                    style.scroll_animation = egui::style::ScrollAnimation::none();
                });
            }
            self.applied = Some(key);
        }
    }
    pub fn draw_wallpaper(&self, ctx: &Context) {
        self.wallpaper.draw(ctx, self.current.transparency);
    }
    pub fn scene(&self) -> art::Scene {
        if palette().picture() && !self.current.keep_scene {
            art::Scene::Plain
        } else {
            self.current.scene
        }
    }

    pub fn start(&mut self, ctx: &Context) {
        let refreshed = Settings::path().and_then(|path| Settings::read(&path));
        if !matches!(refreshed, Ok(ref bytes) if *bytes == self.snapshot && Settings::decode(bytes.as_deref()).is_ok())
        {
            let tab = self.background_tab;
            *self = Self::load(ctx);
            self.background_tab = tab;
        }
        self.open = true;
    }

    fn save(&mut self) -> anyhow::Result<()> {
        self.current.save(&Settings::path()?, &mut self.snapshot)?;
        self.wallpaper.commit(&self.current, self.saved.background);
        self.saved = self.current;
        Ok(())
    }
    fn tone_picker(&mut self, ui: &mut Ui) {
        let dark = ui.visuals().dark_mode;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.;
            for (tone, label) in TONES {
                let preview = Settings {
                    tone,
                    ..self.current
                }
                .colors(dark);
                let active = self.current.tone == tone;
                let (tile, response) = ui.allocate_exact_size(vec2(w, 70.), Sense::click());
                let mut r = tile.shrink(3.);
                r.max.y -= 22.;
                let brush = ui.painter();
                brush.rect_filled(r, 7, preview.canvas);
                let mut rail = r;
                rail.max.x = r.left() + r.width() * 0.27;
                brush.rect_filled(rail, 7, preview.nav);
                for i in 0..2 {
                    let y = r.top() + 6. + i as f32 * 16.;
                    let row = Rect::from_min_max(
                        pos2(rail.right() + 4., y),
                        pos2(r.right() - 6., y + 12.),
                    );
                    brush.rect_filled(row, 3, preview.surface);
                    brush.circle_filled(row.left_center() + vec2(6., 0.), 2., preview.accent);
                    brush.hline(
                        row.left() + 12. ..=row.right() - 6.,
                        row.center().y,
                        Stroke::new(2., preview.border),
                    );
                }
                let focus = active || response.has_focus() || response.hovered();
                let edge = if focus {
                    palette().accent
                } else {
                    palette().border
                };
                brush.rect_stroke(
                    r,
                    7,
                    Stroke::new(if focus { 1.6 } else { 1. }, edge),
                    egui::StrokeKind::Outside,
                );
                brush.text(
                    tile.center_bottom() - vec2(0., 10.),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(13.),
                    if active {
                        palette().accent
                    } else {
                        palette().muted
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, active, label)
                });
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.current.tone = tone;
                }
            }
        });
    }

    pub fn dialog(&mut self, ctx: &Context, drawer: &mut drawer::SettingsDrawer) {
        if !self.open {
            return;
        }
        let mut cancel = false;
        let response = drawer.show(ctx, "appearance", 430., |ui| {
            cancel = style::dialog_title(ui, Icon::Appearance, "外观");
            ui.add_space(10.);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.background_tab, false, "主题");
                ui.selectable_value(&mut self.background_tab, true, "全局背景");
            });
            ui.add_space(5.);
            let height = (ui.available_height() - 72.).max(160.);
            egui::ScrollArea::vertical()
                .id_salt(("appearance_tab", self.background_tab))
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    style::reveal(ui, self.background_tab);
                    if self.background_tab {
                        self.wallpaper.controls(ui, &mut self.current);
                    } else {
                        ui.horizontal(|ui| {
                            for (mode, title) in [
                                (Mode::Light, "浅色"),
                                (Mode::Dark, "深色"),
                                (Mode::System, "跟随系统"),
                            ] {
                                ui.selectable_value(&mut self.current.mode, mode, title);
                            }
                        });
                        ui.add_space(12.);
                        field_label(ui, "底色");
                        self.tone_picker(ui);
                        ui.add_space(8.);
                        field_label(ui, "强调色");
                        ui.horizontal(|ui| {
                            for (name, rgb) in PRESETS {
                                let (rect, response) =
                                    ui.allocate_exact_size(vec2(32., 35.), Sense::click());
                                let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                ui.painter().circle_filled(rect.center(), 12., color);
                                if self.current.accent == rgb {
                                    draw_check(
                                        ui.painter(),
                                        rect.center(),
                                        if contrast(color, Color32::WHITE) >= 3.0 {
                                            Color32::WHITE
                                        } else {
                                            Color32::BLACK
                                        },
                                        0.85,
                                    );
                                    ui.painter().circle_stroke(
                                        rect.center(),
                                        15.,
                                        Stroke::new(1.4, palette().accent),
                                    );
                                }
                                style::focus_ring(ui, &response, rect, 8);
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::RadioButton,
                                        true,
                                        self.current.accent == rgb,
                                        name,
                                    )
                                });
                                if response
                                    .on_hover_text(name)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.current.accent = rgb;
                                }
                            }
                            ui.separator();
                            ui.label("自选");
                            ui.color_edit_button_srgb(&mut self.current.accent);
                        });
                        ui.add_space(14.);
                        field_label(ui, "插画");
                        art::scene_picker(ui, &mut self.current.scene);
                        ui.add_space(10.);
                        ui.separator();
                        ui.add(style::toggle("紧凑任务列表", &mut self.current.compact))
                            .on_hover_text("缩短任务行，隐藏标签和备注预览");
                        ui.add(style::toggle(
                            "减少动态效果",
                            &mut self.current.reduce_motion,
                        ));
                        if palette().picture() && !self.current.keep_scene {
                            field_label(ui, "插画已隐藏，可在「全局背景」中开启");
                        }
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(palette().danger, error);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.wallpaper.busy(), Button::new("恢复默认"))
                    .clicked()
                {
                    self.current = Settings::default();
                    self.wallpaper.reset();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.wallpaper.busy(), primary_button("保存"))
                        .clicked()
                    {
                        match self.save() {
                            Ok(()) => {
                                self.open = false;
                                self.error = None;
                            }
                            Err(e) => self.error = Some(format!("保存失败 · {e}")),
                        }
                    }
                    cancel |= ui.button("取消").clicked();
                });
            });
        });
        if cancel || response.should_close() {
            self.open = false;
            self.current = self.saved;
            self.wallpaper.cancel();
            self.applied = None;
            self.error = None;
        }
        if self.applied.is_none_or(|(old, _)| old != self.current) {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
pub(super) fn test_theme(dark: bool) {
    ACTIVE.set(Settings::default().colors(dark));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_theme_and_custom_accent_contrast() {
        let old: Settings =
            serde_json::from_str(r#"{"mode":"Dark","accent":[191,237,71]}"#).unwrap();
        assert_eq!(old.scene, art::Scene::Auto);
        assert_eq!(old.tone, Tone::Slate);
        for (tone, _) in TONES {
            for dark in [false, true] {
                for accent in PRESETS.into_iter().map(|(_, c)| c).chain([
                    [0; 3],
                    [255; 3],
                    [255, 0, 0],
                    [0, 255, 0],
                    [0, 0, 255],
                ]) {
                    let p = Settings {
                        accent,
                        tone,
                        ..old
                    }
                    .colors(dark);
                    for c in [
                        p.canvas, p.surface, p.nav, p.selected, p.side, p.soft, p.code,
                    ] {
                        assert!(contrast(p.ink, c) >= 4.5);
                        assert!(contrast(p.muted, c) >= 4.5, "{dark} {accent:?} {c:?}");
                        assert!(contrast(p.accent, c) >= 4.5, "{dark} {accent:?} {c:?}");
                    }
                    assert!(contrast(p.code, p.surface) > 1.14, "{tone:?} {dark}");
                    assert!(contrast(p.code_border, p.code) > 1.5);
                    assert!(contrast(p.accent, p.on_accent) >= 4.5);
                    assert!(contrast(p.danger, p.danger_bg) >= 4.5);
                    assert!(contrast(p.amber, p.amber_bg) >= 4.5);
                }
            }
        }
    }
    #[test]
    fn wallpaper_keeps_small_text_legible() {
        for (tone, _) in TONES {
            for dark in [false, true] {
                for transparency in 0..=100 {
                    for (_, accent) in PRESETS {
                        let mut p = Settings {
                            tone,
                            accent,
                            ..Settings::default()
                        }
                        .colors(dark);
                        p.use_wallpaper(transparency, dark);
                        assert_eq!(p.picture(), transparency < 100);
                        for extreme in [Color32::BLACK, Color32::WHITE] {
                            let under = p
                                .canvas
                                .lerp_to_gamma(extreme, 1. - f32::from(transparency) / 100.);
                            for bg in [p.page(), p.sidebar(), p.panel()] {
                                let bg = under.blend(bg);
                                for text in [p.ink, p.muted, p.accent, p.amber, p.danger] {
                                    assert!(
                                        contrast(text, bg) >= 4.5,
                                        "{dark} {transparency} {text:?} {bg:?}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn old_config_and_concurrent_windows() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("appearance.json");
        let mut first = Settings::read(&path)?;
        let mut second = first.clone();
        let mut settings = Settings::decode(first.as_deref())?;
        assert_eq!(settings.transparency, 50);
        settings.background = Some(5);
        settings.tone = Tone::Iris;
        settings.save(&path, &mut first)?;
        assert!(Settings::default().save(&path, &mut second).is_err());
        let disk = Settings::read(&path)?;
        assert_eq!(disk, first);
        assert_eq!(Settings::decode(disk.as_deref())?.background, Some(5));
        assert_eq!(Settings::decode(disk.as_deref())?.tone, Tone::Iris);
        settings.transparency = 75;
        settings.save(&path, &mut first)?;
        assert_eq!(
            Settings::decode(Settings::read(&path)?.as_deref())?.transparency,
            75
        );
        assert!(
            Settings::decode(Some(
                br#"{"mode":"Light","accent":[0,0,0],"transparency":101}"#
            ))
            .is_err()
        );
        Ok(())
    }
}
