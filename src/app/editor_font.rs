use crate::preferences::EditorFont;
use eframe::egui;
use std::sync::{Arc, OnceLock};

fn database() -> &'static fontdb::Database {
    static DATABASE: OnceLock<fontdb::Database> = OnceLock::new();
    DATABASE.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn faces() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<_> = database()
            .faces()
            .filter(|face| face.monospaced && face.style == fontdb::Style::Normal)
            .filter_map(|face| face.families.first().map(|(name, _)| name.as_str()))
            .collect();
        names.sort_by_cached_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        names
    })
}

pub(super) fn picker(
    ui: &mut egui::Ui,
    saved: &EditorFont,
    pending: &mut Option<f32>,
) -> Option<EditorFont> {
    let mut face = saved.face.as_str();
    egui::ComboBox::from_id_salt("global-editor-font")
        .selected_text(if face.is_empty() {
            "Default monospace"
        } else {
            face
        })
        .height(300.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut face, "", "Default monospace");
            for &name in faces() {
                ui.selectable_value(&mut face, name, name);
            }
        });
    let mut size = pending.take().unwrap_or(saved.size);
    let dragging = ui
        .horizontal(|ui| {
            let response = ui.add(
                egui::DragValue::new(&mut size)
                    .range(8.0..=36.0)
                    .speed(0.5)
                    .suffix(" pt")
                    .update_while_editing(false),
            );
            if ui.button("Reset font").clicked() {
                face = "";
                size = EditorFont::default().size;
            }
            response.dragged()
        })
        .inner;
    ui.label(
        egui::RichText::new("Aa Bb  0O  1Il  {} []")
            .monospace()
            .size(size),
    );
    if dragging {
        *pending = Some(size);
        return None;
    }
    (face != saved.face || size != saved.size).then(|| EditorFont {
        face: face.to_owned(),
        size,
    })
}

pub(super) fn apply(ctx: &egui::Context, font: &EditorFont) {
    let mut definitions = egui::FontDefinitions::default();
    if !font.face.is_empty() {
        let db = database();
        let id = db.query(&fontdb::Query {
            families: &[fontdb::Family::Name(&font.face)],
            ..Default::default()
        });
        if let Some(data) = id.and_then(|id| {
            db.with_face_data(id, |bytes, index| {
                let mut data = egui::FontData::from_owned(bytes.to_vec());
                data.index = index;
                data
            })
        }) {
            let name = format!("editor-font:{}", font.face);
            definitions.font_data.insert(name.clone(), Arc::new(data));
            let mut fallback = definitions.families[&egui::FontFamily::Monospace].clone();
            fallback.insert(0, name.clone());
            definitions
                .families
                .insert(egui::FontFamily::Monospace, fallback);
        }
    }
    ctx.set_fonts(definitions);
    apply_size(ctx, font.size);
}

pub(super) fn apply_size(ctx: &egui::Context, size: f32) {
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(
                if size.is_finite() {
                    size.clamp(8.0, 36.0)
                } else {
                    13.0
                },
                egui::FontFamily::Monospace,
            ),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_size_commits_once_after_dragging() {
        let ctx = egui::Context::default();
        let mut pending = Some(19.5);
        let mut saved = EditorFont::default();
        let mut changes = 0;
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let Some(font) = picker(ui, &saved, &mut pending) {
                        saved = font;
                        changes += 1;
                    }
                });
            });
        }
        assert_eq!(changes, 1);
        assert_eq!(saved.size, 19.5);
        assert!(pending.is_none());
    }

    #[test]
    fn size_applies_to_both_themes() {
        let ctx = egui::Context::default();
        apply_size(&ctx, 17.5);
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.set_theme(theme);
            assert_eq!(egui::TextStyle::Monospace.resolve(&ctx.style()).size, 17.5);
        }
    }

    #[test]
    fn font_settings_change_editor_layout_and_missing_faces_fall_back() {
        let ctx = egui::Context::default();
        let font = EditorFont {
            face: "A font that does not exist".into(),
            size: 20.0,
        };
        apply(&ctx, &font);
        let resolved = egui::TextStyle::Monospace.resolve(&ctx.style());
        assert_eq!(resolved.size, 20.0);
        assert_eq!(resolved.family, egui::FontFamily::Monospace);
        if let Some(&face) = faces().first() {
            apply(
                &ctx,
                &EditorFont {
                    face: face.to_owned(),
                    size: 16.0,
                },
            );
            let resolved = egui::TextStyle::Monospace.resolve(&ctx.style());
            assert_eq!(resolved.size, 16.0);
            assert_eq!(resolved.family, egui::FontFamily::Monospace);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let loaded = ui.fonts_mut(|fonts| {
                        fonts.definitions().families[&egui::FontFamily::Monospace][0].clone()
                    });
                    assert_eq!(loaded, format!("editor-font:{face}"));
                    ui.label(
                        egui::RichText::new("Editor text").text_style(egui::TextStyle::Monospace),
                    );
                });
            });
        }
    }
}
