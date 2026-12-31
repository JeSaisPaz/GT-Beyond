//! The launcher's Options page: `settings.json` and `controls.ini`, which the game's own
//! Options screen writes too, and the data folder.

use std::fs;
use std::path::{Path, PathBuf};

use gtcore::CoreError;
use gtcore::art::Lang;
use gtcore::controls::{BUTTONS, Bindings, is_fixed, read_controls, write_controls};
use gtcore::job::Job;
use gtcore::settings::{CarLighting, RendererMode, ScreenMode, Settings, TrackDetail};
use launcher::disc_images;
use launcher::audio;
use launcher::cards;
use launcher::data_move;
use launcher::intro;
use launcher::paths;
use launcher::setup::DiskSpace;
use launcher::state::LauncherState;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use super::cars::Cars;
use super::play::Playing;
use super::setup::{Jobs, Launcher, data_dir, emit_progress};
use super::shell::Shell;

const E_OPEN: &str = "E_OPEN";
const E_MOVE_FORCED: &str = "E_MOVE_FORCED";

#[derive(Serialize)]
pub struct Source {
    name: String,
    /// A menu key: it stays where it is.
    fixed: bool,
}

#[derive(Serialize)]
pub struct Binding {
    button: &'static str,
    keys: Vec<Source>,
    pads: Vec<Source>,
}

#[derive(Serialize)]
pub struct Options {
    /// Enhanced draws on the graphics card; Original as the PSP did.
    enhanced: bool,
    /// Height of the picture on screen, 0 for the monitor's.
    resolution: u32,
    screen_mode: ScreenMode,
    anisotropy: u8,
    fps: u16,
    upscale_textures: u8,
    clear_air: bool,
    antialiasing: u8,
    colour_grade: u8,
    bloom: u8,
    vignette: u8,
    track_detail: TrackDetail,
    car_lighting: CarLighting,
    /// Part of the name of the card to draw on, "" for the fastest.
    graphics_card: String,
    hd_art: bool,
    hd_textures: String,
    /// Our own sharper track textures (Task 7's setting).
    hd_tracks: bool,
    /// The player's own intro film; empty for the disc's.
    intro_file: String,
    pad_deadzone: u8,
    steer_sensitivity: u16,
    pedal_full_at: u8,
    mouse_menu: bool,
    language: Lang,
    controls: Vec<Binding>,
    /// Why `controls.ini` cannot be read; it stays until the player resets it.
    controls_problem: Option<String>,
    data: String,
    disc: String,
    saves: String,
    converted: String,
    /// Megabytes the converted files take.
    converted_mb: u64,
    /// The mod server, "" for none.
    server: String,
    /// The launcher's own sound, in per cent.
    music_volume: u8,
    menu_volume: u8,
    /// The data folder is not forced by `GT_BEYOND_HOME`.
    movable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "setting", content = "value", rename_all = "snake_case")]
pub enum Change {
    Enhanced(bool),
    Resolution(u32),
    ScreenMode(ScreenMode),
    Anisotropy(u8),
    Fps(u16),
    UpscaleTextures(u8),
    ClearAir(bool),
    Antialiasing(u8),
    ColourGrade(u8),
    Bloom(u8),
    Vignette(u8),
    TrackDetail(TrackDetail),
    CarLighting(CarLighting),
    GraphicsCard(String),
    HdArt(bool),
    HdTextures(String),
    HdTracks(bool),
    IntroFile(String),
    PadDeadzone(u8),
    SteerSensitivity(u16),
    PedalFullAt(u8),
    MouseMenu(bool),
    Language(Lang),
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "lowercase")]
pub enum Bound {
    /// `lost` are the buttons that had it before.
    Set { lost: Vec<&'static str> },
    /// The source drives the menus.
    Fixed,
    /// The game has no name for it.
    Unknown,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Folder {
    Data,
    Disc,
    Saves,
    /// What was converted from the player's disc images.
    Converted,
}

fn controls_path(data: &Path, settings: &Settings) -> PathBuf {
    data.join("game").join(&settings.controls)
}

fn show(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn binding(bindings: &Bindings, button: &'static str) -> Binding {
    let (pads, keys) = bindings
        .get(button)
        .iter()
        .map(|name| Source { name: name.clone(), fixed: is_fixed(name) })
        .partition(|source| source.name.starts_with("Pad"));
    Binding { button, keys, pads }
}

fn folder(state: &LauncherState, data: &Path, which: Folder) -> Result<PathBuf, CoreError> {
    Ok(match which {
        Folder::Data => data.to_path_buf(),
        Folder::Disc => data.join("disc"),
        Folder::Saves => state.save_root(&state.active_profile)?,
        Folder::Converted => data.join(disc_images::FOLDER),
    })
}

#[tauri::command]
pub fn options_info(launcher: State<'_, Launcher>) -> Result<Options, CoreError> {
    let data = data_dir()?;
    launcher.with(&data, |state| {
        // As the file is now: the game may have changed it since the last look.
        let settings = state.update_settings(|_| {})?;
        let (controls, controls_problem) = match read_controls(&controls_path(&data, &settings)) {
            Ok(bindings) => (BUTTONS.iter().map(|&button| binding(&bindings, button)).collect(), None),
            Err(error) => (Vec::new(), Some(error.message)),
        };
        Ok(Options {
            enhanced: settings.renderer == RendererMode::Gpu,
            resolution: settings.resolution,
            screen_mode: settings.screen_mode,
            anisotropy: settings.anisotropy,
            fps: settings.fps,
            upscale_textures: settings.upscale_textures,
            clear_air: settings.clear_air,
            antialiasing: settings.antialiasing,
            colour_grade: settings.colour_grade,
            bloom: settings.bloom,
            vignette: settings.vignette,
            track_detail: settings.track_detail,
            car_lighting: settings.car_lighting,
            graphics_card: settings.graphics_card,
            hd_art: settings.hd_art,
            hd_textures: settings.hd_textures,
            hd_tracks: settings.hd_tracks,
            intro_file: intro::Intro::load(&data).file,
            pad_deadzone: settings.pad_deadzone,
            steer_sensitivity: settings.steer_sensitivity,
            pedal_full_at: settings.pedal_full_at,
            mouse_menu: settings.mouse_menu,
            language: settings.language,
            controls,
            controls_problem,
            data: show(&data),
            disc: show(&folder(state, &data, Folder::Disc)?),
            saves: show(&folder(state, &data, Folder::Saves)?),
            converted: show(&folder(state, &data, Folder::Converted)?),
            converted_mb: disc_images::size(&data).div_ceil(1_000_000),
            server: state.server.clone(),
            music_volume: state.music_volume,
            menu_volume: state.menu_volume,
            movable: paths::forced_data_dir().is_none(),
        })
    })
}

/// The cards the game can draw on; none before it is built.
#[tauri::command]
pub async fn graphics_cards(launcher: State<'_, Launcher>) -> Result<Vec<String>, CoreError> {
    let program = launcher.with(&data_dir()?, |state| state.game_program())?;
    tauri::async_runtime::spawn_blocking(move || cards::graphics_cards(&program))
        .await
        .map_err(|e| CoreError::new(E_OPEN, e.to_string()))
}

#[tauri::command]
pub fn set_option(launcher: State<'_, Launcher>, change: Change) -> Result<(), CoreError> {
    let data = data_dir()?;
    let change = match change {
        Change::IntroFile(file) => {
            intro::Intro::save(&data, &file)?;
            return Ok(());
        }
        change => change,
    };
    launcher.with(&data, |state| {
        state.update_settings(|settings| match change {
            Change::Enhanced(true) => {
                settings.renderer = RendererMode::Gpu;
                settings.enhancements = true;
            }
            Change::Enhanced(false) => settings.renderer = RendererMode::Exact,
            Change::Resolution(height) => settings.resolution = height,
            Change::ScreenMode(mode) => settings.screen_mode = mode,
            Change::Anisotropy(samples) => settings.anisotropy = samples,
            Change::Fps(pictures) => settings.fps = pictures,
            Change::UpscaleTextures(which) => settings.upscale_textures = which,
            Change::ClearAir(on) => settings.clear_air = on,
            Change::Antialiasing(which) => settings.antialiasing = which,
            Change::ColourGrade(on) => settings.colour_grade = on,
            Change::Bloom(on) => settings.bloom = on,
            Change::Vignette(on) => settings.vignette = on,
            Change::TrackDetail(detail) => settings.track_detail = detail,
            Change::CarLighting(lighting) => settings.car_lighting = lighting,
            Change::GraphicsCard(name) => settings.graphics_card = name,
            Change::HdArt(on) => settings.hd_art = on,
            Change::HdTextures(pack) => settings.hd_textures = pack,
            Change::HdTracks(on) => settings.hd_tracks = on,
            Change::IntroFile(_) => {}
            Change::PadDeadzone(percent) => settings.pad_deadzone = percent,
            Change::SteerSensitivity(percent) => settings.steer_sensitivity = percent,
            Change::PedalFullAt(percent) => settings.pedal_full_at = percent,
            Change::MouseMenu(on) => settings.mouse_menu = on,
            Change::Language(lang) => settings.language = lang,
        })?;
        Ok(())
    })
}

#[tauri::command]
pub fn set_server(launcher: State<'_, Launcher>, url: String) -> Result<(), CoreError> {
    launcher.with(&data_dir()?, |state| state.set_server(&url))
}

/// The launcher's own sound, in per cent, heard at once; `keep` stores it.
#[tauri::command]
pub fn set_volumes(launcher: State<'_, Launcher>, music: u8, menu: u8, keep: bool) -> Result<(), CoreError> {
    audio::set_volumes(music, menu);
    if keep { launcher.with(&data_dir()?, |state| state.set_volumes(music, menu)) } else { Ok(()) }
}

#[tauri::command]
pub fn bind_control(launcher: State<'_, Launcher>, button: String, source: String) -> Result<Bound, CoreError> {
    let data = data_dir()?;
    launcher.with(&data, |state| {
        if is_fixed(&source) {
            return Ok(Bound::Fixed);
        }
        let path = controls_path(&data, &state.settings);
        let mut bindings = read_controls(&path)?;
        let Ok(lost) = bindings.bind(&button, &source) else { return Ok(Bound::Unknown) };
        write_controls(&path, &bindings)?;
        Ok(Bound::Set { lost: lost.into_iter().filter(|&held| held != button).collect() })
    })
}

#[tauri::command]
pub fn reset_controls(launcher: State<'_, Launcher>) -> Result<(), CoreError> {
    let data = data_dir()?;
    launcher.with(&data, |state| write_controls(&controls_path(&data, &state.settings), &Bindings::default()))
}

#[tauri::command]
pub fn capture_pad(shell: State<'_, Shell>, on: bool) {
    shell.capture(on);
}

/// Deletes what was converted from disc images; it is made again at the next Play.
#[tauri::command]
pub fn delete_converted(playing: State<'_, Playing>) -> Result<(), CoreError> {
    // Not under a running game's feet.
    let _no_game = playing.begin()?;
    disc_images::clear(&data_dir()?)
}

#[tauri::command]
pub fn open_folder(app: AppHandle, launcher: State<'_, Launcher>, which: Folder) -> Result<(), CoreError> {
    let data = data_dir()?;
    let path = launcher.with(&data, |state| folder(state, &data, which))?;
    fs::create_dir_all(&path).map_err(|e| CoreError::new(E_OPEN, format!("{}: {e}", path.display())))?;
    app.opener().open_path(show(&path), None::<&str>).map_err(|e| CoreError::new(E_OPEN, e.to_string()))
}

/// Where the data would go if the player picks `chosen`.
#[tauri::command]
pub fn move_target(chosen: String) -> Result<String, CoreError> {
    Ok(show(&data_move::destination(&data_dir()?, Path::new(&chosen))?))
}

/// Moves the data folder into (or under) `chosen`, then starts the launcher again from there.
/// Refused while the game runs or another GT Beyond is open; `cancel_job` stops it, leaving the old folder as it was.
#[tauri::command]
pub async fn move_data(app: AppHandle, jobs: State<'_, Jobs>, chosen: String) -> Result<(), CoreError> {
    if paths::forced_data_dir().is_some() {
        return Err(CoreError::new(E_MOVE_FORCED, "the data folder is set from outside"));
    }
    let data = data_dir()?;
    let pointer = paths::pointer().ok_or_else(|| CoreError::new(data_move::E_MOVE_IO, "no home folder"))?;
    let to = data_move::destination(&data, Path::new(&chosen))?;
    let job = Job::with_cancel(jobs.start(), emit_progress(app.clone()));
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // No game may start from this window until the move is done.
        let playing = handle.state::<Playing>();
        let _no_game = playing.begin()?;
        // Nothing in the folder may stay open: Windows would not let it be renamed.
        let launcher = handle.state::<Launcher>();
        launcher.close();
        let cars = handle.state::<Cars>();
        let _not_drawing = cars.pause();
        cars.close();
        let moved = data_move::move_player_data(&data, &to, &pointer, &DiskSpace, &job);
        if moved.is_err() {
            launcher.open(&data)?;
        }
        moved
    })
    .await
    .map_err(|e| CoreError::new(data_move::E_MOVE_IO, e.to_string()))??;
    app.restart();
}
