//! First start: browsing for the disc image, checking it, copying its data, converting its art
//! and building the game.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Instant;

use gtcore::CoreError;
use gtcore::art::Lang;
use gtcore::disc::{DiscCheck, REQUIRED_FILES};
use gtcore::job::Job;
use launcher::audio;
use launcher::build::{BuildMessage, BuilderCommand, Slide, art_file, bundled_builder, ensure_build, eta};
use launcher::paths;
use launcher::setup::{self, DiskSpace, SetupState};
use launcher::state::{LauncherPaths, LauncherState};
use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, State};

use super::cars::Cars;
use super::play::GameExe;

const E_LIST: &str = "E_LIST";
const E_JOB: &str = "E_JOB";
const E_JOB_BUSY: &str = "E_JOB_BUSY";
/// Stands for the list of drive letters, above `C:\` on Windows.
const DRIVES: &str = "drives:";
/// Files the browser shows: `.iso`, and the other PSP image formats so the player learns they
/// are not read.
const IMAGE_EXTENSIONS: [&str; 4] = ["iso", "cso", "chd", "pbp"];
/// What "Install a mod file" shows.
const MOD_EXTENSIONS: [&str; 1] = ["gtmod"];
/// What the intro film picker shows.
const VIDEO_EXTENSIONS: [&str; 2] = ["mp4", "mkv"];

/// The job in hand.
#[derive(Default)]
pub struct Jobs {
    cancel: Mutex<Arc<AtomicBool>>,
    /// Held by a step that writes into the data folder.
    pub(super) writing: Arc<Mutex<()>>,
}

/// The window's one `LauncherState`, over the data folder. Opening it takes the folder's lock,
/// which stays until the window closes; every command that writes there opens it first, so the
/// window never finds itself busy.
#[derive(Default)]
pub struct Launcher(Mutex<Option<LauncherState>>);

impl Launcher {
    pub fn open(&self, data: &Path) -> Result<(), CoreError> {
        self.with(data, |_| Ok(()))
    }

    /// Runs `work` on the state of `data`, opening it first.
    pub fn with<T>(&self, data: &Path, work: impl FnOnce(&mut LauncherState) -> Result<T, CoreError>) -> Result<T, CoreError> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.is_none() {
            let mut paths = LauncherPaths::new(data);
            paths.standard_memstick = data.join("memstick");
            let opened = LauncherState::open(paths, None)?;
            audio::set_volumes(opened.music_volume, opened.menu_volume);
            *state = Some(opened);
        }
        work(state.as_mut().expect("opened above"))
    }

    /// Lets go of the data folder (to move it).
    pub fn close(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl Jobs {
    /// A flag for a new job; a job still running is cancelled.
    pub(super) fn start(&self) -> Arc<AtomicBool> {
        let mut current = self.cancel.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        current.store(true, Ordering::Relaxed);
        *current = Arc::default();
        current.clone()
    }

    /// A flag for a job that no other may run beside; refused while one does. No step writes into the data folder
    /// until the guard is dropped.
    pub(super) fn start_alone(&self) -> Result<(Arc<AtomicBool>, MutexGuard<'_, ()>), CoreError> {
        let busy = || CoreError::new(E_JOB_BUSY, "GT Beyond is still at work");
        let mut current = self.cancel.lock().unwrap_or_else(PoisonError::into_inner);
        // Each job holds its flag as long as it runs, and a step told to stop the folder until it has.
        if Arc::strong_count(&current) > 1 {
            return Err(busy());
        }
        let writing = match self.writing.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Err(busy()),
        };
        *current = Arc::default();
        Ok((current.clone(), writing))
    }

    pub(super) fn cancel(&self) {
        self.cancel.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Up,
    Dir,
    File,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    name: String,
    path: String,
    kind: EntryKind,
    size: u64,
}

impl Entry {
    fn folder(kind: EntryKind, name: impl Into<String>, path: impl Into<String>) -> Self {
        Self { name: name.into(), path: path.into(), kind, size: 0 }
    }
}

/// A folder as the browser shows it.
#[derive(Debug, Serialize)]
pub struct Listing {
    /// The folder listed: what "" stood for, too.
    path: String,
    entries: Vec<Entry>,
}

#[derive(Clone, Serialize)]
struct Progress {
    done: u64,
    total: u64,
}

/// Tells the window how far a job is; one `job-progress` per thousandth is all a bar can show.
pub(super) fn emit_progress(app: AppHandle) -> impl Fn(u64, u64) + Send + Sync + 'static {
    let shown = AtomicU64::new(u64::MAX);
    move |done, total| {
        let step = done * 1000 / total.max(1);
        if shown.swap(step, Ordering::Relaxed) != step {
            // The window being gone is not the job's problem.
            let _ = app.emit("job-progress", Progress { done, total });
        }
    }
}

/// A job that tells the window how far it is, cancelled through `cancel`.
pub(super) fn job(app: AppHandle, cancel: Arc<AtomicBool>) -> Job {
    Job::with_cancel(cancel, emit_progress(app))
}

pub(super) fn data_dir() -> Result<PathBuf, CoreError> {
    paths::data_dir()
}

/// The answer to `E_DATA_MISSING`: starts the launcher again once the folder is back, or without it when
/// the player starts `anew` in the default place.
#[tauri::command]
pub fn reopen_data(app: AppHandle, anew: bool) -> Result<(), CoreError> {
    if anew {
        paths::forget_moved()?;
    }
    data_dir()?;
    app.restart()
}

/// The folders and disc images in `path` (the home folder for ""), "up" first; zip files with
/// `pack` and mod packages with `mods` take the images' place.
#[tauri::command]
pub async fn list_dir(path: String, pack: bool, mods: Option<bool>, video: Option<bool>) -> Result<Listing, CoreError> {
    let extensions: &[&str] = match (pack, mods, video) {
        (true, _, _) => &["zip"],
        (_, Some(true), _) => &MOD_EXTENSIONS,
        (_, _, Some(true)) => &VIDEO_EXTENSIONS,
        _ => &IMAGE_EXTENSIONS,
    };
    tauri::async_runtime::spawn_blocking(move || list(&path, extensions))
        .await
        .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

fn list(path: &str, extensions: &[&str]) -> Result<Listing, CoreError> {
    if cfg!(windows) && path == DRIVES {
        let entries = ('A'..='Z')
            .map(|letter| format!("{letter}:\\"))
            .filter(|drive| Path::new(drive).is_dir())
            .map(|drive| Entry::folder(EntryKind::Dir, drive.clone(), drive))
            .collect();
        return Ok(Listing { path: DRIVES.to_string(), entries });
    }
    let dir = if path.is_empty() {
        std::env::home_dir().ok_or_else(|| CoreError::new(E_LIST, "no home folder"))?
    } else {
        PathBuf::from(path)
    };
    let read = fs::read_dir(&dir).map_err(|e| CoreError::new(E_LIST, format!("{}: {e}", dir.display())))?;
    // A name that is not Unicode cannot travel to the window and back, so it is left out.
    let mut entries: Vec<Entry> = read
        .filter_map(|item| {
            let item = item.ok()?;
            let name = item.file_name().into_string().ok()?;
            let path = item.path().into_os_string().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            // Follows symlinks: a link to a folder or an image is one.
            let meta = fs::metadata(&path).ok()?;
            if meta.is_dir() {
                return Some(Entry::folder(EntryKind::Dir, name, path));
            }
            let extension = Path::new(&name).extension()?.to_str()?;
            extensions
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
                .then(|| Entry { name, path, kind: EntryKind::File, size: meta.len() })
        })
        .collect();
    entries.sort_by_cached_key(|e| (e.kind, e.name.to_lowercase()));
    let parent = match dir.parent() {
        Some(parent) => parent.to_str().map(str::to_string),
        None => cfg!(windows).then(|| DRIVES.to_string()),
    };
    if let Some(parent) = parent.filter(|p| !p.is_empty()) {
        entries.insert(0, Entry::folder(EntryKind::Up, "..", parent));
    }
    Ok(Listing { path: dir.to_string_lossy().into_owned(), entries })
}

/// Check the disc image at `path`, telling the window how far it is with `job-progress`.
#[tauri::command]
pub async fn check_disc(app: AppHandle, jobs: State<'_, Jobs>, path: String) -> Result<DiscCheck, CoreError> {
    let cancel = jobs.start();
    tauri::async_runtime::spawn_blocking(move || {
        gtcore::disc::check_disc(Path::new(&path), REQUIRED_FILES, &mut emit_progress(app), &cancel)
    })
    .await
    .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

/// Where the first start is, or `None` when it never ran.
#[tauri::command]
pub fn setup_state(
    launcher: State<'_, Launcher>,
    game: State<'_, GameExe>,
) -> Result<Option<SetupState>, CoreError> {
    let data = data_dir()?;
    launcher.open(&data)?;
    // A broken setup.json counts as none: the copy looks at the files themselves.
    let state = SetupState::load(&data).unwrap_or(None);
    Ok(state.map(|state| SetupState { stage: game.stage(state.stage), ..state }))
}

/// Runs a setup step that writes into the data folder: under the window's lock, off the UI
/// thread, and only once a cancelled step before it has stopped.
async fn step(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    launcher: State<'_, Launcher>,
    work: impl FnOnce(&Path, &Job) -> Result<(), CoreError> + Send + 'static,
) -> Result<(), CoreError> {
    let data = data_dir()?;
    launcher.open(&data)?;
    let cancel = jobs.start();
    let writing = jobs.writing.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _turn = writing.lock().unwrap_or_else(PoisonError::into_inner);
        let cars = app.state::<Cars>();
        let _not_drawing = cars.pause();
        work(&data, &job(app.clone(), cancel))
    })
    .await
    .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

/// Copy the data of the disc image at `path`, telling the window how far it is.
#[tauri::command]
pub async fn copy_disc(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    launcher: State<'_, Launcher>,
    path: String,
) -> Result<(), CoreError> {
    step(app, jobs, launcher, move |data, job| {
        setup::copy_disc(Path::new(&path), data, &setup::setup_files(), &DiskSpace, job)
    })
    .await
}

/// Stage Art: unpack what the build reads and convert the disc's art.
#[tauri::command]
pub async fn convert_art(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    launcher: State<'_, Launcher>,
    lang: Lang,
) -> Result<(), CoreError> {
    step(app, jobs, launcher, move |data, job| setup::convert_art(data, lang, job)).await
}

#[tauri::command]
pub fn cancel_job(jobs: State<'_, Jobs>) {
    jobs.cancel();
}

#[derive(Clone, Default, Serialize)]
struct BuildProgress {
    phase: String,
    fraction: f64,
    /// Seconds still to go, once that can be told.
    left: Option<u64>,
}

/// Build the game unless the current build stands, telling the window how far it is with
/// `build-progress`. Closing the window ends this process, and with it the builder.
#[tauri::command]
pub async fn start_build(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    launcher: State<'_, Launcher>,
) -> Result<(), CoreError> {
    let window = app.clone();
    step(app, jobs, launcher, move |data, job| {
        let command = BuilderCommand::new(bundled_builder()?, data);
        let started = Instant::now();
        let mut now = BuildProgress::default();
        let mut first = None;
        ensure_build(&command, job, &mut |message| {
            match message {
                BuildMessage::Phase { id } => now.phase.clone_from(id),
                &BuildMessage::Progress { fraction, .. } => {
                    // Work kept from an earlier run took no time in this one.
                    let from = *first.get_or_insert(fraction);
                    now.fraction = fraction;
                    now.left = eta((fraction - from) / (1.0 - from), started.elapsed()).map(|left| left.as_secs());
                }
                _ => return,
            }
            let _ = window.emit("build-progress", now.clone());
        })?;
        setup::finish_build(data)
    })
    .await
}

/// `E_BUILD_MISSING` while this release ships no builder.
#[tauri::command]
pub fn check_builder() -> Result<(), CoreError> {
    bundled_builder().map(|_| ())
}

/// The cars the disc's art has a picture of; none without art.
#[tauri::command]
pub fn show_cars() -> Result<Vec<Slide>, CoreError> {
    Ok(launcher::build::show_cars(&data_dir()?.join("art")))
}

#[tauri::command]
pub fn art_picture(key: String) -> Result<Response, CoreError> {
    let file = art_file(&data_dir()?.join("art"), &key).ok_or_else(|| CoreError::new(E_LIST, "no such art"))?;
    let bytes = fs::read(&file).map_err(|e| CoreError::new(E_LIST, format!("{}: {e}", file.display())))?;
    Ok(Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use launcher::lock::{E_SETUP_BUSY, lock_data_dir};

    use super::*;

    #[test]
    fn the_window_locks_the_data_folder_once() {
        let data = std::env::temp_dir().join(format!("gt-beyond-window-{}", std::process::id()));
        let launcher = Launcher::default();
        launcher.open(&data).unwrap();
        launcher.open(&data).unwrap();
        assert_eq!(lock_data_dir(&data).unwrap_err().code, E_SETUP_BUSY);
        drop(launcher);
        lock_data_dir(&data).unwrap();
        let _ = fs::remove_dir_all(data);
    }
}
