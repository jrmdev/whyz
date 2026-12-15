use super::{Event, FileAction, Workbench, subsection_heading};
use crate::client_tls::{self, ClientCertificate};
use anyhow::{Result, ensure};
use eframe::egui;
use std::{path::PathBuf, sync::Arc};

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
        ui.weak("Certificates apply to new TLS connections for the exact host on any port. Projects remember file paths and certificate details. Enter passwords again after reopening.");
        let mut settings = self.engine.settings();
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
                            egui::Button::new(
                                if settings
                                    .client_certificates
                                    .get(draft.host.trim())
                                    .is_some_and(|c| c.problem.is_some())
                                {
                                    "Load certificate"
                                } else {
                                    "Add certificate"
                                },
                            ),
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
                            let result = client_tls::import(&host, &path, &password);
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
                            "File",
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
                                .add_enabled(
                                    cert.resolver.is_some(),
                                    egui::Checkbox::new(&mut cert.enabled, ""),
                                )
                                .on_hover_text(format!("Use certificate for {host}"))
                                .changed();
                            ui.label(host);
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(cert.path.display().to_string()).wrap());
                                if let Some(problem) = cert.problem {
                                    ui.colored_label(ui.visuals().warn_fg_color, problem);
                                    let unlock = problem == client_tls::PASSWORD_REQUIRED;
                                    let label = if unlock {
                                        "Unlock…"
                                    } else {
                                        "Locate file…"
                                    };
                                    if ui
                                        .add_enabled(
                                            !self.client_certificate.importing
                                                && !self.file_dialog_open,
                                            egui::Button::new(label),
                                        )
                                        .clicked()
                                    {
                                        self.client_certificate = Draft {
                                            host: host.clone(),
                                            path: unlock.then(|| cert.path.clone()),
                                            ..Default::default()
                                        };
                                        if !unlock {
                                            self.choose_file(
                                                ui.ctx(),
                                                FileAction::ClientCertificate,
                                            );
                                        }
                                    }
                                }
                            });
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
                settings
                    .client_certificates
                    .get(&host)
                    .is_none_or(|c| c.problem.is_some()),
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
