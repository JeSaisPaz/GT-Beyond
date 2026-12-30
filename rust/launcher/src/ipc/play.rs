//! Play from the home screen, and the log of a game that crashed.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, TryLockError};

use gtcore::CoreError;
use carpaint::made::{LiveryProblem, prepare_launch};
use launcher::play::{E_PLAY_BUSY, PadCtl, PlayOutcome, WindowCtl, play as run_game};
use launcher::setup::Stage;
use launcher::update::{UpdateCheck, UpdateReport};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

use super::cars::Cars;
use super::setup::{Jobs, Launcher, data_dir, job};
use super::shell::Shell;

const E_OPEN: &str = "E_OPEN";

/// `--game-exe`: a developer's game in place of the built one.
pub struct GameExe(pub Option<PathBuf>);

impl GameExe {
    /// The first start's stage as the window sees it: there is nothing to build for a
    /// developer's game. `setup.json` keeps the true one.
    pub fn stage(&self, stage: Stage) -> Stage {
        match stage {
            Stage::Build if self.0.is_some() => Stage::Done,
            other => other,
        }
    }
}

pub(super) struct Pads(pub(super) AppHandle);

impl PadCtl for Pads {
    fn set_active(&self, on: bool) {
        self.0.state::<Shell>().set_active(on);
    }
}

pub(super) struct Window(pub(super) WebviewWindow);

impl WindowCtl for Window {
    // A window that cannot be hidden or shown is no reason not to play.
    fn hide(&self) {
        let _ = self.0.hide();
    }

    fn show(&self) {
        let _ = self.0.show();
        let _ = self.0.set_focus();
    }
}

/// One game from this window at a time: held while it runs.
#[derive(Default)]
pub struct Playing(Mutex<()>);

impl Playing {
    /// Held while a game runs from this window, or while none may start.
    pub(super) fn begin(&self) -> Result<MutexGuard<'_, ()>, CoreError> {
        match self.0.try_lock() {
            Ok(guard) => Ok(guard),
            Err(TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => Err(CoreError::new(E_PLAY_BUSY, "the game is already running")),
        }
    }
}

#[derive(Serialize)]
pub struct Played {
    #[serde(flatten)]
    outcome: PlayOutcome,
    /// What the update before the game did; none without a mod server.
    update: Option<UpdateReport>,
    /// The liveries whose cars were not in the game.
    liveries: Vec<LiveryProblem>,
}

/// Update the preset's mods, start the game and wait for it, with the launcher out of the way.
/// `without_mods` starts it with the preset's save and none of its mods.
#[tauri::command]
pub async fn play(app: AppHandle, window: WebviewWindow, without_mods: bool) -> Result<Played, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let playing = app.state::<Playing>();
        let _one = playing.begin()?;
        let cars = app.state::<Cars>();
        let _not_drawing = cars.pause();
        let data = data_dir()?;
        // The launcher is not locked while the game runs: other commands still answer.
        let launcher = app.state::<Launcher>();
        let (preset, check) = launcher.with(&data, |state| {
            // Another one may be chosen while the game runs; this one is the game's to the end.
            let preset = state.active_profile.clone();
            state.paths.game_exe.clone_from(&app.state::<GameExe>().0);
            let updates = !state.server.is_empty() && !without_mods;
            let check = updates.then(|| (state.server.clone(), UpdateCheck::new(state, &preset)));
            Ok((preset, check))
        })?;
        // Whatever goes wrong with the update, the game starts.
        let failed = |e: &CoreError| eprintln!("gt-beyond: mods were not updated: {e}");
        // Nor is it locked while this waits for the mod server.
        let found = check.and_then(|(url, check)| {
            check.and_then(|check| check.download_before_play(&url)).inspect_err(failed).ok()
        });
        let (update, mut plan) = launcher.with(&data, |state| {
            let update = found.and_then(|found| found.install(state, &[]).inspect_err(failed).ok());
            let plan = if without_mods { state.prepare_play_without_mods()? } else { state.prepare_play_of(&preset)? };
            Ok((update, plan))
        })?;
        loop {
            // Cars are painted here, while other commands answer: `cancel_job` stops it, and the game does not start.
            let liveries = prepare_launch(&plan, &data, &job(app.clone(), app.state::<Jobs>().start()))?;
            let outcome = run_game(&plan, &Pads(app.clone()), &Window(window.clone()))?;
            let next = launcher.with(&data, |state| {
                state.after_play(&preset);
                Ok(if outcome == PlayOutcome::Again { Some(state.prepare_play_of(&preset)?) } else { None })
            })?;
            match next {
                Some(again) => plan = again,
                None => return Ok(Played { outcome, update, liveries }),
            }
        }
    })
    .await
    .map_err(|e| CoreError::new("E_JOB", e.to_string()))?
}

/// Open the game's log in the system's editor. The page names no path: only this file.
#[tauri::command]
pub fn open_log(app: AppHandle) -> Result<(), CoreError> {
    let log = data_dir()?.join("logs").join("play.log");
    app.opener()
        .open_path(log.to_string_lossy(), None::<&str>)
        .map_err(|e| CoreError::new(E_OPEN, format!("{}: {e}", log.display())))
}
