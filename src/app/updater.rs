use super::Workbench;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Cursor, Read},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

const LATEST: &str = "https://api.github.com/repos/jrmdev/whyz/releases/latest";
const MAX_ARCHIVE: u64 = 128 << 20;
const MAX_BINARY: u64 = 384 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("macos", "aarch64") => Some("macos-arm64"),
        _ => None,
    }
}

impl Release {
    fn newer_asset(&self, current: &Version, platform: &str) -> Option<(Version, &Asset)> {
        let tag = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        let version = Version::parse(tag).ok()?;
        if self.draft
            || self.prerelease
            || !version.pre.is_empty()
            || !version.build.is_empty()
            || version <= *current
        {
            return None;
        }
        let name = format!("whyz-{version}-{platform}.zip");
        let asset = self.assets.iter().find(|a| a.name == name)?;
        Some((version, asset))
    }
}

struct Update {
    version: Version,
    binary: tempfile::TempPath,
    checksum: [u8; 32],
}

fn stage(version: Version, asset: &Asset, bytes: Vec<u8>) -> Result<Update> {
    ensure!(bytes.len() as u64 == asset.size, "Incomplete update");
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    ensure!(
        asset.digest.as_ref() == Some(&digest),
        "Update checksum mismatch"
    );
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(zip.len() == 1, "Unexpected update archive");
    let entry = zip.by_name(if cfg!(windows) { "whyz.exe" } else { "whyz" })?;
    let size = entry.size();
    ensure!(
        entry.is_file() && (1..=MAX_BINARY).contains(&size),
        "Invalid executable"
    );
    let mut file = tempfile::NamedTempFile::new()?;
    ensure!(
        io::copy(&mut entry.take(size + 1), &mut file)? == size,
        "Incomplete executable"
    );
    let mut hash = Sha256::new();
    io::copy(&mut file.reopen()?, &mut hash)?;
    Ok(Update {
        version,
        binary: file.into_temp_path(),
        checksum: hash.finalize().into(),
    })
}

fn check(current: &Version, platform: &str) -> Result<Option<Update>> {
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(crate::tls::provider())
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .user_agent(concat!("whyz/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .new_agent();
    let metadata = agent
        .get(LATEST)
        .call()?
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()?;
    let release: Release = serde_json::from_slice(&metadata)?;
    let Some((version, asset)) = release.newer_asset(current, platform) else {
        return Ok(None);
    };
    ensure!(
        (1..=MAX_ARCHIVE).contains(&asset.size) && asset.digest.is_some(),
        "Invalid release metadata"
    );
    let url = format!(
        "https://github.com/jrmdev/whyz/releases/download/{}/{}",
        release.tag_name, asset.name
    );
    let bytes = agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(asset.size + 1)
        .read_to_vec()?;
    stage(version, asset, bytes).map(Some)
}

type Restart = mpsc::Sender<(PathBuf, Option<PathBuf>)>;

#[derive(Default)]
pub(super) struct Updater {
    pending: Option<mpsc::Receiver<Update>>,
    ready: Option<Update>,
    restart: Option<Restart>,
    confirming: bool,
    error: Option<String>,
}

impl Updater {
    pub(super) fn badge(&mut self, ui: &mut egui::Ui, enabled: bool) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(update) => {
                    self.ready = Some(update);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(update) = &self.ready {
            let button = egui::Button::new(
                egui::RichText::new("Update")
                    .strong()
                    .color(egui::Color32::WHITE),
            )
            .fill(egui::Color32::from_rgb(0, 109, 98))
            .corner_radius(10.0)
            .min_size(egui::vec2(72.0, 24.0));
            if ui
                .add_enabled(enabled, button)
                .on_hover_text(format!("Whyz {} is ready to install", update.version))
                .clicked()
            {
                self.confirming = true;
            }
            ui.add_space(12.0);
        }
    }
}

impl Workbench {
    pub fn check_for_updates(&mut self, ctx: &egui::Context, restart: Restart) {
        let Some(platform) = platform() else { return };
        let (tx, rx) = mpsc::channel();
        self.updater.pending = Some(rx);
        self.updater.restart = Some(restart);
        let ctx = ctx.clone();
        // Offline startup and unavailable releases leave the UI unchanged.
        let _ = std::thread::Builder::new()
            .name("whyz-update".into())
            .spawn(move || {
                let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
                if let Ok(Some(update)) = check(&current, platform)
                    && tx.send(update).is_ok()
                {
                    ctx.request_repaint();
                }
            });
    }

    pub(super) fn update_dialog(&mut self, ctx: &egui::Context) {
        if !self.updater.confirming {
            return;
        }
        let Some(update) = &self.updater.ready else {
            return;
        };
        let mut install = false;
        let modal = egui::Modal::new("install-update".into()).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(format!("Install Whyz {}?", update.version));
            ui.label("Whyz will install the update and restart. All running tasks will stop.");
            if self.project_path.is_none() {
                ui.label("Your temporary project will be lost. Save it before updating to keep your work.");
            }
            if let Some(error) = &self.updater.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Later").clicked() { ui.close(); }
                install = ui.button("Install and restart").clicked();
            });
        });
        if modal.should_close() {
            self.updater.confirming = false;
            self.updater.error = None;
        } else if install {
            match self.install_update(update) {
                Ok(()) => {
                    self.updater = Updater::default();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(error) => {
                    self.updater.error = Some(format!("Could not update Whyz. {error:#}"))
                }
            }
        }
    }

    fn install_update(&self, update: &Update) -> Result<()> {
        self.engine
            .project
            .lock()
            .unwrap()
            .save_workspace()
            .context("Save project")?;
        let exe = std::env::current_exe()?;
        let mut hash = Sha256::new();
        io::copy(&mut std::fs::File::open(&update.binary)?, &mut hash)?;
        ensure!(
            hash.finalize()[..] == update.checksum,
            "Staged update has changed"
        );
        self_replace::self_replace(&update.binary).context("Replace executable")?;
        self.updater
            .restart
            .as_ref()
            .context("Missing restart handler")?
            .send((exe, self.project_path.clone()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_newer_stable_releases_with_matching_assets() {
        let mut release = Release {
            tag_name: "v0.3.10".into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "whyz-0.3.10-linux-x86_64.zip".into(),
                digest: None,
                size: 42,
            }],
        };
        let current = Version::new(0, 3, 9);
        let target = "linux-x86_64";
        assert!(release.newer_asset(&current, target).is_some());
        assert!(release.newer_asset(&current, "windows-x86_64").is_none());
        assert!(
            release
                .newer_asset(&Version::new(0, 3, 10), target)
                .is_none()
        );
        assert!(
            release
                .newer_asset(&Version::new(0, 4, 0), target)
                .is_none()
        );
        release.prerelease = true;
        assert!(release.newer_asset(&current, target).is_none());
        release.prerelease = false;
        release.draft = true;
        assert!(release.newer_asset(&current, target).is_none());
    }

    #[test]
    fn only_verified_archives_are_staged() -> Result<()> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file(
            if cfg!(windows) { "whyz.exe" } else { "whyz" },
            zip::write::SimpleFileOptions::default(),
        )?;
        writer.write_all(b"test executable")?;
        let bytes = writer.finish()?.into_inner();
        let version = Version::new(1, 0, 0);
        let mut asset = Asset {
            name: String::new(),
            size: bytes.len() as u64,
            digest: None,
        };
        assert!(stage(version.clone(), &asset, bytes.clone()).is_err());
        asset.digest = Some(format!("sha256:{:x}", Sha256::digest(&bytes)));
        let update = stage(version.clone(), &asset, bytes.clone())?;
        assert_eq!(std::fs::read(&update.binary)?, b"test executable");
        let mut corrupted = bytes;
        corrupted[0] ^= 1;
        assert!(stage(version, &asset, corrupted).is_err());
        Ok(())
    }

    #[test]
    fn badge_opens_confirmation_and_later_keeps_download() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::layout_tests::test_workbench(dir.path());
        let ctx = egui::Context::default();
        let frame = |app: &mut Workbench, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(950.0, 650.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.title_bar(ctx);
                    app.update_dialog(ctx);
                },
            )
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
        };
        let click = |app: &mut Workbench, label: &str| {
            frame(app, vec![]);
            let pos = position(&frame(app, vec![]), label).unwrap();
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
        };
        assert!(position(&frame(&mut app, vec![]), "Update").is_none());
        let (tx, rx) = mpsc::channel();
        app.updater.pending = Some(rx);
        tx.send(Update {
            version: Version::new(1, 2, 3),
            binary: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
            checksum: [0; 32],
        })
        .unwrap();
        click(&mut app, "Update");
        assert!(app.updater.confirming);
        frame(&mut app, vec![]);
        assert!(position(&frame(&mut app, vec![]), "Install and restart").is_some());
        click(&mut app, "Later");
        assert!(!app.updater.confirming);
        assert!(position(&frame(&mut app, vec![]), "Update").is_some());
    }

    #[test]
    #[ignore = "downloads the latest GitHub release without installing it"]
    fn live_download() -> Result<()> {
        let update = check(&Version::new(0, 0, 0), platform().unwrap())?.unwrap();
        assert!(update.binary.metadata()?.len() > 0);
        Ok(())
    }
}
