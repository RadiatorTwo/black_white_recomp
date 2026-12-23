//! Black & White's launcher (after recomp_kit's): installs the game from the player's own CD
//! image and the two patches it needs (1.20, the official one, then the unofficial 1.42 whose
//! runblack.exe has no SafeDisc), the add-on Creature Isle from its CD image and the unofficial
//! patch 1.24, backs up the saves and starts either game. Its look is the game's mood (theme.rs). It goes next to the game's program:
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

mod display;
mod saves;
mod theme;

use black_white_recomp::{game, rtpatch, setup, spawn};
use eframe::egui::{self, ComboBox, RichText, vec2};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

/// The game's folder below `game_files`.
const GAME_FOLDER: &str = "BlackWhite";
/// The game's program, without ".exe".
const PROGRAM: &str = "black_white_recomp";
/// The size of patch 1.42's runblack.exe: the only one that runs (the others have SafeDisc).
const PATCHED_EXE_SIZE: u64 = 8_663_040;
/// The size of patch 1.24's CreatureIsle.exe, the add-on's only one that runs.
const PATCHED_ISLE_SIZE: u64 = 9_165_824;
/// Where the patches are to be had (the Black & White community's site).
const LINK_120: &str = "https://www.bwgame.net/downloads/v1-2-patch.130/";
const LINK_142: &str = "https://www.bwgame.net/downloads/black-white-unofficial-patch-v1-42.1418/";
const LINK_124: &str = "https://www.bwgame.net/downloads/black-white-creature-isle-unofficial-patch-v1-24.1459/";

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
    state_of(&dir.join(game::EXE), PATCHED_EXE_SIZE)
}

/// The add-on, in its folder below the game's.
fn isle_installed(dir: &Path) -> Installed {
    state_of(&dir.join(game::ISLE_DIR).join(game::ISLE_EXE), PATCHED_ISLE_SIZE)
}

/// Whether the game was installed before the launcher copied the CD's music.
fn without_music(dir: &Path) -> bool {
    !dir.join("Audio").join("Music").join("align").is_dir()
}

fn state_of(exe: &Path, size: u64) -> Installed {
    match std::fs::metadata(exe) {
        Ok(m) if m.len() == size => Installed::Yes,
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

fn found_disc(test: impl Fn(&str) -> bool) -> Option<PathBuf> {
    find(|n, _| test(n) && n.ends_with(".cue")).or_else(|| find(|n, _| test(n) && [".bin", ".iso", ".img"].iter().any(|e| n.ends_with(e))))
}

fn is_isle(name: &str) -> bool {
    name.contains("insel") || name.contains("isle")
}

fn found_image() -> Option<PathBuf> {
    found_disc(|n| n.contains("black") && !is_isle(n) && !n.contains("patch"))
}

fn found_isle_image() -> Option<PathBuf> {
    found_disc(is_isle)
}

/// Patch 1.24 (BWCIFanPatchInstaller.exe).
fn found_patch124() -> Option<PathBuf> {
    find(|n, _| n.ends_with(".exe") && n.contains("patch") && (n.contains("bwci") || is_isle(n)))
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
        .ok_or_else(|| format!("{}: no FILE line", image.display()))?;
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
    spawn::start(Path::new(program), &[target.as_ref()])
}

/// What the launcher sets up or starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Game,
    Isle,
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
    isle: Installed,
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
        fill(&mut settings.isle_image, found_isle_image);
        fill(&mut settings.patch124, found_patch124);
        let state = installed(&dir);
        let status = match state {
            Installed::Yes => "Ready.".into(),
            Installed::Unpatched => "The game is installed without patch 1.42: please install it again.".into(),
            Installed::No => "Choose the CD image and the two patches, then Install or Play.".into(),
        };
        let mut app = App {
            tab: 0,
            settings,
            isle: isle_installed(&dir),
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
            self.say(format!("Cannot save the launcher's settings: {e}"), true);
        }
    }

    /// What is missing for an installation; None when everything is chosen.
    fn missing(&self, part: Part) -> Option<&'static str> {
        let s = &self.settings;
        if part == Part::Isle {
            return if self.state != Installed::Yes {
                Some("Install Black & White first: Creature Isle needs it.")
            } else if !Path::new(s.isle_image.trim()).is_file() {
                Some("Choose an image of your Creature Isle CD first.")
            } else if !Path::new(s.patch124.trim()).is_file() {
                Some("Patch 1.24 is missing (BWCIFanPatchInstaller.exe).")
            } else {
                None
            };
        }
        if !Path::new(s.image.trim()).is_file() {
            Some("Choose an image of your Black & White CD first.")
        } else if !Path::new(s.patch120.trim()).is_file() {
            Some("Patch 1.20 is missing (black_white_patch_v1_20.exe).")
        } else if !Path::new(s.patch142.trim()).exists() {
            Some("Patch 1.42 is missing (black_white_patch_v1_42.exe or the folder of its files).")
        } else {
            None
        }
    }

    /// Set the game or the add-on up (when `install`, or when it is not), on a thread of its
    /// own; then start it with `play`.
    fn run(&mut self, part: Part, install: bool, play: bool) {
        self.save_settings();
        let (state, name) = match part {
            Part::Game => (self.state, "the game"),
            Part::Isle => (self.isle, "Creature Isle"),
        };
        let install = install || state != Installed::Yes;
        if install && let Some(m) = self.missing(part) {
            self.say(m, true);
            return;
        }
        let program = program();
        if play && program.is_none() {
            self.say(format!("The game's program is missing: {PROGRAM}{} next to the launcher.", std::env::consts::EXE_SUFFIX), true);
            return;
        }
        self.busy = true;
        self.say(if install { format!("Installing {name}...") } else { format!("Starting {name}...") }, false);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let s = self.settings.clone();
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            let send = |m: Msg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            let result = (|| {
                let step = |stage: &str| {
                    let (tx, ctx) = (tx.clone(), ctx.clone());
                    let stage = stage.to_string();
                    let mut count = 0;
                    move |_: &Path| {
                        count += 1;
                        if count % 25 == 0 {
                            let _ = tx.send(Msg::Progress(format!("{stage}: {count} files")));
                            ctx.request_repaint();
                        }
                    }
                };
                if install && part == Part::Isle {
                    let disc = disc_file(Path::new(s.isle_image.trim()))?;
                    send(Msg::Progress("Creature Isle: unpacking files...".into()));
                    setup::install_isle(&disc, Path::new(s.patch124.trim()), &dir, &mut step("Creature Isle"))?;
                    if isle_installed(&dir) != Installed::Yes {
                        return Err("After patch 1.24, CreatureIsle.exe is not the expected version (9,165,824 bytes).".to_string());
                    }
                } else if install {
                    let disc = disc_file(Path::new(s.image.trim()))?;
                    send(Msg::Progress("CD image: unpacking files...".into()));
                    let r = setup::install(&disc, &dir, step("CD image"))?;
                    send(Msg::Progress(format!("CD image: {} files. Applying patch 1.20...", r.files)));
                    setup::patch_120(Path::new(s.patch120.trim()), &dir, |_: &Path| {})?;
                    send(Msg::Progress("Applying patch 1.42...".into()));
                    let p142 = PathBuf::from(s.patch142.trim());
                    let mut progress = |_: &Path| {};
                    if p142.is_dir() {
                        setup::overlay(&p142, &dir, &mut progress)?;
                    } else {
                        setup::patch_nsis(&p142, &dir, &mut progress)?;
                    }
                    if installed(&dir) != Installed::Yes {
                        return Err("After patch 1.42, runblack.exe is not the expected version (8,663,040 bytes).".to_string());
                    }
                }
                if let Some(program) = program.filter(|_| play) {
                    let mut args = vec![dir.as_os_str()];
                    if part == Part::Isle {
                        args.insert(0, "--creature-isle".as_ref());
                    }
                    // without our handles: the game would keep the OpenGL driver's until its end
                    spawn::start(&program, &args).map_err(|e| format!("Cannot start {}: {e}", program.display()))?;
                    send(Msg::Launched);
                } else {
                    send(Msg::Done(if part == Part::Isle { "Creature Isle is installed." } else { "The game is installed." }.into()));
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
                    self.isle = isle_installed(&self.dir);
                    self.say(t, false);
                }
                Msg::Failed(t) => {
                    self.busy = false;
                    self.state = installed(&self.dir);
                    self.isle = isle_installed(&self.dir);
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
            ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width() - buttons).hint_text("Not chosen"));
            theme::mark(ui, ok).on_hover_text(if ok { "Found" } else { "Missing" });
            if theme::button(ui, "Browse").clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter(filter.0, filter.1).pick_file()
            {
                *value = p.display().to_string();
            }
            if folder
                && theme::button(ui, "Folder").clicked()
                && let Some(p) = rfd::FileDialog::new().pick_folder()
            {
                *value = p.display().to_string();
            }
        });
    }

    fn game_tab(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Installation");
        let (text, colour) = match self.state {
            Installed::Yes => (format!("Installed in {}", self.dir.display()), theme::GOOD),
            Installed::Unpatched => (format!("In {} without patch 1.42: install it again.", self.dir.display()), theme::ERROR),
            Installed::No => (format!("Not installed yet. Target: {}", self.dir.display()), theme::DIM),
        };
        ui.label(RichText::new(text).color(colour).size(13.5));
        ui.add_space(4.0);
        theme::note(ui, "An image of your own Black & White CD (.cue with its .bin, or .bin / .iso). It is never changed.");
        Self::file_row(ui, "CD image", &mut self.settings.image, ("CD image", &["cue", "bin", "iso", "img"]), false);
        ui.add_space(6.0);
        theme::note(ui, "The patches are free to download. First the official 1.20, then the unofficial 1.42 (Handsome Matt): only its runblack.exe runs without SafeDisc. 1.30 is not needed.");
        Self::file_row(ui, "Patch 1.20", &mut self.settings.patch120, ("Patch 1.20", &["exe"]), false);
        Self::file_row(ui, "Patch 1.42", &mut self.settings.patch142, ("Patch 1.42", &["exe"]), true);
        let mut link_error = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Downloads:").color(theme::DIM).size(13.5));
            for (text, url) in [("Patch 1.20 (bwgame.net)", LINK_120), ("Patch 1.42 (bwgame.net)", LINK_142)] {
                if theme::link(ui, text).on_hover_text(url).clicked()
                    && let Err(e) = open(url)
                {
                    link_error = Some(format!("Cannot open {url}: {e}"));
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
            let text = if self.state == Installed::No { "Install" } else { "Install again" };
            install = theme::button(ui, text).clicked();
            folder = theme::button(ui, "Open game folder").clicked();
        });
        if self.state != Installed::No {
            theme::note(ui, "Installing again rewrites the game's files; profiles and saved games stay.");
        }
        if self.state == Installed::Yes && without_music(&self.dir) {
            ui.label(RichText::new("The world's music is missing (older versions of this launcher left it on the CD): install again.").color(theme::ERROR).size(13.5));
        }
        if folder {
            let dir = if self.dir.is_dir() { self.dir.clone() } else { self.dir.parent().map(Path::to_path_buf).unwrap_or_default() };
            if let Err(e) = open(&dir.display().to_string()) {
                self.say(format!("Cannot open {}: {e}", dir.display()), true);
            }
        }
        if install {
            self.run(Part::Game, true, false);
        }
    }

    /// The add-on: its state, its two files.
    fn isle_tab(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Creature Isle (add-on)");
        let (text, colour) = match self.isle {
            Installed::Yes => ("Installed.".to_string(), theme::GOOD),
            Installed::Unpatched => ("Installed without patch 1.24: install it again.".to_string(), theme::ERROR),
            Installed::No => ("Not installed. It needs Black & White installed.".to_string(), theme::DIM),
        };
        ui.label(RichText::new(text).color(colour).size(13.5));
        ui.add_space(4.0);
        theme::note(ui, "An image of your own Creature Isle CD and the unofficial patch 1.24, whose CreatureIsle.exe runs without SafeDisc. The game's patches are not for the add-on.");
        Self::file_row(ui, "CD image", &mut self.settings.isle_image, ("CD image", &["cue", "bin", "iso", "img"]), false);
        Self::file_row(ui, "Patch 1.24", &mut self.settings.patch124, ("Patch 1.24", &["exe"]), false);
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Download:").color(theme::DIM).size(13.5));
            if theme::link(ui, "Patch 1.24 (bwgame.net)").on_hover_text(LINK_124).clicked()
                && let Err(e) = open(LINK_124)
            {
                self.say(format!("Cannot open {LINK_124}: {e}"), true);
            }
        });
        ui.add_space(8.0);
        ui.add_enabled_ui(self.state == Installed::Yes, |ui| {
            clicked = theme::button(ui, if self.isle == Installed::No { "Install" } else { "Install again" }).clicked();
        });
        if clicked {
            self.run(Part::Isle, true, false);
        }
    }

    /// The game's display settings (as in its F10 menu), saved in its registry file at once.
    fn display_tab(&mut self, ui: &mut egui::Ui) {
        use black_white_recomp::platform::{display as game, options};
        theme::section(ui, "Display");
        theme::note(ui, "The same settings as in the game's F10 menu. Resolution and colour depth are the game's own screen.");
        if self.state != Installed::Yes {
            theme::note(ui, "The game is not installed yet.");
            return;
        }
        ui.add_space(4.0);
        let dir = self.dir.clone();
        let monitor = ui.ctx().input(|i| i.viewport().monitor_size.map(|s| s * i.pixels_per_point));
        let screen = monitor.map_or((u32::MAX, u32::MAX), |s| (s.x.round() as u32, s.y.round() as u32));
        let packed = display::get(&dir, "RenderSize").unwrap_or(0);
        let chosen = Some((packed >> 16, packed & 0xffff)).filter(|&(w, h)| w >= 320 && h >= 200);
        let sizes = options::sizes_for(screen, chosen);
        let size_text = |z: &Option<(u32, u32)>| z.map_or("Auto (the window's size)".to_string(), |(w, h)| format!("{w}x{h}"));
        let mut size = chosen;
        let mut full = display::get(&dir, "Fullscreen").unwrap_or(0) != 0;
        let mut depth = if display::get(&dir, "ColourDepth") == Some(16) { 16 } else { 32 };
        let mut msaa = display::get(&dir, "Antialiasing").unwrap_or(0);
        let row = |ui: &mut egui::Ui, label: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(118.0, 28.0), egui::Sense::hover());
                ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, label, theme::display(14.0), theme::PARCHMENT);
                add(ui);
            });
        };
        row(ui, "Fullscreen", &mut |ui| {
            ui.checkbox(&mut full, "Borderless over the whole display");
        });
        row(ui, "Resolution", &mut |ui| {
            ComboBox::from_id_salt("resolution").selected_text(size_text(&size)).width(220.0).show_ui(ui, |ui| {
                for z in &sizes {
                    ui.selectable_value(&mut size, *z, size_text(z));
                }
            });
        });
        row(ui, "Colour depth", &mut |ui| {
            ComboBox::from_id_salt("depth").selected_text(format!("{depth} bit")).width(220.0).show_ui(ui, |ui| {
                for d in game::DEPTHS {
                    ui.selectable_value(&mut depth, d, format!("{d} bit"));
                }
            });
        });
        row(ui, "Anti-aliasing", &mut |ui| {
            let text = |n: u32| if n == 0 { "Off".to_string() } else { format!("{n}x") };
            ComboBox::from_id_salt("msaa").selected_text(text(msaa)).width(220.0).show_ui(ui, |ui| {
                for n in game::MSAA_CHOICES {
                    ui.selectable_value(&mut msaa, n, text(n));
                }
            });
        });
        let old_leaves = display::get(&dir, "SmoothLeaves").unwrap_or(1).min(1);
        let mut leaves = old_leaves == 1;
        row(ui, "Smooth leaves", &mut |ui| {
            ui.checkbox(&mut leaves, "Anti-aliasing for leaves and fences too");
        });
        let mut filter = display::get(&dir, "TextureFilter").unwrap_or(16);
        row(ui, "Textures", &mut |ui| {
            ComboBox::from_id_salt("texfilter").selected_text(game::texture_filter_name(filter)).width(220.0).show_ui(ui, |ui| {
                for n in game::TEXTURE_FILTERS {
                    ui.selectable_value(&mut filter, n, game::texture_filter_name(n));
                }
            });
        });
        use black_white_recomp::platform::frame_limit as limit;
        let mut vsync = display::get(&dir, "VSync").unwrap_or(1).min(1) == 1;
        row(ui, "VSync", &mut |ui| {
            ui.checkbox(&mut vsync, "Pictures change at the display's refresh (no tearing)");
        });
        let old_max = display::get(&dir, "MaxFps").filter(|v| limit::CHOICES.contains(v)).unwrap_or(limit::DISPLAY);
        let mut max = old_max;
        row(ui, "Max FPS", &mut |ui| {
            ComboBox::from_id_salt("maxfps").selected_text(limit::max_fps_name(max)).width(220.0).show_ui(ui, |ui| {
                for n in limit::CHOICES {
                    ui.selectable_value(&mut max, n, limit::max_fps_name(n));
                }
            });
        });
        let mut fps = display::get(&dir, "ShowFps").unwrap_or(0).min(1) == 1;
        row(ui, "Show FPS", &mut |ui| {
            ui.checkbox(&mut fps, "Frames a second in the corner (F12 in the game)");
        });
        let changes = [
            ("VSync", vsync as u32, display::get(&dir, "VSync").unwrap_or(1).min(1)),
            ("MaxFps", max, old_max),
            ("ShowFps", fps as u32, display::get(&dir, "ShowFps").unwrap_or(0).min(1)),
            ("TextureFilter", filter, display::get(&dir, "TextureFilter").unwrap_or(16)),
            ("RenderSize", size.map_or(0, |(w, h)| w << 16 | h), packed),
            ("Fullscreen", full as u32, display::get(&dir, "Fullscreen").unwrap_or(0).min(1)),
            ("ColourDepth", depth, if display::get(&dir, "ColourDepth") == Some(16) { 16 } else { 32 }),
            ("SmoothLeaves", leaves as u32, old_leaves),
            ("Antialiasing", msaa, display::get(&dir, "Antialiasing").unwrap_or(0)),
        ];
        for (name, new, old) in changes {
            if new != old
                && let Err(e) = display::set(&dir, name, new)
            {
                self.say(format!("Cannot save the setting {name}: {e}"), true);
            }
        }
    }

    fn saves_tab(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Backups");
        theme::note(
            ui,
            &format!(
                "Profiles, saved games, creatures and settings, kept in \"{}\" next to the launcher. Close the game first.",
                saves::BACKUP_DIR
            ),
        );
        if self.state == Installed::No {
            theme::note(ui, "The game is not installed yet.");
            return;
        }
        ui.add_space(4.0);
        if theme::button(ui, "Back up now").clicked() {
            match saves::backup(&self.dir, &home().join(saves::BACKUP_DIR), &saves::SAVES) {
                Ok(p) => self.say(format!("Backup made: {}", p.file_name().unwrap_or_default().to_string_lossy()), false),
                Err(e) => self.say(format!("Backup failed: {e}"), true),
            }
            self.refresh_backups();
            self.backup = 0;
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let shown = self.backups.get(self.backup).map(|n| describe(n)).unwrap_or_else(|| "No backups yet".into());
            ComboBox::from_id_salt("backups").selected_text(shown).width(300.0).show_ui(ui, |ui| {
                for (i, name) in self.backups.iter().enumerate() {
                    ui.selectable_value(&mut self.backup, i, describe(name));
                }
            });
            ui.add_enabled_ui(!self.backups.is_empty(), |ui| {
                if theme::button(ui, "Restore").clicked() {
                    self.ask_restore = true;
                }
            });
        });
    }

    fn restore(&mut self) {
        let Some(name) = self.backups.get(self.backup).cloned() else { return };
        match saves::restore(&home().join(saves::BACKUP_DIR), &name, &self.dir, &saves::SAVES) {
            Ok(n) => self.say(format!("Restored {n} entries (the ones replaced were backed up first)."), false),
            Err(e) => self.say(format!("Restore failed: {e}"), true),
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
            theme::dialog_title(ui, "Please confirm");
            ui.add_space(8.0);
            ui.label("Close the game first. Restore this backup? What it replaces is backed up before.");
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::big_button(ui, "Yes", vec2(100.0, 34.0), true).clicked() {
                    answer = Some(true);
                }
                if theme::big_button(ui, "No", vec2(100.0, 34.0), false).clicked() {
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
    format!("{y}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest / 60 % 60)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.messages();
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.busy {
                // installing: closing waits for it
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.say("Please wait until this is done.", false);
            } else {
                self.save_settings();
            }
        }
        let full = ui.max_rect();
        theme::background(ui.painter(), full);
        let inner = full.shrink2(vec2(22.0, 14.0));
        let titles = ["Game", "Creature Isle", "Display", "Saves"];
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
                        1 => self.isle_tab(ui),
                        2 => self.display_tab(ui),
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
                            if theme::big_button(ui, "Play", vec2(170.0, 42.0), true).clicked() {
                                self.run(Part::Game, false, true);
                            }
                            if self.isle == Installed::Yes && theme::big_button(ui, "Creature Isle", vec2(190.0, 42.0), true).clicked() {
                                self.run(Part::Isle, false, true);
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
        assert_eq!(describe("backup-0"), "1970-01-01 00:00 UTC");
        assert_eq!(describe("backup-1765640000-2"), "2025-12-13 15:33 UTC");
    }
}
