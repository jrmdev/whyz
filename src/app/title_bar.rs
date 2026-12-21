use super::Workbench;
use eframe::egui::{
    self, Align, Color32, CursorIcon, Layout, Rect, RichText, Sense, Stroke, StrokeKind,
    ViewportCommand, vec2, viewport::ResizeDirection,
};

impl Workbench {
    pub(super) fn title_bar(&mut self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let resizing = !maximized && resize_edges(ctx);
        let opening = self.opening_project.is_some();
        egui::TopBottomPanel::top("top")
            .exact_height(36.0)
            .frame(egui::Frame::NONE.fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    controls(ui, maximized, resizing);
                    ui.add_space(12.0);
                    self.updater.badge(ui, !opening && !resizing);
                    let rect = ui.available_rect_before_wrap();
                    let drag = ui.interact(rect, ui.id().with("drag"), Sense::click_and_drag());
                    if !resizing {
                        if drag.double_clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                        } else if drag.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.add_space(12.0);
                        let accent = if ui.visuals().dark_mode {
                            Color32::from_rgb(85, 205, 190)
                        } else {
                            Color32::from_rgb(0, 105, 96)
                        };
                        ui.label(RichText::new("WHYZ").size(22.0).color(accent).strong());
                        if opening {
                            ui.weak("Opening project…");
                            return;
                        }
                        if ui.available_width() > 640.0 {
                            ui.weak("HTTP testing workbench");
                        }
                        ui.separator();
                        let name = self.engine.project.lock().unwrap().workspace.name.clone();
                        let mcp_status = self.mcp_status();
                        let status_width = 140.0
                            + if mcp_status.is_some() { 200.0 } else { 0.0 }
                            + if self.browser.process.is_some() {
                                140.0
                            } else {
                                0.0
                            };
                        ui.scope(|ui| {
                            ui.set_max_width(
                                (ui.available_width() - status_width).clamp(60.0, 320.0),
                            );
                            ui.add(egui::Label::new(name).truncate());
                        });
                        ui.separator();
                        if self.engine.is_running() {
                            ui.colored_label(accent, "⏺ Proxy running");
                        } else {
                            ui.weak("○ Proxy stopped");
                        }
                        if let Some(status) = mcp_status {
                            ui.separator();
                            ui.label(status);
                        }
                        if self.browser.process.is_some() {
                            ui.separator();
                            ui.label("⏺ Browser open");
                        }
                    });
                });
            });
    }
}

fn controls(ui: &mut egui::Ui, maximized: bool, resizing: bool) {
    use ViewportCommand::*;
    for (label, command) in [
        ("Close", Close),
        (
            if maximized { "Restore" } else { "Maximise" },
            Maximized(!maximized),
        ),
        ("Minimise", Minimized(true)),
    ] {
        let (rect, response) = ui.allocate_exact_size(vec2(46.0, 36.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let visuals = ui.style().interact(&response);
        let mut color = visuals.fg_stroke.color;
        let painter = ui.painter();
        if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
            let fill = if matches!(command, Close) {
                color = Color32::WHITE;
                Color32::from_rgb(200, 42, 56)
            } else {
                visuals.bg_fill
            };
            painter.rect_filled(rect, 0.0, fill);
        }
        let stroke = Stroke::new(1.3_f32, color);
        let icon = Rect::from_center_size(rect.center(), vec2(11.0, 11.0));
        let outline = |r| painter.rect_stroke(r, 0.0, stroke, StrokeKind::Inside);
        match command {
            Close => {
                painter.line_segment([icon.left_top(), icon.right_bottom()], stroke);
                painter.line_segment([icon.right_top(), icon.left_bottom()], stroke);
            }
            Maximized(false) => {
                let front =
                    Rect::from_min_max(icon.min + vec2(0.0, 3.0), icon.max - vec2(3.0, 0.0));
                painter.line(
                    vec![
                        front.left_top() + vec2(3.0, 0.0),
                        icon.min + vec2(3.0, 0.0),
                        icon.right_top(),
                        icon.max - vec2(0.0, 3.0),
                        front.right_bottom() - vec2(0.0, 3.0),
                    ],
                    stroke,
                );
                outline(front);
            }
            Maximized(true) => {
                outline(icon);
            }
            Minimized(_) => {
                painter.line_segment([icon.left_center(), icon.right_center()], stroke);
            }
            _ => unreachable!(),
        }
        if response.on_hover_text(label).clicked() && !resizing {
            ui.ctx().send_viewport_cmd(command);
        }
    }
}

fn resize_edges(ctx: &egui::Context) -> bool {
    use ResizeDirection::*;
    let Some(pos) = ctx.pointer_hover_pos() else {
        return false;
    };
    let rect = ctx.viewport_rect();
    let (direction, cursor) = match (
        pos.x < rect.left() + 5.0,
        pos.x > rect.right() - 5.0,
        pos.y < rect.top() + 5.0,
        pos.y > rect.bottom() - 5.0,
    ) {
        (true, _, true, _) => (NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (SouthWest, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (NorthEast, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (West, CursorIcon::ResizeHorizontal),
        (_, true, ..) => (East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (South, CursorIcon::ResizeVertical),
        _ => return false,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
    true
}
