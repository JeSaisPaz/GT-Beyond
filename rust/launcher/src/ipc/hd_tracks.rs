//! HD tracks and the intro film, from the window's side.

use gtcore::CoreError;
use gtcore::job::Job;
use gtcore::settings::RendererMode;
use launcher::hd_tracks::{self, PACK, State};
use launcher::intro;
use serde::Serialize;
use tauri::{AppHandle, Manager, State as TauriState};
use tauri_plugin_opener::OpenerExt;

use super::play::Playing;
use super::setup::{Jobs, Launcher, data_dir};

/// What the Options row and the home card read.
#[derive(Serialize)]
pub struct HdTracksInfo {
    #[serde(flatten)]
    pub state: State,
    /// The pinned download number, its size and the room joining needs.
    pub number: u32,
    pub size: u64,
    pub room: u64,
    /// The pack of the store in use, if any.
    pub installed: Option<u32>,
    /// The setting `hd_tracks`.
    pub enabled: bool,
    /// The look is Enhanced: HD tracks need it.
    pub enhanced: bool,
    /// The card can show BC7 textures.
    pub bc7: bool,
    /// The game has been built: the home card waits for that.
    pub built: bool,
}

#[tauri::command]
pub fn hd_tracks_info(launcher: TauriState<'_, Launcher>) -> Result<HdTracksInfo, CoreError> {
    let data = data_dir()?;
    let (enabled, enhanced) = launcher.with(&data, |state| {
        let settings = state.update_settings(|_| {})?;
        Ok((settings.hd_tracks, settings.renderer == RendererMode::Gpu))
    })?;
    let built = data.join("build/build.json").is_file();
    Ok(HdTracksInfo {
        state: hd_tracks::state(&data),
        number: PACK.number,
        size: PACK.bytes,
        room: PACK.room,
        installed: hd_tracks::installed(&data),
        enabled,
        enhanced,
        bc7: hd_tracks::card_has_bc7(),
        built,
    })
}

/// Download the pinned pack (going on from a part) and join it with the player's disc. Not while
/// the game runs; Stop cancels it, and a stopped download goes on next time.
#[tauri::command]
pub async fn hd_tracks_install(app: AppHandle, jobs: TauriState<'_, Jobs>) -> Result<(), CoreError> {
    let cancel = jobs.start();
    let data = data_dir()?;
    tauri::async_runtime::spawn_blocking(move || {
        let playing = app.state::<Playing>();
        let _no_game = playing.begin()?;
        let job: Job = super::setup::job(app.clone(), cancel);
        hd_tracks::download(&PACK, &data, &job)?;
        hd_tracks::join(&data, &job)?;
        Ok(())
    })
    .await
    .map_err(|e| CoreError::new("E_JOB", e.to_string()))?
}

/// Delete the download and the joined textures: the folder `hd-tracks` alone. Not while the game runs.
#[tauri::command]
pub fn hd_tracks_remove(playing: TauriState<'_, Playing>) -> Result<(), CoreError> {
    let _no_game = playing.begin()?;
    hd_tracks::remove(&data_dir()?)
}

/// "No thanks": the home card stays away; the Options row still offers it.
#[tauri::command]
pub fn hd_tracks_refuse() -> Result<(), CoreError> {
    hd_tracks::refuse(&data_dir()?)
}

/// The intro film's channel, TheSuperjohn501.
#[tauri::command]
pub fn intro_channel(app: AppHandle) -> Result<(), CoreError> {
    app.opener()
        .open_url(intro::CHANNEL_URL, None::<&str>)
        .map_err(|e| CoreError::new("E_OPEN", e.to_string()))
}
