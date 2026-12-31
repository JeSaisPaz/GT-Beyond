//! Play from the home screen, and the log of a game that crashed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use gtcore::{CoreError, Manifest};
use gtcore::job::Job;
use carpaint::Layouts;
use carpaint::made::{LiveryProblem, prepare_launch};
use gtcore::launch::{LaunchPlan, LeftOut};
use launcher::disc_images::{self, Answers, Prepared, Question, Runner};
use launcher::intro;
use launcher::play::{E_PLAY_BUSY, PadCtl, PlayOutcome, WindowCtl, play as run_game};
use launcher::setup::{DiskSpace, Stage};
use launcher::update::{UpdateCheck, UpdateReport};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tauri_plugin_opener::OpenerExt;
use trackprep::TrackProblem;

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
#[serde(tag = "result", rename_all = "snake_case")]
enum Ended {
    /// These mods would not be in the game, and the player has not said to play without them.
    Without { mods: Vec<LeftOut> },
    /// A mod needs the image of a disc: the game starts after he has answered.
    Disc(Question),
    #[serde(untagged)]
    Game(PlayOutcome),
}

#[derive(Serialize)]
pub struct Played {
    #[serde(flatten)]
    outcome: Ended,
    /// What the update before the game did; none without a mod server.
    update: Option<UpdateReport>,
    /// The liveries whose cars were not in the game.
    liveries: Vec<LiveryProblem>,
    /// The tracks that were not in it.
    tracks: Vec<TrackProblem>,
    /// Mods not in the game because he chose so just now: said in one line.
    chosen: Vec<LeftOut>,
}

/// The mods `plan` leaves out, if the player does not know of all of them.
fn unsaid(plan: &LaunchPlan, known: &[LeftOut]) -> Option<Ended> {
    let new = plan.left_out.iter().any(|left| !left.why.chosen() && !known.contains(left));
    new.then(|| Ended::Without { mods: plan.left_out.clone() })
}

/// Update the preset's mods, start the game and wait for it, with the launcher out of the way.
/// `without_mods` starts it with the preset's save and none of its mods. `without`: the mods of [`Ended::Without`] that he
/// plays without; they were updated before he was asked.
#[tauri::command]
pub async fn play(
    app: AppHandle,
    window: WebviewWindow,
    without_mods: bool,
    without: Vec<LeftOut>,
    discs: Answers,
) -> Result<Played, CoreError> {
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
            let updates = !state.server.is_empty() && !without_mods && without.is_empty();
            let check = updates.then(|| (state.server.clone(), UpdateCheck::new(state, &preset)));
            Ok((preset, check))
        })?;
        // Whatever goes wrong with the update, the game starts.
        let failed = |e: &CoreError| eprintln!("gt-beyond: mods were not updated: {e}");
        // Nor is it locked while this waits for the mod server.
        let found = check.and_then(|(url, check)| {
            check.and_then(|check| check.download_before_play(&url)).inspect_err(failed).ok()
        });
        let (update, converts) = launcher.with(&data, |state| {
            let update = found.and_then(|found| found.install(state, &[]).inspect_err(failed).ok());
            let converts = if without_mods { Vec::new() } else { state.disc_mods(&preset)? };
            Ok((update, converts))
        })?;
        // Converted while other commands answer: `cancel_job` stops one mod's conversion, and the game starts without it.
        let disc_left = match convert(&app, &data, &converts, &discs, &without)? {
            Prepared::Ready { left_out } => left_out,
            Prepared::Ask(question) => {
                return Ok(Played { outcome: Ended::Disc(question), update, liveries: Vec::new(), tracks: Vec::new(), chosen: Vec::new() });
            }
        };
        let mut plan = launcher.with(&data, |state| {
            if without_mods { state.prepare_play_without_mods() } else { state.prepare_play_after_discs(&preset, &disc_left) }
        })?;
        let chosen: Vec<LeftOut> = plan.left_out.iter().filter(|left| left.why.chosen()).cloned().collect();
        let (mut liveries, mut tracks) = (Vec::new(), Vec::new());
        // What the progress that follows is about.
        let begin = |what: &str| {
            let _ = app.emit("play-preparing", what);
            job(app.clone(), app.state::<Jobs>().start())
        };
        // Without it no track is made, and each says so. Why not this program itself: `Runner::by_this_program`.
        let helper = launcher::build::bundled_builder().unwrap_or_default();
        let mut intro_shown = false;
        loop {
            if let Some(outcome) = unsaid(&plan, &without) {
                return Ok(Played { outcome, update, liveries, tracks, chosen });
            }
            // Cars are painted and tracks are made here, while other commands answer: `cancel_job` stops it, and the game does not start.
            liveries = prepare_launch(&plan, &data, &Layouts::by_this_program(), &begin("cars"))?;
            tracks = trackprep::prepare_launch(&plan, &data, &helper, &begin("tracks"))?;
            // The player's own intro film plays where the PSP intro would: before the game opens.
            // The current runtime cannot play an mp4/mkv itself; see launcher::intro.
            if !intro_shown {
                intro_shown = true;
                let film = intro::Intro::load(&data);
                if !film.file.is_empty()
                    && let Err(error) = intro::play(Path::new(&film.file))
                {
                    eprintln!("gt-beyond: the intro film was not played: {error}");
                }
            }
            let outcome = run_game(&plan, &Pads(app.clone()), &Window(window.clone()))?;
            let next = launcher.with(&data, |state| {
                state.after_play(&preset);
                Ok(if outcome == PlayOutcome::Again {
                    Some(state.prepare_play_after_discs(&preset, &disc_left)?)
                } else {
                    None
                })
            })?;
            match next {
                Some(again) => plan = again,
                None => return Ok(Played { outcome: Ended::Game(outcome), update, liveries, tracks, chosen }),
            }
        }
    })
    .await
    .map_err(|e| CoreError::new("E_JOB", e.to_string()))?
}

#[derive(Clone, Serialize)]
struct DiscProgress {
    name: String,
    done: u64,
    total: u64,
}

/// [`disc_images::prepare`] with a job for each mod's conversion, which tells the window as `disc-progress`.
fn convert(
    app: &AppHandle,
    data: &Path,
    mods: &[Manifest],
    answers: &Answers,
    known: &[LeftOut],
) -> Result<Prepared, CoreError> {
    let mut jobs = |name: &str| {
        let cancel = app.state::<Jobs>().start();
        let (app, name, shown) = (app.clone(), name.to_string(), AtomicU64::new(u64::MAX));
        let job = Job::with_cancel(cancel.clone(), move |done, total| {
            if shown.swap(done * 1000 / total.max(1), Ordering::Relaxed) != done * 1000 / total.max(1) {
                // The window being gone is not the job's problem.
                let _ = app.emit("disc-progress", DiscProgress { name: name.clone(), done, total });
            }
        });
        // Said before the converter says anything: its window has Cancel.
        job.report(0, 1);
        (job, cancel)
    };
    disc_images::prepare(data, mods, answers, known, &Runner::by_this_program(), &DiskSpace, &mut jobs)
}

/// Open the game's log in the system's editor. The page names no path: only this file.
#[tauri::command]
pub fn open_log(app: AppHandle) -> Result<(), CoreError> {
    let log = data_dir()?.join("logs").join("play.log");
    app.opener()
        .open_path(log.to_string_lossy(), None::<&str>)
        .map_err(|e| CoreError::new(E_OPEN, format!("{}: {e}", log.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtcore::launch::WhyLeftOut;

    #[test]
    fn the_page_gets_the_mods_or_how_the_game_ended() {
        let left = LeftOut { mod_id: "night".into(), name: "Night".into(), why: WhyLeftOut::Needs { other: "Foxes".into() } };
        let said = |outcome| {
            serde_json::to_value(Played { outcome, update: None, liveries: Vec::new(), tracks: Vec::new(), chosen: Vec::new() }).unwrap()
        };
        let mods = serde_json::json!([{ "mod_id": "night", "name": "Night", "why": "needs", "other": "Foxes" }]);
        assert_eq!(said(Ended::Without { mods: vec![left.clone()] }), serde_json::json!({ "result": "without", "mods": mods, "update": null, "liveries": [], "tracks": [], "chosen": [] }));
        assert_eq!(said(Ended::Game(PlayOutcome::Closed))["result"], "closed");
        let question = Question { game: "gtx".into(), name: "GTX".into(), mods: vec!["Night".into()], space: 64, problem: None };
        let asked = said(Ended::Disc(question));
        assert_eq!((&asked["result"], &asked["game"]), (&"disc".into(), &"gtx".into()));
        // The page gives them back as they are.
        assert_eq!(serde_json::from_value::<Vec<LeftOut>>(mods).unwrap(), [left]);
    }
}
