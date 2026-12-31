use super::*;
use rmcp::schemars;
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash, schemars::JsonSchema,
)]
pub(super) enum Scene {
    #[default]
    Auto,
    Lake,
    Sunset,
    Beacon,
    Plain,
}

impl Scene {
    fn actual(self, dark: bool) -> Self {
        match self {
            Self::Auto if dark => Self::Beacon,
            Self::Auto => Self::Lake,
            _ => self,
        }
    }
    fn texture(self, ctx: &Context) -> egui::TextureId {
        let scene = self.actual(ctx.style().visuals.dark_mode);
        let id = egui::Id::new(("scene", scene));
        if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
            return texture.id();
        }
        let bytes: &[u8] = match scene {
            Self::Lake => include_bytes!("../../assets/sunny.png"),
            Self::Sunset => include_bytes!("../../assets/dusk.png"),
            Self::Beacon => include_bytes!("../../assets/moon.png"),
            _ => unreachable!(),
        };
        let pixels = eframe::icon_data::from_png_bytes(bytes).expect("bundled scene");
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [pixels.width as usize, pixels.height as usize],
            &pixels.rgba,
        );
        let texture = ctx.load_texture(
            format!("scene-{scene:?}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        let handle = texture.id();
        ctx.data_mut(|d| d.insert_temp(id, texture));
        handle
    }
    pub fn paint(self, ui: &Ui, r: Rect, radius: u8, shade: bool) {
        if self == Self::Plain {
            ui.painter().rect_filled(r, radius, palette().side);
            return;
        }
        // Continue the color under the title instead of stretching the sun at ultrawide sizes.
        let extra = r.width() - r.height() * 4.15;
        let wide = extra > radius as f32;
        let mut image = r;
        let mut corners = egui::CornerRadius::same(radius);
        let matte = match self.actual(ui.visuals().dark_mode) {
            Self::Lake => Color32::from_rgb(32, 68, 114),
            Self::Sunset => Color32::from_rgb(63, 37, 72),
            Self::Beacon => Color32::from_rgb(7, 24, 52),
            _ => unreachable!(),
        };
        if wide {
            image.min.x += extra;
            corners.nw = 0;
            corners.sw = 0;
            ui.painter().rect_filled(r, radius, matte);
        }
        let aspect = image.aspect_ratio();
        let uv_size = vec2((aspect / 3.).min(1.), (3. / aspect).min(1.));
        let uv = Rect::from_center_size(pos2(0.5 + 0.11 * (1. - uv_size.x), 0.5), uv_size);
        egui::Image::new((self.texture(ui.ctx()), image.size()))
            .uv(uv)
            .corner_radius(corners)
            .paint_at(ui, image);
        if shade {
            let dark = Color32::from_rgba_unmultiplied(9, 20, 53, 139);
            // One mesh lets fractional DPI and rounded corners share an exact edge.
            let mut fade = egui::Mesh::default();
            let rad = radius as f32;
            let mut stripe = |x: f32, pad: f32, color: Color32| {
                let n = fade.vertices.len() as u32;
                fade.colored_vertex(pos2(x, r.top() + pad), color);
                fade.colored_vertex(pos2(x, r.bottom() - pad), color);
                if n > 0 {
                    fade.add_triangle(n - 2, n - 1, n);
                    fade.add_triangle(n - 1, n, n + 1);
                }
            };
            if wide {
                stripe(image.left(), 0., matte);
                stripe(image.left() + 0.22 * image.width(), 0., dark);
            } else {
                for i in 0..=10 {
                    let a = std::f32::consts::FRAC_PI_2 * i as f32 / 10.;
                    stripe(r.left() + rad * (1. - a.cos()), rad * (1. - a.sin()), dark);
                }
                stripe(r.left() + 0.29 * r.width(), 0., dark);
            }
            stripe(
                image.left() + 0.64 * image.width(),
                0.,
                Color32::TRANSPARENT,
            );
            ui.painter().add(egui::Shape::mesh(fade));
        }
    }
}

pub(super) fn scene_picker(ui: &mut Ui, selected: &mut Scene) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 4. * ui.spacing().item_spacing.x) / 5.;
        for (scene, label) in [
            (Scene::Auto, "随主题"),
            (Scene::Lake, "晴山"),
            (Scene::Sunset, "晚霞"),
            (Scene::Beacon, "夜航"),
            (Scene::Plain, "纯色"),
        ] {
            let (r, response) = ui.allocate_exact_size(vec2(w, 72.), Sense::click());
            let active = *selected == scene;
            let mut picture = r.shrink(3.);
            picture.max.y -= 24.;
            scene.paint(ui, picture, 7, false);
            if scene == Scene::Plain {
                paint_icon(ui.painter(), Icon::Panel, picture.center(), palette().muted);
            }
            if active || response.hovered() || response.has_focus() {
                ui.painter().rect_stroke(
                    picture.expand(2.),
                    9,
                    Stroke::new(
                        1.7,
                        if active {
                            palette().accent
                        } else {
                            palette().muted
                        },
                    ),
                    egui::StrokeKind::Outside,
                );
            }
            ui.painter().text(
                r.center_bottom() - vec2(0., 10.),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.),
                if active {
                    palette().accent
                } else {
                    palette().ink
                },
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, label)
            });
            if response.clicked() {
                *selected = scene;
            }
        }
    });
}

// Draw at the user's scale and accent, including in high-contrast dark themes.
pub(super) fn paper(ui: &mut Ui, writing: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(186., 115.), Sense::hover());
    let p = palette();
    let painter = ui.painter();
    let c = r.center();
    painter.circle_filled(c, 53., p.selected.gamma_multiply(0.78));
    let sheet = Rect::from_center_size(c - vec2(3., 0.), vec2(68., 82.));
    painter.rect_filled(
        sheet.translate(vec2(-7., 5.)),
        9,
        p.accent.gamma_multiply(0.34),
    );
    painter.rect(
        sheet,
        9,
        p.surface,
        Stroke::new(1.6, p.accent),
        egui::StrokeKind::Inside,
    );
    if writing {
        painter.rect_filled(
            Rect::from_min_size(sheet.min + vec2(12., 12.), vec2(22., 6.)),
            3,
            p.accent,
        );
    } else {
        painter.rect_filled(
            Rect::from_center_size(sheet.center_top(), vec2(30., 10.)),
            4,
            p.accent,
        );
    }
    for i in 0..3 {
        let y = sheet.top() + 29. + i as f32 * 15.;
        let x = sheet.left() + if writing { 12. } else { 25. };
        let end = sheet.right() - if i == 2 { 24. } else { 11. };
        painter.rect_filled(
            Rect::from_min_max(pos2(x, y - 2.), pos2(end, y + 2.)),
            2,
            p.control.gamma_multiply(0.52),
        );
        if !writing {
            draw_check(painter, pos2(sheet.left() + 14., y), p.accent, 0.52);
        }
    }
    let badge = sheet.right_bottom() - vec2(0., 9.);
    painter.circle(badge, 19., p.accent, Stroke::new(3., p.surface));
    if writing {
        paint_icon(painter, Icon::Plus, badge, p.on_accent);
    } else {
        draw_check(painter, badge, p.on_accent, 1.15);
    }
    for (x, y, n, tone) in [
        (52., -20., 9., p.amber),
        (-56., -29., 5., p.accent),
        (-60., 20., 7., p.amber),
    ] {
        let a = c + vec2(x, y);
        for v in [vec2(n, 0.), vec2(0., n)] {
            painter.line_segment([a - v, a + v], Stroke::new(2.5, tone));
        }
    }
    painter.circle_filled(c + vec2(64., 1.), 3., p.accent);
    painter.circle_filled(c + vec2(-53., 4.), 2., p.control);
}
