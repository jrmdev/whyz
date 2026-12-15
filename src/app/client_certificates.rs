use super::{Event, FileAction, Workbench, subsection_heading};
use crate::client_tls::{self, ClientCertificate};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{io::Read, path::PathBuf, sync::Arc};

#[derive(Default)]
pub(super) struct Draft {
    host: String,
    pub(super) path: Option<PathBuf>,
    pub(super) password: String,
    importing: bool,
}

impl Workbench {
    pub(super) fn client_certificates(&mut self, ui: &mut egui::Ui) {
        subsection_heading(ui, "Client TLS certificates");
        ui.weak("Certificates apply to new TLS connections for the exact host on any port. They stay in memory until you close or switch projects.");
        ui.add_enabled_ui(
            !self.client_certificate.importing && !self.file_dialog_open,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Host");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.client_certificate.host)
                            .hint_text("api.example.com")
                            .desired_width(180.0),
                    );
                    if ui.button("Choose PKCS#12 file…").clicked() {
                        self.choose_file(ui.ctx(), FileAction::ClientCertificate);
                    }
                    if let Some(path) = &self.client_certificate.path {
                        ui.label(path.file_name().unwrap_or_default().to_string_lossy())
                            .on_hover_text(path.display().to_string());
                    }
                    ui.label("Password");
                    egui::TextEdit::singleline(&mut self.client_certificate.password)
                        .password(true)
                        .hint_text("Optional")
                        .desired_width(130.0)
                        .show(ui)
                        .state
                        .clear_undoer();
                    let draft = &mut self.client_certificate;
                    if ui
                        .add_enabled(
                            !draft.host.trim().is_empty() && draft.path.is_some(),
                            egui::Button::new("Add certificate"),
                        )
                        .clicked()
                        && let Some(path) = draft.path.clone()
                    {
                        draft.importing = true;
                        let host = draft.host.clone();
                        let password = std::mem::take(&mut draft.password);
                        let engine = Arc::downgrade(&self.engine);
                        let tx = self.tx.clone();
                        let ctx = ui.ctx().clone();
                        self.runtime.spawn_blocking(move || {
                            let result = load(path, &host, &password);
                            let _ = tx.send(Event::ClientCertificate(engine, result));
                            ctx.request_repaint();
                        });
                    }
                    if draft.importing {
                        ui.spinner();
                    }
                });
            },
        );
        let mut settings = self.engine.settings();
        if settings.client_certificates.is_empty() {
            return;
        }
        let mut changed = false;
        egui::ScrollArea::horizontal()
            .id_salt("client-tls")
            .show(ui, |ui| {
                egui::Grid::new("client-tls-table")
                    .striped(true)
                    .max_col_width(250.0)
                    .show(ui, |ui| {
                        for label in [
                            "Enabled",
                            "Host",
                            "Type",
                            "Subject",
                            "Issuer",
                            "Intermediate CA",
                            "Key",
                            "",
                        ] {
                            ui.strong(label);
                        }
                        ui.end_row();
                        settings.client_certificates.retain(|host, cert| {
                            changed |= ui
                                .checkbox(&mut cert.enabled, "")
                                .on_hover_text(format!("Use certificate for {host}"))
                                .changed();
                            ui.label(host);
                            ui.label("PKCS#12");
                            for field in [
                                &cert.subject,
                                &cert.issuer,
                                &cert.intermediate_ca,
                                &cert.key,
                            ] {
                                ui.add(egui::Label::new(field).wrap());
                            }
                            let remove = ui.button("Remove").clicked();
                            changed |= remove;
                            ui.end_row();
                            !remove
                        });
                    });
            });
        if changed {
            self.report(self.engine.configure(settings));
        }
    }

    pub(super) fn finish_client_certificate(
        &mut self,
        result: Result<(String, ClientCertificate)>,
    ) {
        self.client_certificate.importing = false;
        let result = result.and_then(|(host, cert)| {
            let mut settings = self.engine.settings();
            ensure!(
                !settings.client_certificates.contains_key(&host),
                "Remove the existing certificate for {host} before adding another."
            );
            settings.client_certificates.insert(host, cert);
            self.engine.configure(settings)
        });
        if self.report(result).is_some() {
            self.client_certificate = Draft::default();
            self.notify("Proxy", "Client TLS certificate added.");
        }
    }
}

fn load(path: PathBuf, host: &str, password: &str) -> Result<(String, ClientCertificate)> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .context("Could not open the PKCS#12 file")?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "PKCS#12 file exceeds 16 MiB");
    client_tls::import(host, &bytes, password)
}
