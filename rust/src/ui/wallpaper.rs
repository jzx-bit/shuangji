use super::*;
use anyhow::{Context as _, Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::{
    io::{Cursor, Read},
    path::Path,
    sync::mpsc,
};
use tempfile::TempPath;

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
const LONG_EDGE: u32 = 2560;

pub(super) fn path(id: u64) -> Result<PathBuf> {
    Ok(super::appearance::Settings::path()?.with_file_name(format!("background-{id:016x}.png")))
}

fn decode(file: &Path) -> Result<DynamicImage> {
    let mut bytes = Vec::new();
    let mut open = fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.custom_flags(libc::O_NONBLOCK);
    }
    let input = open.open(file).context("无法打开背景图片")?;
    let meta = input.metadata()?;
    ensure!(meta.is_file(), "请选择本地图片文件");
    ensure!(meta.len() <= MAX_BYTES, "图片超过 32 MB，请选择较小的图片");
    input.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "图片超过 32 MB，请选择较小的图片"
    );
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP)
        ),
        "请选择 JPG、PNG 或 WebP 图片"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().context("图片文件无法解码")?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0
            && h > 0
            && u64::from(w) * u64::from(h) <= MAX_PIXELS
            && decoder.total_bytes() <= MAX_PIXELS * 4,
        "图片尺寸过大，请使用 4000 万像素以内的图片"
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder).context("背景图片损坏或尺寸过大")?;
    image.apply_orientation(orientation);
    Ok(if image.width().max(image.height()) > LONG_EDGE {
        image.thumbnail(LONG_EDGE, LONG_EDGE)
    } else {
        image
    })
}

struct Ready {
    pixels: egui::ColorImage,
    pending: Option<TempPath>,
    id: u64,
}

fn prepare(file: &Path, existing: Option<u64>) -> Result<Ready> {
    let img = decode(file)?;
    let rgba = img.into_rgba8();
    let (id, pending) = if let Some(id) = existing {
        (id, None)
    } else {
        let id = getrandom::u64().map_err(|_| anyhow::anyhow!("无法分配背景文件名"))?;
        (id, Some(store_copy(&rgba, path(id)?)?))
    };
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok(Ready {
        pixels,
        pending,
        id,
    })
}

// A failed write or cancelled preview must leave the previously saved file untouched.
fn store_copy(rgba: &image::RgbaImage, dest: PathBuf) -> Result<TempPath> {
    fs::create_dir_all(dest.parent().expect("appearance directory"))?;
    let file = crate::platform::private_file_options().open(&dest)?;
    let guard = TempPath::try_from_path(dest)?;
    let mut output = std::io::BufWriter::new(file);
    rgba.write_to(&mut output, ImageFormat::Png)?;
    output.into_inner()?.sync_all()?;
    Ok(guard)
}

#[derive(Default)]
pub(super) struct Wallpaper {
    active: Option<egui::TextureHandle>,
    saved: Option<egui::TextureHandle>,
    pending: Option<TempPath>,
    loading: Option<Receiver<Result<Option<Ready>>>>,
    restoring: bool,
    pub error: Option<String>,
}

impl Wallpaper {
    pub fn load(&mut self, ctx: &Context, id: u64) {
        match path(id) {
            Ok(file) => self.start(ctx, Some(file), Some(id)),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub fn busy(&self) -> bool {
        self.loading.is_some()
    }
    pub fn available(&self) -> bool {
        self.active.is_some()
    }

    fn start(&mut self, ctx: &Context, file: Option<PathBuf>, existing: Option<u64>) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.error = None;
        let job = std::thread::Builder::new()
            .name("plan-background".into())
            .spawn(move || {
                let path = file.or_else(|| {
                    rfd::FileDialog::new()
                        .set_title("选择爽记背景图片")
                        .add_filter("背景图片", &["jpg", "jpeg", "png", "webp"])
                        .pick_file()
                });
                let _ = tx.send(path.map(|path| prepare(&path, existing)).transpose());
                ctx.request_repaint();
            });
        match job {
            Ok(_) => {
                self.loading = Some(rx);
                self.restoring = existing.is_some();
            }
            Err(e) => self.error = Some(format!("无法启动图片导入 · {e}")),
        }
    }
    pub fn poll(&mut self, ctx: &Context) -> Option<u64> {
        let result = match self.loading.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("图片处理进程已中断")),
        };
        self.loading = None;
        self.restoring = false;
        match result {
            Ok(Some(ready)) => {
                self.active = Some(ctx.load_texture(
                    "user-background",
                    ready.pixels,
                    egui::TextureOptions::LINEAR,
                ));
                if ready.pending.is_none() {
                    self.saved = self.active.clone();
                }
                self.pending = ready.pending;
                Some(ready.id)
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                None
            }
            Ok(None) => None,
        }
    }

    pub fn reset(&mut self) {
        self.active = None;
        self.loading = None;
        self.restoring = false;
        self.pending = None;
        self.error = None;
    }
    pub fn cancel(&mut self) {
        if self.restoring {
            return;
        }
        self.reset();
        self.active = self.saved.clone();
    }
    pub fn commit(&mut self, settings: &appearance::Settings, previous: Option<u64>) {
        self.error = None;
        if let Some(mut guard) = self.pending.take() {
            guard.disable_cleanup(true);
        }
        self.saved = self.active.clone();
        if let Some(old) = previous.filter(|id| Some(*id) != settings.background) {
            let remove = || -> Result<()> {
                match fs::remove_file(path(old)?) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(e.into()),
                }
            };
            if let Err(e) = remove() {
                self.error = Some(format!("设置已保存，旧背景副本清理失败 · {e}"));
            }
        }
    }

    pub fn draw(&self, ctx: &Context, transparency: u8) {
        if let Some(texture) = &self.active
            && transparency < 100
        {
            let rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.rect_filled(rect, 0, palette().canvas);
            painter.image(
                texture.id(),
                rect,
                cover_uv(texture.size_vec2(), rect.size()),
                tint(transparency),
            );
        }
    }

    pub fn controls(&mut self, ui: &mut Ui, settings: &mut appearance::Settings) {
        let p = palette();
        let h = (ui.ctx().content_rect().height() * 0.24).clamp(100., 168.);
        let (rect, action) = ui.allocate_exact_size(
            vec2(ui.available_width(), h),
            if self.busy() {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        ui.painter().rect_filled(rect, 13, p.canvas);
        if let Some(texture) = &self.active {
            egui::Image::new((texture.id(), rect.size()))
                .uv(cover_uv(texture.size_vec2(), rect.size()))
                .tint(tint(settings.transparency))
                .corner_radius(13)
                .paint_at(ui, rect);
            if settings.transparency == 100 {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "背景已隐藏，调低透明度即可显示",
                    FontId::proportional(14.),
                    p.muted,
                );
            }
        } else {
            let center = rect.center();
            paint_icon(
                ui.painter(),
                Icon::Scenery,
                center - vec2(0., 27.),
                p.accent,
            );
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                "点击选择图片，或拖到这里",
                style::heading_font(15.),
                p.ink,
            );
            ui.painter().text(
                center + vec2(0., 26.),
                Align2::CENTER_CENTER,
                "JPG、PNG、WebP  ·  最大 32 MB",
                FontId::proportional(12.5),
                p.muted,
            );
        }
        let hovered = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        ui.painter().rect_stroke(
            rect,
            13,
            Stroke::new(
                1.4,
                if action.hovered() || hovered {
                    p.accent
                } else {
                    p.border
                },
            ),
            egui::StrokeKind::Inside,
        );
        style::focus_ring(ui, &action, rect, 12);
        action.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, !self.busy(), "选择背景图片")
        });
        let mut choose = action
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
        ui.horizontal(|ui| {
            choose |= ui
                .add_enabled(
                    !self.busy(),
                    Button::new(if self.available() {
                        "更换图片…"
                    } else {
                        "导入图片…"
                    }),
                )
                .clicked();
            if ui
                .add_enabled(
                    !self.busy() && settings.background.is_some(),
                    Button::new("移除背景"),
                )
                .clicked()
            {
                self.reset();
                settings.background = None;
            }
            if self.busy() {
                ui.spinner();
                ui.label("正在加载图片…");
            }
        });
        if !self.busy() {
            let dropped = ui
                .ctx()
                .input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
            if choose || dropped.is_some() {
                self.start(ui.ctx(), dropped, None);
            }
        }
        ui.add_space(6.);
        ui.add_enabled_ui(self.available(), |ui| {
            ui.horizontal(|ui| {
                ui.label("图片透明度");
                ui.spacing_mut().slider_width = (ui.available_width() - 84.).max(100.);
                ui.add(egui::Slider::new(&mut settings.transparency, 0..=100).suffix("%"));
            });
            ui.add(style::toggle(
                "保留今日和专注页的插画",
                &mut settings.keep_scene,
            ));
        });
        ui.label(
            RichText::new("透明度越高，图片越淡。保存后仅在本机保留副本，移除不会删除原图。")
                .color(p.muted)
                .size(12.5),
        );
        if let Some(error) = &self.error {
            ui.colored_label(p.danger, error);
        }
    }
}

fn tint(transparency: u8) -> Color32 {
    Color32::from_white_alpha(((100 - u32::from(transparency)) * 255 / 100) as u8)
}

fn cover_uv(image: egui::Vec2, target: egui::Vec2) -> Rect {
    let scale = target.x * image.y / (target.y * image.x);
    Rect::from_center_size(pos2(0.5, 0.5), vec2(scale.min(1.), (1. / scale).min(1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_supported_files_fit_and_reject_bad_inputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("photo");
        let img = DynamicImage::new_rgb8(2700, 135);
        for fmt in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            img.save_with_format(&file, fmt)?;
            let result = decode(&file)?;
            assert_eq!((result.width(), result.height()), (2560, 128));
        }
        assert!(decode(dir.path()).is_err());
        fs::write(&file, b"not a png")?;
        assert!(decode(&file).is_err());
        fs::File::create(&file)?.set_len(MAX_BYTES + 1)?;
        assert!(decode(&file).unwrap_err().to_string().contains("32 MB"));
        Ok(())
    }

    #[test]
    fn discarded_copy_is_deleted_and_committed_copy_survives() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let copy = dir.path().join("background.png");
        let rgba = image::RgbaImage::new(16, 9);
        let mut wp = Wallpaper {
            pending: Some(store_copy(&rgba, copy.clone())?),
            ..Default::default()
        };
        assert!(store_copy(&rgba, copy.clone()).is_err());
        wp.cancel();
        assert!(!copy.exists());
        wp.pending = Some(store_copy(&rgba, copy.clone())?);
        wp.commit(&appearance::Settings::default(), None);
        drop(wp);
        assert_eq!(decode(&copy)?.into_rgba8(), rgba);
        Ok(())
    }

    #[test]
    fn cover_center_crops_without_distorting() {
        assert_eq!(
            cover_uv(vec2(2., 1.), vec2(1., 1.)),
            Rect::from_min_max(pos2(0.25, 0.), pos2(0.75, 1.))
        );
        assert_eq!(
            cover_uv(vec2(1., 2.), vec2(1., 1.)),
            Rect::from_min_max(pos2(0., 0.25), pos2(1., 0.75))
        );
        assert_eq!(tint(0), Color32::WHITE);
        assert_eq!(tint(100), Color32::TRANSPARENT);
    }
}
