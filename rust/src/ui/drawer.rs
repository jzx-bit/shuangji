use super::*;
use egui::{Pos2, UiBuilder, emath::TSTransform, epaint::ClippedShape};

/// Travel is in fractions of the full panel width. Reversing mid-flight starts
/// from the last displayed position, never from the opposite end.
#[derive(Default)]
struct Slide {
    open: bool,
    start: f64,
    last: f64,
    from: f32,
    position: f32,
}

impl Slide {
    fn advance(&mut self, now: f64, open: bool, reduced: bool) -> f32 {
        let target = if open { 1. } else { 0. };
        if open != self.open {
            self.start = now;
            self.from = self.position;
            self.open = open;
        } else if self.position != target {
            // Loading fonts, artwork or a syntax for the first time can take a
            // whole frame. Don't skip the slide while the UI was blocked.
            self.start += (now - self.last - 0.04).max(0.);
        }
        self.last = now;
        let distance = (target - self.from).abs();
        let duration = if open { 0.245 } else { 0.19 };
        let elapsed = (now - self.start) as f32;
        let travel = duration * distance.sqrt();
        self.position = if reduced || elapsed >= travel {
            self.from = target;
            target
        } else {
            let t = elapsed / travel;
            let eased = if open {
                egui::emath::easing::cubic_out(t)
            } else {
                egui::emath::easing::quadratic_in_out(t)
            };
            self.from + (target - self.from) * eased
        };
        self.position
    }
}

#[derive(Default)]
pub(super) struct Drawer {
    slide: Slide,
    origin: Pos2,
    // Only the last painted frame. Never keep a second editable draft or run
    // save/shortcut handlers on a closing editor.
    last_frame: Vec<ClippedShape>,
}

impl Drawer {
    fn remember(&mut self, ctx: &Context, layer: egui::LayerId, first: usize, origin: Pos2) {
        self.origin = origin;
        self.last_frame.clear();
        if ctx.style().animation_time > 0. {
            ctx.graphics(|layers| {
                let paint = layers
                    .get(layer)
                    .expect("drawer layer")
                    .all_entries()
                    .skip(first);
                self.last_frame.extend(paint.cloned());
            });
        }
    }

    fn replay(&self, ctx: &Context, layer: egui::LayerId, rect: Rect) {
        let offset = TSTransform::from_translation(rect.min - self.origin);
        ctx.graphics_mut(|layers| {
            let paint = layers.entry(layer);
            for mut item in self.last_frame.iter().cloned() {
                item.transform(offset);
                paint.add(item.clip_rect.intersect(rect), item.shape);
            }
        });
    }

    pub(super) fn clear(&mut self) {
        self.slide = Slide::default();
        self.last_frame.clear();
    }
}

impl PlanApp {
    pub(super) fn right_panel(&mut self, ctx: &Context) {
        let open = self.editor.is_some();
        let reduced = ctx.style().animation_time == 0.;
        let t = self
            .drawer
            .slide
            .advance(ctx.input(|i| i.time), open, reduced);
        let moving = t != if open { 1. } else { 0. };
        if moving {
            ctx.request_repaint();
        }
        let space = ctx.available_rect();
        let width = style::detail_width(ctx).round();
        let travel = (width * t).round();
        let overview = self.view.is_list() && !self.board && ctx.content_rect().width() >= 1030.;
        // A wide list keeps the same width. In calendar, board and narrow
        // windows only reserve the visible part, not the full drawer at once.
        if overview && t < 1. {
            self.overview_panel(ctx, open || moving);
        } else if travel > 0. {
            egui::SidePanel::right("drawer_space")
                .exact_width(travel)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::NONE)
                .show(ctx, |_| {});
        }
        if !open && t == 0. {
            self.drawer.last_frame.clear();
            return;
        }

        // Lay out once at full width. The screen edge clips the moving panel
        // so that text and buttons travel together without rewrapping.
        let origin = pos2(space.right() - travel, space.top());
        let rect = Rect::from_min_size(origin, vec2(width, space.height()));
        let layer = egui::LayerId::background();
        let mut ui = Ui::new(
            ctx.clone(),
            egui::Id::new("task_editor"),
            UiBuilder::new().layer_id(layer).max_rect(rect),
        );
        ui.set_clip_rect(space);
        let p = palette();
        if overview && moving {
            let shadow = egui::Shadow {
                offset: [-4, 0],
                blur: 20,
                spread: 0,
                color: Color32::from_black_alpha((34. * (4. * t * (1. - t))) as u8),
            };
            ui.painter().add(shadow.as_shape(rect, 0));
        }
        ui.set_clip_rect(rect);
        ui.set_min_size(rect.size());
        ui.painter().rect_filled(rect, 0, p.surface);
        ui.painter()
            .vline(rect.left(), rect.y_range(), Stroke::new(1., p.border));
        if open {
            let first = ctx.graphics(|layers| layers.get(layer).unwrap().next_idx().0);
            self.task_editor(ctx, &mut ui);
            self.drawer.remember(ctx, layer, first, origin);
        } else {
            self.drawer.replay(ctx, layer, rect);
        }
    }
}

/// Settings share one position and motion, including when switching tabs.
/// The modal continues to handle the backdrop, focus, popups and Escape.
#[derive(Default)]
pub(super) struct SettingsDrawer {
    motion: Drawer,
    displayed: bool,
    id: Option<egui::Id>,
    width: f32,
}

impl SettingsDrawer {
    fn geometry(&mut self, ctx: &Context, open: bool) -> (Rect, Color32) {
        let t = self.motion.slide.advance(
            ctx.input(|i| i.time),
            open,
            ctx.style().animation_time == 0.,
        );
        if t != if open { 1. } else { 0. } {
            ctx.request_repaint();
        }
        let screen = ctx.content_rect();
        let pos = pos2(
            screen.right() - ((self.width + 12.) * t).round(),
            screen.top() + 36.,
        );
        (
            Rect::from_min_size(pos, vec2(self.width, screen.height() - 48.)),
            Color32::from_black_alpha((80. * t) as u8),
        )
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        name: &'static str,
        width: f32,
        contents: impl FnOnce(&mut Ui),
    ) -> egui::ModalResponse<()> {
        self.displayed = true;
        self.width = width + 48.;
        let (rect, shade) = self.geometry(ctx, true);
        let id = egui::Id::new(name);
        self.id = Some(id);
        let mut first = 0;
        let result = Self::modal(ctx, id, rect, shade)
            .frame(card().inner_margin(Margin::same(23)))
            .show(ctx, |ui| {
                // Frame::show reserves a background shape before the controls.
                // On exit only replay the body, keeping the backdrop stationary.
                first = ctx.graphics(|layers| layers.get(ui.layer_id()).unwrap().next_idx().0);
                ui.set_width(width);
                ui.set_height(rect.height() - 48.);
                ui.spacing_mut().item_spacing.y = 9.;
                contents(ui);
            });
        self.motion
            .remember(ctx, result.response.layer_id, first, rect.min);
        result
    }

    fn modal(ctx: &Context, id: egui::Id, rect: Rect, shade: Color32) -> egui::Modal {
        let area = egui::Modal::default_area(id)
            .anchor(Align2::LEFT_TOP, rect.min - ctx.content_rect().min)
            .default_size(rect.size())
            .constrain(false)
            .fade_in(false);
        egui::Modal::new(id).area(area).backdrop_color(shade)
    }

    pub(super) fn finish(&mut self, ctx: &Context, other_modal: bool) {
        if std::mem::take(&mut self.displayed) {
            return;
        }
        if other_modal || self.motion.last_frame.is_empty() {
            self.motion.clear();
            return;
        }
        let (rect, shade) = self.geometry(ctx, false);
        if self.motion.slide.position == 0. {
            self.motion.clear();
            return;
        }
        // Keep the modal hit target while visible so a second click cannot
        // activate a task or a destructive control behind the closing sheet.
        Self::modal(ctx, self.id.expect("visible settings drawer"), rect, shade)
            .frame(card().inner_margin(0.))
            .show(ctx, |ui| {
                ui.set_min_size(rect.size() - vec2(2., 2.));
                self.motion.replay(ctx, ui.layer_id(), rect);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_reverses_from_visible_position_and_settles() {
        let mut slide = Slide::default();
        assert_eq!(slide.advance(3., true, false), 0.);
        let mid = slide.advance(3.07, true, false);
        assert!(mid > 0. && mid < 1.);
        assert_eq!(slide.advance(3.07, false, false), mid);
        let leaving = slide.advance(3.13, false, false);
        assert!(leaving < mid && leaving > 0.);
        assert_eq!(slide.advance(3.13, true, false), leaving);
        for i in 1..=10 {
            slide.advance(3.13 + i as f64 * 0.025, true, false);
        }
        assert_eq!(slide.position, 1.);
        assert_eq!(slide.advance(3.41, false, true), 0.);
        assert_eq!(slide.advance(3.42, true, true), 1.);
        assert_eq!(slide.advance(3.43, true, false), 1.);
    }
}
