use crate::display_timezone::DisplayTimezone;
use eframe::egui;
use std::sync::OnceLock;

fn search_key(label: &str) -> String {
    label.trim().replace('_', " ").to_ascii_lowercase()
}

fn matches(query: &str) -> impl Iterator<Item = DisplayTimezone> {
    static OPTIONS: OnceLock<Vec<(DisplayTimezone, String)>> = OnceLock::new();
    let options = OPTIONS.get_or_init(|| {
        [DisplayTimezone::Utc, DisplayTimezone::Local]
            .into_iter()
            .chain(
                chrono_tz::TZ_VARIANTS
                    .into_iter()
                    .filter(|&zone| zone != chrono_tz::UTC)
                    .map(DisplayTimezone::Named),
            )
            .map(|zone| (zone, search_key(zone.label())))
            .collect()
    });
    let key = search_key(query);
    options
        .iter()
        .filter_map(move |(zone, label)| label.contains(&key).then_some(*zone))
}

pub(super) fn picker(
    ui: &mut egui::Ui,
    saved: DisplayTimezone,
    search: &mut String,
) -> Option<DisplayTimezone> {
    let mut selected = saved;
    let popup = egui::ComboBox::from_label("Display timezone")
        .selected_text(saved.label())
        .width(280.0)
        .height(300.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.add(egui::TextEdit::singleline(search).hint_text("Search timezones"));
            let mut results = matches(search).peekable();
            if results.peek().is_none() {
                ui.weak("No matching timezones");
            }
            for zone in results {
                if ui
                    .selectable_value(&mut selected, zone, zone.label())
                    .clicked()
                {
                    ui.close();
                }
            }
        });
    if popup.inner.is_none() || selected != saved {
        search.clear();
    }
    (selected != saved).then_some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_accepts_city_names_and_zone_ids() {
        let ny = DisplayTimezone::Named(chrono_tz::America::New_York);
        assert!(matches("  NEW york ").any(|zone| zone == ny));
        assert!(matches("america/new_york").any(|zone| zone == ny));
        assert!(matches("no such city").next().is_none());
    }

    #[test]
    fn lists_utc_once_and_keeps_system_local() {
        assert_eq!(matches("").filter(|zone| zone.label() == "UTC").count(), 1);
        assert_eq!(matches("SYSTEM").next(), Some(DisplayTimezone::Local));
    }
}
