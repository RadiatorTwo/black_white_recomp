//! Black & White's launcher (after recomp_kit's): installs the game from the player's own CD
//! image and the two patches it needs (1.20, the official one, then the unofficial 1.42 whose
//! runblack.exe has no SafeDisc), backs up the saves and starts the game. Its look is the
//! game's mood (theme.rs). It goes next to the game's program:
//!
//! ```text
//! cargo build --release                                  (the game: target/release/black_white_recomp)
//! cargo build --release --manifest-path launcher/Cargo.toml
//! ```
//!
//! Its files: `launcher.cfg` (the files chosen) and `backups/` next to it; the game is set up
//! in `game_files/BlackWhite` next to it (or in the current folder's `game_files`, if there is
//! one and none next to it: a development build).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod saves;
mod theme;

use black_white_recomp::{rtpatch, setup};
use eframe::egui::{self, ComboBox, RichText, vec2};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};

/// The game's folder below `game_files`.
const GAME_FOLDER: &str = "BlackWhite";
/// The game's program, without ".exe".
const PROGRAM: &str = "black_white_recomp";
/// The size of patch 1.42's runblack.exe: the only one that runs (the others have SafeDisc).
const PATCHED_EXE_SIZE: u64 = 8_663_040;
/// Where the patches are to be had (the Black & White community's site).
const LINK_120: &str = "https://www.bwgame.net/downloads/v1-2-patch.130/";
const LINK_142: &str = "https://www.bwgame.net/downloads/black-white-unofficial-patch-v1-42.1418/";

fn main() -> eframe::Result {
    // patch 1.20's RTPatch runs in a child process of this program
    rtpatch::child_if_asked();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Black & White - Launcher")
        .with_inner_size([820.0, 640.0])
        .with_min_inner_size([720.0, 600.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "bw-launcher",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}

/// The launcher's folder: its settings, its backups and the game's program.
fn home() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

/// The game folder the game is (or will be) set up in.
fn game_dir() -> PathBuf {
    let near = home().join("game_files");
    let root = if near.is_dir() || !Path::new("game_files").is_dir() { near } else { PathBuf::from("game_files") };
    let dir = root.join(GAME_FOLDER);
    std::path::absolute(&dir).unwrap_or(dir)
}

/// The game's program: next to the launcher, or in a `target/release` above it (development).
fn program() -> Option<PathBuf> {
    let name = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
    let home = home();
    std::iter::once(home.join(&name))
        .chain(home.ancestors().map(|a| a.join("target").join("release").join(&name)))
        .find(|p| p.is_file())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Installed {
    No,
    /// runblack.exe is there, but not patch 1.42's: it cannot run
    Unpatched,
    Yes,
}

fn installed(dir: &Path) -> Installed {
    match std::fs::metadata(dir.join("runblack.exe")) {
        Ok(m) if m.len() == PATCHED_EXE_SIZE => Installed::Yes,
        Ok(_) => Installed::Unpatched,
        Err(_) => Installed::No,
    }
}

/// The folders searched for the CD image and the patches: next to the launcher (and above it,
/// for a development build) and the current one.
fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = home().ancestors().take(4).map(Path::to_path_buf).collect();
    if let Ok(cwd) = std::env::current_dir() {
        v.insert(0, cwd);
    }
    v
}

/// The first entry of the search folders whose lower-case name passes `test`.
fn find(test: impl Fn(&str, &Path) -> bool) -> Option<PathBuf> {
    for dir in search_dirs() {
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<PathBuf> = list.flatten().map(|e| e.path()).collect();
        names.sort();
        if let Some(p) = names.into_iter().find(|p| p.file_name().is_some_and(|n| test(&n.to_string_lossy().to_lowercase(), p))) {
            return Some(p);
        }
    }
    None
}

fn found_image() -> Option<PathBuf> {
    let main_disc = |n: &str| n.contains("black") && !n.contains("insel") && !n.contains("isle") && !n.contains("patch");
    find(|n, _| main_disc(n) && n.ends_with(".cue"))
        .or_else(|| find(|n, _| main_disc(n) && [".bin", ".iso", ".img"].iter().any(|e| n.ends_with(e))))
}

fn found_patch(version: &[&str]) -> Option<PathBuf> {
    find(|n, _| n.ends_with(".exe") && n.contains("patch") && version.iter().any(|v| n.contains(v)))
}

fn found_patch142() -> Option<PathBuf> {
    found_patch(&["1_42", "1.42", "142"])
        .or_else(|| find(|n, p| (n.contains("1.42") || n.contains("142")) && p.join("runblack.exe").is_file()))
}

/// The data file of a CD image: a .cue's (first) FILE, any other image itself.
fn disc_file(image: &Path) -> Result<PathBuf, String> {
    if !image.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
        return Ok(image.to_path_buf());
    }
    let text = std::fs::read_to_string(image).map_err(|e| format!("{}: {e}", image.display()))?;
    let name = text
        .lines()
        .find_map(|l| {
            let rest = l.trim().strip_prefix("FILE ")?;
            Some(match rest.strip_prefix('"') {
                Some(q) => q.split('"').next()?.to_string(),
                None => rest.split_whitespace().next()?.to_string(),
            })
        })
        .ok_or_else(|| format!("{}: keine FILE-Zeile", image.display()))?;
    Ok(image.parent().unwrap_or(Path::new(".")).join(name))
}

fn open(target: &str) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program).arg(target).spawn().map(drop)
}

/// What the task on its own thread reports.
enum Msg {
    Progress(String),
    Done(String),
    Failed(String),
    Launched,
}

struct App {
    tab: usize,
    settings: saves::Settings,
    dir: PathBuf,
    state: Installed,
    backups: Vec<String>,
    backup: usize,
    status: String,
    error: bool,
    busy: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    /// the restore waiting for the player's yes
    ask_restore: bool,
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let (tx, rx) = channel();
        let dir = game_dir();
        let mut settings = saves::Settings::load(&home());
        let fill = |s: &mut String, f: fn() -> Option<PathBuf>| {
            if s.is_empty()
                && let Some(p) = f()
            {
                *s = p.display().to_string();
            }
        };
        fill(&mut settings.image, found_image);
        fill(&mut settings.patch120, || found_patch(&["1_20", "1.20", "120"]));
        fill(&mut settings.patch142, found_patch142);
        let state = installed(&dir);
        let status = match state {
            Installed::Yes => "Bereit.".into(),
            Installed::Unpatched => "Das Spiel ist ohne Patch 1.42 installiert: bitte neu installieren.".into(),
            Installed::No => "Wähle das CD-Image und die beiden Patches, dann Installieren oder Spielen.".into(),
        };
        let mut app = App {
            tab: 0,
            settings,
            dir,
            state,
            backups: Vec::new(),
            backup: 0,
            status,
            error: state == Installed::Unpatched,
            busy: false,
            tx,
            rx,
            ctx: ctx.clone(),
            ask_restore: false,
        };
        app.refresh_backups();
        app
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    fn refresh_backups(&mut self) {
        self.backups = saves::list(&home().join(saves::BACKUP_DIR));
        self.backup = self.backup.min(self.backups.len().saturating_sub(1));
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&home()) {
            self.say(format!("Die Einstellungen des Launchers lassen sich nicht speichern: {e}"), true);
        }
    }

    /// What is missing for an installation; None when everything is chosen.
    fn missing(&self) -> Option<&'static str> {
        let s = &self.settings;
        if !Path::new(s.image.trim()).is_file() {
            Some("Wähle zuerst ein Image deiner Black & White-CD.")
        } else if !Path::new(s.patch120.trim()).is_file() {
            Some("Patch 1.20 fehlt (black_white_patch_v1_20.exe).")
        } else if !Path::new(s.patch142.trim()).exists() {
            Some("Patch 1.42 fehlt (black_white_patch_v1_42.exe oder der Ordner seiner Dateien).")
        } else {
            None
        }
    }

    /// Set the game up (when `install`, or when it is not), on a thread of its own; then start
    /// it with `play`.
    fn run(&mut self, install: bool, play: bool) {
        self.save_settings();
        let install = install || self.state != Installed::Yes;
        if install && let Some(m) = self.missing() {
            self.say(m, true);
            return;
        }
        let program = program();
        if play && program.is_none() {
            self.say(format!("Das Programm des Spiels fehlt: {PROGRAM}{} neben dem Launcher.", std::env::consts::EXE_SUFFIX), true);
            return;
        }
        self.busy = true;
        self.say(if install { "Installiere das Spiel..." } else { "Starte das Spiel..." }, false);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let s = self.settings.clone();
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            let send = |m: Msg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            let result = (|| {
                if install {
                    let step = |stage: &str| {
                        let (tx, ctx) = (tx.clone(), ctx.clone());
                        let stage = stage.to_string();
                        let mut count = 0;
                        move |_: &Path| {
                            count += 1;
                            if count % 25 == 0 {
                                let _ = tx.send(Msg::Progress(format!("{stage}: {count} Dateien")));
                                ctx.request_repaint();
                            }
                        }
                    };
                    let disc = disc_file(Path::new(s.image.trim()))?;
                    send(Msg::Progress("CD-Image: Dateien entpacken...".into()));
                    let r = setup::install(&disc, &dir, step("CD-Image"))?;
                    send(Msg::Progress(format!("CD-Image: {} Dateien. Patch 1.20 wird angewendet...", r.files)));
                    setup::patch_120(Path::new(s.patch120.trim()), &dir, |_: &Path| {})?;
                    send(Msg::Progress("Patch 1.42 wird angewendet...".into()));
                    let p142 = PathBuf::from(s.patch142.trim());
                    let mut progress = |_: &Path| {};
                    if p142.is_dir() {
                        setup::overlay(&p142, &dir, &mut progress)?;
                    } else {
                        setup::patch_nsis(&p142, &dir, &mut progress)?;
                    }
                    if installed(&dir) != Installed::Yes {
                        return Err("Nach Patch 1.42 ist runblack.exe nicht die erwartete Version (8.663.040 Bytes).".to_string());
                    }
                }
                if let Some(program) = program.filter(|_| play) {
                    Command::new(&program).arg(&dir).spawn().map_err(|e| format!("{} lässt sich nicht starten: {e}", program.display()))?;
                    send(Msg::Launched);
                } else {
                    send(Msg::Done("Das Spiel ist installiert.".into()));
                }
                Ok(())
            })();
            if let Err(e) = result {
                send(Msg::Failed(e));
            }
        });
    }

    fn messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Progress(t) => self.say(t, false),
                Msg::Done(t) => {
                    self.busy = false;
                    self.state = installed(&self.dir);
                    self.say(t, false);
                }
                Msg::Failed(t) => {
                    self.busy = false;
                    self.state = installed(&self.dir);
                    self.say(t, true);
                }
                Msg::Launched => {
                    // the game runs on its own: the launcher's work is done
                    self.busy = false;
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// One file to choose: its name, the path, Browse (and Folder), whether it is there.
    fn file_row(ui: &mut egui::Ui, label: &str, value: &mut String, filter: (&str, &[&str]), folder: bool) {
        ui.horizontal(|ui| {
            let ok = Path::new(value.trim()).exists() && !value.trim().is_empty();
            let (rect, _) = ui.allocate_exact_size(vec2(118.0, 28.0), egui::Sense::hover());
            ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, label, theme::display(14.0), theme::PARCHMENT);
            let buttons = if folder { 228.0 } else { 120.0 };
            ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width() - buttons).hint_text("Nicht gewählt"));
            theme::mark(ui, ok).on_hover_text(if ok { "Gefunden" } else { "Fehlt" });
            if theme::button(ui, "Wählen").clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter(filter.0, filter.1).pick_file()
            {
                *value = p.display().to_string();
            }
            if folder
                && theme::button(ui, "Ordner").clicked()
                && let Some(p) = rfd::FileDialog::new().pick_folder()
            {
                *value = p.display().to_string();
            }
        });
    }

    fn game_tab(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Installation");
        let (text, colour) = match self.state {
            Installed::Yes => (format!("Installiert in {}", self.dir.display()), theme::GOOD),
            Installed::Unpatched => (format!("In {} ohne Patch 1.42: neu installieren.", self.dir.display()), theme::ERROR),
            Installed::No => (format!("Noch nicht installiert. Ziel: {}", self.dir.display()), theme::DIM),
        };
        ui.label(RichText::new(text).color(colour).size(13.5));
        ui.add_space(4.0);
        theme::note(ui, "Das Image deiner eigenen Black & White-CD (.cue mit seiner .bin, oder .bin / .iso). Es wird nie verändert.");
        Self::file_row(ui, "CD-Image", &mut self.settings.image, ("CD-Image", &["cue", "bin", "iso", "img"]), false);
        ui.add_space(6.0);
        theme::note(ui, "Die Patches sind frei erhältlich. Zuerst der offizielle 1.20, dann der inoffizielle 1.42 (Handsome Matt): nur dessen runblack.exe läuft ohne SafeDisc. 1.30 wird nicht gebraucht.");
        Self::file_row(ui, "Patch 1.20", &mut self.settings.patch120, ("Patch 1.20", &["exe"]), false);
        Self::file_row(ui, "Patch 1.42", &mut self.settings.patch142, ("Patch 1.42", &["exe"]), true);
        let mut link_error = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Bezugsquellen:").color(theme::DIM).size(13.5));
            for (text, url) in [("Patch 1.20 (bwgame.net)", LINK_120), ("Patch 1.42 (bwgame.net)", LINK_142)] {
                if theme::link(ui, text).on_hover_text(url).clicked()
                    && let Err(e) = open(url)
                {
                    link_error = Some(format!("{url} lässt sich nicht öffnen: {e}"));
                }
            }
        });
        if let Some(e) = link_error {
            self.say(e, true);
        }
        ui.add_space(8.0);
        let mut install = false;
        let mut folder = false;
        ui.horizontal(|ui| {
            let text = if self.state == Installed::No { "Installieren" } else { "Neu installieren" };
            install = theme::button(ui, text).clicked();
            folder = theme::button(ui, "Spielordner öffnen").clicked();
        });
        if self.state != Installed::No {
            theme::note(ui, "Neu installieren schreibt die Dateien des Spiels neu; Profile und Spielstände bleiben.");
        }
        if folder {
            let dir = if self.dir.is_dir() { self.dir.clone() } else { self.dir.parent().map(Path::to_path_buf).unwrap_or_default() };
            if let Err(e) = open(&dir.display().to_string()) {
                self.say(format!("{} lässt sich nicht öffnen: {e}", dir.display()), true);
            }
        }
        if install {
            self.run(true, false);
        }
    }

    fn saves_tab(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Sicherungen");
        theme::note(
            ui,
            &format!(
                "Profile, Spielstände, Kreaturen und Einstellungen, abgelegt in „{}“ neben dem Launcher. Schließe vorher das Spiel.",
                saves::BACKUP_DIR
            ),
        );
        if self.state == Installed::No {
            theme::note(ui, "Das Spiel ist noch nicht installiert.");
            return;
        }
        ui.add_space(4.0);
        if theme::button(ui, "Jetzt sichern").clicked() {
            match saves::backup(&self.dir, &home().join(saves::BACKUP_DIR), &saves::SAVES) {
                Ok(p) => self.say(format!("Gesichert: {}", p.file_name().unwrap_or_default().to_string_lossy()), false),
                Err(e) => self.say(format!("Sichern fehlgeschlagen: {e}"), true),
            }
            self.refresh_backups();
            self.backup = 0;
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let shown = self.backups.get(self.backup).map(|n| describe(n)).unwrap_or_else(|| "Noch keine Sicherungen".into());
            ComboBox::from_id_salt("backups").selected_text(shown).width(300.0).show_ui(ui, |ui| {
                for (i, name) in self.backups.iter().enumerate() {
                    ui.selectable_value(&mut self.backup, i, describe(name));
                }
            });
            ui.add_enabled_ui(!self.backups.is_empty(), |ui| {
                if theme::button(ui, "Wiederherstellen").clicked() {
                    self.ask_restore = true;
                }
            });
        });
    }

    fn restore(&mut self) {
        let Some(name) = self.backups.get(self.backup).cloned() else { return };
        match saves::restore(&home().join(saves::BACKUP_DIR), &name, &self.dir, &saves::SAVES) {
            Ok(n) => self.say(format!("{n} Einträge wiederhergestellt (die ersetzten wurden vorher gesichert)."), false),
            Err(e) => self.say(format!("Wiederherstellen fehlgeschlagen: {e}"), true),
        }
        self.refresh_backups();
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if !self.ask_restore {
            return;
        }
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("restore")).frame(theme::dialog_frame()).show(ctx, |ui| {
            ui.set_width(420.0);
            theme::dialog_title(ui, "Bitte bestätigen");
            ui.add_space(8.0);
            ui.label("Schließe vorher das Spiel. Diese Sicherung wiederherstellen? Was sie ersetzt, wird vorher gesichert.");
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::big_button(ui, "Ja", vec2(100.0, 34.0), true).clicked() {
                    answer = Some(true);
                }
                if theme::big_button(ui, "Nein", vec2(100.0, 34.0), false).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = Some(false);
        }
        if let Some(yes) = answer {
            self.ask_restore = false;
            if yes {
                self.restore();
            }
        }
    }
}

/// A backup's name as the player reads it: its date and time (UTC).
fn describe(name: &str) -> String {
    let secs: u64 = name.trim_start_matches("backup-").split('-').next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}.{m:02}.{y} {:02}:{:02} UTC", rest / 3600, rest / 60 % 60)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.messages();
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.busy {
                // installing: closing waits for it
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.say("Bitte warten, bis das fertig ist.", false);
            } else {
                self.save_settings();
            }
        }
        let full = ui.max_rect();
        theme::background(ui.painter(), full);
        let inner = full.shrink2(vec2(22.0, 14.0));
        let titles = ["Spiel", "Spielstände"];
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.add_enabled_ui(!self.busy, |ui| {
                theme::header(ui, env!("CARGO_PKG_VERSION"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (i, t) in titles.iter().enumerate() {
                        if theme::tab(ui, t, vec2(150.0, 32.0), self.tab == i).clicked() {
                            self.tab = i;
                        }
                    }
                });
                ui.add_space(8.0);
                let rect = egui::Rect::from_min_max(ui.cursor().min, egui::pos2(inner.right(), inner.bottom() - 58.0));
                theme::panel(ui.painter(), rect);
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(22.0, 16.0))), |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.tab {
                        0 => self.game_tab(ui),
                        _ => self.saves_tab(ui),
                    });
                });
            });
            let bottom = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 44.0), inner.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(bottom), |ui| {
                ui.horizontal_centered(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    let colour = if self.error { theme::ERROR } else { theme::PARCHMENT };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!self.busy, |ui| {
                            if theme::big_button(ui, "Spielen", vec2(170.0, 42.0), true).clicked() {
                                self.run(false, true);
                            }
                        });
                        ui.add(egui::Label::new(RichText::new(&self.status).color(colour)).wrap());
                    });
                });
            });
        });
        self.dialogs(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cue_names_its_bin() {
        let dir = std::env::temp_dir().join(format!("bw-launcher-cue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cue = dir.join("Black & White (Germany).cue");
        std::fs::write(&cue, "FILE \"Black & White (Germany).bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n").unwrap();
        assert_eq!(disc_file(&cue).unwrap(), dir.join("Black & White (Germany).bin"));
        assert_eq!(disc_file(&dir.join("x.iso")).unwrap(), dir.join("x.iso"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn backups_are_named_by_their_date() {
        assert_eq!(describe("backup-0"), "01.01.1970 00:00 UTC");
        assert_eq!(describe("backup-1765640000-2"), "13.12.2025 15:33 UTC");
    }
}
