use super::*;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const ABOUT: &str = concat!("关于爽记 · v", env!("CARGO_PKG_VERSION"));

fn tile(
    ui: &mut Ui,
    glyph: Icon,
    text: &str,
    active: bool,
    width: f32,
    small: bool,
) -> egui::Response {
    let (area, response) =
        ui.allocate_exact_size(vec2(width, if small { 36. } else { 39. }), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            text,
        )
    });
    let p = palette();
    let hover = style::transition(ui.ctx(), response.id.with("tile_hover"), response.hovered());
    let selected = style::transition(ui.ctx(), response.id.with("selected"), active);
    if selected > 0. || hover > 0. {
        let fill = if response.is_pointer_button_down_on() {
            p.border
        } else {
            p.surface
                .lerp_to_gamma(p.selected, selected)
                .gamma_multiply(hover.max(selected))
        };
        ui.painter().rect_filled(area, 9, fill);
    }
    style::focus_ring(ui, &response, area, 9);
    let center = if small {
        area.center()
    } else {
        area.left_center() + vec2(20., 0.)
    };
    paint_icon(
        ui.painter(),
        glyph,
        center,
        p.muted.lerp_to_gamma(p.accent, selected),
    );
    if !small {
        text_line(
            ui,
            Rect::from_min_max(area.min + vec2(37., 0.), area.max),
            text,
            13.5,
            p.ink.lerp_to_gamma(p.accent, selected),
        );
    }
    let resp = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if small {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

fn section(ui: &mut Ui, label: &str) {
    ui.add_space(10.);
    ui.horizontal(|ui| {
        ui.add_space(7.);
        field_label(ui, label);
    });
    ui.add_space(2.);
}

impl PlanApp {
    pub(super) fn about_dialog(&mut self, ctx: &Context) {
        if !self.about_open {
            return;
        }
        let mut close = false;
        let p = palette();
        let modal = egui::Modal::new("about_plan".into())
            .frame(card().inner_margin(Margin::same(22)))
            .backdrop_color(Color32::from_black_alpha(80))
            .show(ctx, |ui| {
                ui.set_width(376.);
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new((self.logo.id(), vec2(58., 58.))));
                    ui.add_space(4.);
                    ui.vertical(|ui| {
                        ui.label(style::heading("关于爽记", 21.));
                        field_label(ui, concat!("当前版本  v", env!("CARGO_PKG_VERSION")));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = icon_button(ui, Icon::Close, "关闭 · Esc").clicked();
                    });
                });
                ui.add_space(10.);
                Frame::new()
                    .fill(p.soft)
                    .corner_radius(11)
                    .inner_margin(Margin::same(13))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(style::heading("GitHub 仓库", 15.));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                connections::copy(ui, "复制地址", REPOSITORY);
                            });
                        });
                        ui.hyperlink_to(REPOSITORY, REPOSITORY);
                    });
                ui.add_space(8.);
                field_label(ui, "爽记使用 GPL-3.0-or-later 许可证开源。");
                ui.add_space(9.);
                if ui
                    .add_sized([ui.available_width(), 39.], primary_button("查看发布版本"))
                    .on_hover_text(RELEASES)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES));
                }
            });
        if close || modal.should_close() {
            self.about_open = false;
        }
    }

    fn compact_navigation(&self, ctx: &Context) -> bool {
        let width = ctx.content_rect().width();
        self.navigation_hidden
            || self.editor.is_some() && width < 1030.
            || width < 1010.
                && !self.view.is_list()
                && self.view != View::Summary
                && !self.small_navigation
    }

    pub(super) fn toggle_navigation(&mut self, ctx: &Context) {
        let compact = self.compact_navigation(ctx);
        if compact && self.editor.is_some() && ctx.content_rect().width() < 1030. {
            self.close_editor();
        }
        self.navigation_hidden = !compact;
        self.small_navigation = compact;
        ctx.request_repaint();
    }

    pub(super) fn sidebar(&mut self, ctx: &Context) {
        let p = palette();
        let width = ctx.content_rect().width();
        let expanded = style::expansion(
            ctx,
            egui::Id::new("navigation_width"),
            !self.compact_navigation(ctx),
        );
        let compact = expanded == 0.;
        let full = if width < 1120. {
            212.
        } else if width > 1800. {
            264.
        } else {
            236.
        };
        let panel_width = egui::lerp(66. ..=full, expanded).round();
        let mut selection = None;
        let mut tag = None;
        let timer = self.activity.rail_label();
        let tools = [
            (View::Calendar, Icon::Calendar, "日历"),
            (View::Memos, Icon::Memo, "备忘录"),
            (View::Matrix, Icon::Matrix, "四象限"),
            (View::Gantt, Icon::Gantt, "甘特图"),
            (View::Focus, Icon::Focus, timer.as_str()),
            (View::Habits, Icon::Habits, "习惯"),
        ];
        let lists = [
            (View::Today, Icon::Sun, self.counts.today),
            (View::Open, Icon::Tasks, self.counts.open),
            (View::Week, Icon::Week, self.counts.week),
            (View::Completed, Icon::Done, self.counts.completed),
            (View::Summary, Icon::Summary, 0),
        ];
        let mut toggle = false;
        egui::SidePanel::left("navigation")
            .exact_width(panel_width)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.sidebar())
                    .inner_margin(Margin::symmetric(if compact { 10 } else { 14 }, 14)),
            )
            .show(ctx, |ui| {
                // Keep columns at their natural width while the panel clips the
                // trailing edge. This prevents labels wrapping mid-transition.
                let mut content = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("navigation_content")
                        .max_rect(Rect::from_min_size(
                            ui.max_rect().min,
                            vec2(
                                if compact { 46. } else { full - 28. },
                                ui.max_rect().height(),
                            ),
                        )),
                );
                let ui = &mut content;
                if expanded > 0. && expanded < 1. {
                    ui.multiply_opacity((expanded * 2.).min(1.));
                }
                ui.spacing_mut().item_spacing.y = 3.;
                ui.painter().vline(
                    panel_width - 0.5,
                    ctx.content_rect().y_range(),
                    Stroke::new(1., p.border),
                );
                let (top, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 46.), Sense::hover());
                let brand = Rect::from_center_size(
                    if compact {
                        top.center()
                    } else {
                        top.left_center() + vec2(24., 0.)
                    },
                    vec2(36., 36.),
                );
                egui::Image::new((self.logo.id(), brand.size())).paint_at(ui, brand);
                if compact {
                    let btn = ui
                        .interact(top, ui.id().with("expand"), Sense::click())
                        .on_hover_text("展开导航")
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    btn.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "展开导航")
                    });
                    style::focus_ring(ui, &btn, top, 9);
                    toggle = btn.clicked();
                } else {
                    ui.painter().text(
                        brand.right_center() + vec2(11., -1.),
                        Align2::LEFT_CENTER,
                        crate::APP_NAME,
                        style::heading_font(22.),
                        p.ink,
                    );
                    let logo = Rect::from_min_max(brand.min, brand.max + vec2(60., 0.));
                    let about = ui
                        .interact(logo, ui.id().with("about_logo"), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(ABOUT);
                    about.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, ABOUT)
                    });
                    style::focus_ring(ui, &about, logo, 8);
                    if about.clicked() {
                        self.about_open = true;
                    }
                    ui.scope_builder(
                        egui::UiBuilder::new().max_rect(Rect::from_center_size(
                            top.right_center() - vec2(18., 0.),
                            vec2(29., 29.),
                        )),
                        |ui| {
                            toggle = icon_button(
                                ui,
                                Icon::Panel,
                                &format!("收起导航   {}", self.keymap.label(Shortcut::Sidebar)),
                            )
                            .clicked();
                        },
                    );
                }
                if compact {
                    self.notifications.bell(ui);
                } else {
                    ui.scope_builder(
                        egui::UiBuilder::new().max_rect(Rect::from_center_size(
                            top.right_center() - vec2(56., 0.),
                            vec2(30., 30.),
                        )),
                        |ui| self.notifications.bell(ui),
                    );
                }
                ui.add_space(11.);
                let shortcut = self.keymap.label(Shortcut::Find);
                let search = if compact {
                    tile(
                        ui,
                        Icon::Search,
                        &format!("全局搜索   {shortcut}"),
                        false,
                        ui.available_width(),
                        true,
                    )
                } else {
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::click());
                    ui.painter().rect(
                        rect,
                        10,
                        p.surface,
                        Stroke::new(1., if resp.hovered() { p.accent } else { p.border }),
                        egui::StrokeKind::Inside,
                    );
                    style::focus_ring(ui, &resp, rect, 10);
                    paint_icon(
                        ui.painter(),
                        Icon::Search,
                        rect.left_center() + vec2(19., 0.),
                        p.muted,
                    );
                    ui.painter().text(
                        rect.left_center() + vec2(36., 0.),
                        Align2::LEFT_CENTER,
                        "全局搜索",
                        FontId::proportional(13.),
                        p.muted,
                    );
                    if shortcut.len() <= 9 {
                        ui.painter().text(
                            rect.right_center() - vec2(12., 0.),
                            Align2::RIGHT_CENTER,
                            &shortcut,
                            FontId::proportional(12.),
                            p.muted,
                        );
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "全局搜索")
                    });
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("搜索任务、项目、备忘录   {shortcut}"))
                };
                if search.clicked() {
                    self.start_find();
                }
                ui.add_space(10.);
                let footer = if compact { 137. } else { 109. };
                let room = (ui.available_height() - footer).max(100.);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(("nav_items", compact))
                    .max_height(room)
                    .show(ui, |ui| {
                        drag::scroll(ui);
                        for (view, icon, count) in lists {
                            let active = view == self.view
                                && !(view == View::Open && self.search.starts_with('#'));
                            let title = view.title(&[]);
                            let item = if compact {
                                tile(ui, icon, title, active, ui.available_width(), true)
                            } else {
                                nav_item(ui, NavGlyph::Icon(icon), title, count, active)
                            };
                            if drag::dragging(ctx) {
                                let dest = match view {
                                    View::Today => {
                                        Some(Destination::Date(Local::now().date_naive()))
                                    }
                                    View::Completed => Some(Destination::Complete(true)),
                                    View::Open => Some(Destination::Complete(false)),
                                    _ => None,
                                };
                                if let Some(dest) = dest {
                                    drag::target(ui, item.rect, dest);
                                }
                            }
                            if item.clicked() {
                                selection = Some(view);
                            }
                        }
                        ui.add_space(9.);
                        ui.separator();
                        if !compact {
                            section(ui, "工作区");
                        }
                        for row in tools.chunks(if compact { 1 } else { 2 }) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.;
                                let w = if compact {
                                    ui.available_width()
                                } else {
                                    (ui.available_width() - 4.) / 2.
                                };
                                for &(view, glyph, label) in row {
                                    let button =
                                        tile(ui, glyph, label, view == self.view, w, compact);
                                    if view == View::Focus && self.activity.pending_session() {
                                        ui.painter().circle_filled(
                                            button.rect.right_top() + vec2(-6., 8.),
                                            3.,
                                            p.accent,
                                        );
                                    }
                                    if button.clicked() {
                                        selection = Some(view);
                                    }
                                }
                            });
                        }
                        ui.add_space(10.);
                        ui.separator();
                        ui.add_space(5.);
                        let header = ui.horizontal(|ui| {
                            if !compact {
                                ui.add_space(7.);
                                field_label(
                                    ui,
                                    if drag::dragging(ctx) {
                                        "移出项目"
                                    } else {
                                        "项目"
                                    },
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if compact {
                                    ui.add_space(4.);
                                }
                                if ui
                                    .add_enabled_ui(self.ready && !self.busy, |ui| {
                                        icon_button(ui, Icon::Plus, "新建项目")
                                    })
                                    .inner
                                    .clicked()
                                {
                                    self.project_editor = Some(ProjectDraft {
                                        id: None,
                                        name: String::new(),
                                        focus: true,
                                    });
                                }
                            });
                        });
                        drag::target(ui, header.response.rect, Destination::Project(INBOX_ID));
                        for project in self.snapshot.projects.iter().filter(|p| p.id != INBOX_ID) {
                            let view = View::Project(project.id);
                            let color = style::project_color(project.id);
                            let response = if compact {
                                let (r, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 34.),
                                    Sense::click(),
                                );
                                if self.view == view || resp.hovered() {
                                    ui.painter().rect_filled(r, 9, p.selected);
                                }
                                ui.painter().circle_filled(r.center(), 6., color);
                                style::focus_ring(ui, &resp, r, 9);
                                resp.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::SelectableLabel,
                                        true,
                                        self.view == view,
                                        &project.name,
                                    )
                                });
                                resp.on_hover_text(&project.name)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                            } else {
                                nav_item(
                                    ui,
                                    NavGlyph::Project(color),
                                    &project.name,
                                    project.open_count,
                                    view == self.view,
                                )
                            };
                            drag::target(ui, response.rect, Destination::Project(project.id));
                            if response.clicked() {
                                selection = Some(view);
                            }
                            response.context_menu(|ui| {
                                if ui
                                    .add_enabled(!self.busy, Button::new("项目状态设置"))
                                    .clicked()
                                {
                                    self.stage_editor = Some(stages::Settings::new(project));
                                    ui.close();
                                }
                                if ui.button("重命名项目").clicked() {
                                    self.project_editor = Some(ProjectDraft {
                                        id: Some(project.id),
                                        name: project.name.clone(),
                                        focus: true,
                                    });
                                    ui.close();
                                }
                            });
                        }
                        if !compact && !self.tags.is_empty() {
                            section(ui, "标签");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6., 7.);
                                for (label, count) in &self.tags {
                                    let active = self.view == View::Open
                                        && self.search.strip_prefix('#') == Some(label);
                                    let resp = ui
                                        .add(
                                            Button::new(
                                                RichText::new(format!("# {label}   {count}"))
                                                    .size(12.5)
                                                    .color(if active { p.accent } else { p.muted }),
                                            )
                                            .corner_radius(8)
                                            .stroke(Stroke::NONE)
                                            .fill(if active { p.selected } else { p.surface })
                                            .truncate(),
                                        )
                                        .on_hover_text(label);
                                    if drag::dragging(ctx) {
                                        drag::target(
                                            ui,
                                            resp.rect,
                                            Destination::Label(label.clone()),
                                        );
                                    }
                                    if resp.clicked() {
                                        tag = Some(format!("#{label}"));
                                    }
                                }
                            });
                        }
                    });
                ui.add_space(8.);
                ui.separator();
                ui.add_space(5.);
                let wx = self.weixin.status(self.connections.background_wechat());
                self.connections.strip(ui, wx, compact);
                ui.add_space(4.);
                let connected = wx == crate::links::WeChat::Online;
                if compact {
                    let button = tile(
                        ui,
                        Icon::Chat,
                        if connected {
                            "微信已连接"
                        } else {
                            "微信"
                        },
                        false,
                        ui.available_width(),
                        true,
                    );
                    connections::wechat_dot(ui, &button, wx);
                    if button.clicked() {
                        self.weixin.open = true;
                    }
                    let settings = tile(
                        ui,
                        Icon::Appearance,
                        "设置",
                        false,
                        ui.available_width(),
                        true,
                    );
                    egui::Popup::menu(&settings).show(|ui| {
                        if ui.button("外观").clicked() {
                            self.appearance.start(ui.ctx());
                            ui.close();
                        }
                        if ui.button("数据备份").clicked() {
                            self.backup_open = true;
                            ui.close();
                        }
                        if ui.button("快捷键").clicked() {
                            self.keymap.open();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("关于爽记").clicked() {
                            self.about_open = true;
                            ui.close();
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        let actions = [
                            (
                                Icon::Chat,
                                if connected {
                                    "微信已连接"
                                } else {
                                    "微信"
                                },
                            ),
                            (Icon::Backup, "数据备份"),
                            (Icon::Appearance, "外观"),
                            (Icon::Help, "快捷键"),
                            (Icon::Info, ABOUT),
                        ];
                        let count = actions.len() as f32;
                        ui.spacing_mut().item_spacing.x =
                            (ui.available_width() - count * 34.) / (count - 1.);
                        for (icon, label) in actions {
                            let button = tile(ui, icon, label, false, 34., true);
                            if matches!(icon, Icon::Chat) {
                                connections::wechat_dot(ui, &button, wx);
                            }
                            if button.clicked() {
                                match icon {
                                    Icon::Chat => self.weixin.open = true,
                                    Icon::Backup => self.backup_open = true,
                                    Icon::Appearance => self.appearance.start(ui.ctx()),
                                    Icon::Help => self.keymap.open(),
                                    Icon::Info => self.about_open = true,
                                    _ => unreachable!(),
                                }
                            }
                        }
                    });
                }
            });
        if toggle {
            self.toggle_navigation(ctx);
        }
        if let Some(view) = selection {
            if view == self.view {
                self.close_editor();
                self.search.clear();
                self.stage_filter = None;
                self.refresh_rows();
            }
            self.select_view(view);
        }
        if let Some(tag) = tag {
            self.close_editor();
            self.select_view(View::Open);
            self.search = tag;
            self.refresh_rows();
        }
    }
}
