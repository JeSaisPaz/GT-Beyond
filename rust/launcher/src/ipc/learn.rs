//! The lessons screen: test a script in the game, and the medals.

use std::collections::BTreeMap;

use gtcore::CoreError;
use launcher::learn::{LessonRun, award, lesson_plan, medals, run_lesson};
use launcher::play::E_PLAY_BUSY;
use tauri::{AppHandle, Manager, WebviewWindow};

use super::cars::Cars;
use super::play::{GameExe, Pads, Playing, Window};
use super::setup::{Launcher, data_dir};

/// Run the game with this lesson's compiled script alone and wait for it.
#[tauri::command]
pub async fn test_lesson(
    app: AppHandle,
    window: WebviewWindow,
    source: String,
    adc: Vec<u8>,
) -> Result<LessonRun, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let playing = app.state::<Playing>();
        let _one = playing.0.try_lock().map_err(|_| CoreError::new(E_PLAY_BUSY, "the game is already running"))?;
        let cars = app.state::<Cars>();
        let _not_drawing = cars.pause();
        let data = data_dir()?;
        let plan = app.state::<Launcher>().with(&data, |state| {
            state.paths.game_exe.clone_from(&app.state::<GameExe>().0);
            lesson_plan(state, &source, &adc)
        })?;
        run_lesson(&plan, &Pads(app.clone()), &Window(window))
    })
    .await
    .map_err(|e| CoreError::new("E_JOB", e.to_string()))?
}

#[tauri::command]
pub fn lesson_medals() -> Result<BTreeMap<String, u8>, CoreError> {
    medals(&data_dir()?)
}

#[tauri::command]
pub fn award_medal(lesson: String, medal: u8) -> Result<BTreeMap<String, u8>, CoreError> {
    award(&data_dir()?, &lesson, medal)
}
