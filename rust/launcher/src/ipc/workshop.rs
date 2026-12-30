//! The Workshop: the mod server's list and pages, installing and updating from it, installing a
//! package file, and sending a mod. What the server says is shown as plain text only; reading it
//! and downloading from it never holds the launcher state, so a slow server stops nothing else.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gtcore::job::Job;
use gtcore::{CoreError, Result};
use launcher::integrity::installed_sha;
use workshop_client::publish::{self, E_SIGN_IN, Published, Session, Submission};
use workshop_client::source::{E_MOD_UNAVAILABLE, E_NO_SERVER, HttpSource, RemoteMod};
use launcher::state::{LauncherState, PermissionPrompt};
use launcher::update::{Addition, Coming, UpdateCheck, UpdateReport, changeable, plan_file};
use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use super::mods::{Named, on_state, with_server};
use super::setup::{Jobs, job};

const E_JOB: &str = "E_JOB";
/// A page or a picture that takes longer is given up.
const READ_TIME: Duration = Duration::from_secs(20);

/// The player's sign-in, for the one server it was made at. Kept in memory only.
#[derive(Default)]
pub struct Account(Arc<Mutex<Option<(String, Session)>>>);

/// A mod of the server, beside what the preset in use has of it.
#[derive(Debug, Serialize)]
pub struct RemoteCard {
    #[serde(flatten)]
    pub remote: RemoteMod,
    /// The version the preset runs.
    pub installed: Option<String>,
    /// The server has a newer one, and ours came from a server.
    pub update: bool,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub mods: Vec<RemoteCard>,
    pub page: u32,
    pub per_page: u32,
    pub total: u64,
}

#[derive(Debug, Serialize)]
pub struct Added {
    /// What the preset gained.
    pub added: Vec<Named>,
    /// The first thing the player has to allow before these mods run.
    pub prompt: Option<PermissionPrompt>,
}

pub fn cards(state: &LauncherState, mods: Vec<RemoteMod>) -> Result<Vec<RemoteCard>> {
    let profile = state.active_profile_config()?;
    let newer = |a: &str, b: &str| semver::Version::parse(a).ok() > semver::Version::parse(b).ok();
    Ok(mods
        .into_iter()
        .map(|remote| {
            let ours = profile
                .enabled
                .contains(&remote.id)
                .then(|| state.library.get(&remote.id, profile.pins.get(&remote.id).map(|p| p.version.as_str())))
                .flatten();
            let update = ours.is_some_and(|m| installed_sha(m).is_some() && newer(&remote.latest_version, &m.version));
            RemoteCard { installed: ours.map(|m| m.version.clone()), update, remote }
        })
        .collect())
}

/// The next of `ids` the player has to allow.
pub fn next_prompt(state: &mut LauncherState, ids: &[String]) -> Result<Option<PermissionPrompt>> {
    for id in ids {
        if let Some(prompt) = state.ask_permission(id)? {
            return Ok(Some(prompt));
        }
    }
    Ok(None)
}

/// Adds a mod and what it needs to the preset in use, which already has it when nothing was `found`.
pub fn install(state: &mut LauncherState, found: Option<Addition>) -> Result<Added> {
    let before = state.active_profile_config()?.enabled;
    if let Some(found) = found {
        found.install(state)?;
    }
    let profile = state.active_profile_config()?;
    let added: Vec<Named> = profile
        .enabled
        .iter()
        .filter(|id| !before.contains(id))
        .map(|id| Named {
            id: id.clone(),
            name: state.library.get(id, None).map_or_else(|| id.clone(), |m| m.name.clone()),
        })
        .collect();
    let ids: Vec<String> = added.iter().map(|a| a.id.clone()).collect();
    let prompt = next_prompt(state, &ids)?;
    Ok(Added { added, prompt })
}

/// What installing the package file would bring, for the player to read first. Nothing is installed.
pub fn file_plan(state: &LauncherState, package: &Path) -> Result<Vec<Coming>> {
    changeable(&state.active_profile_config()?)?;
    Ok(vec![plan_file(state, package)?])
}

/// Puts the package file into the library. The window then turns the mod on, asking first.
pub fn install_file(state: &mut LauncherState, package: &Path) -> Result<Named> {
    // Refused before anything is unpacked: the Vanilla preset takes no mods.
    changeable(&state.active_profile_config()?)?;
    let installed = state.install_from_package(package)?;
    state.refresh_mods();
    // The preset runs the version just installed, not one it was pinned to.
    let mut profile = state.active_profile_config()?;
    if profile.pins.remove(&installed.mod_id).is_some() {
        state.store.save(&profile)?;
    }
    Ok(Named { id: installed.mod_id, name: installed.name })
}

/// The server of the settings; refused when there is none.
async fn server_url(app: AppHandle) -> Result<String> {
    let url = on_state(app, |state| Ok(state.server.clone())).await?;
    if url.is_empty() {
        return Err(CoreError::new(E_NO_SERVER, "no mod server is set"));
    }
    Ok(url)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

fn reader(url: &str) -> Result<HttpSource> {
    Ok(HttpSource::new(url, Job::default())?.deadline(READ_TIME))
}

#[tauri::command]
pub async fn workshop_search(app: AppHandle, query: String, page: u32) -> Result<Page> {
    let url = server_url(app.clone()).await?;
    let found = blocking(move || reader(&url)?.search(&query, page)).await?;
    on_state(app, move |state| {
        state.refresh_mods();
        let mods = cards(state, found.mods)?;
        Ok(Page { mods, page: found.page, per_page: found.per_page, total: found.total })
    })
    .await
}

#[tauri::command]
pub async fn workshop_mod(app: AppHandle, id: String) -> Result<RemoteCard> {
    let url = server_url(app.clone()).await?;
    let found = blocking(move || {
        reader(&url)?.detail(&id)?.ok_or_else(|| CoreError::new(E_MOD_UNAVAILABLE, "no such mod"))
    })
    .await?;
    on_state(app, move |state| {
        state.refresh_mods();
        Ok(cards(state, vec![found])?.remove(0))
    })
    .await
}

/// The mod's `icon.png`; empty when it has none.
#[tauri::command]
pub async fn workshop_icon(app: AppHandle, id: String, version: String) -> Result<Response> {
    let url = server_url(app).await?;
    let bytes = blocking(move || reader(&url)?.icon(&id, &version)).await?;
    Ok(Response::new(bytes.unwrap_or_default()))
}

/// What installing mod `id` would add to the preset in use, with what each changes.
#[tauri::command]
pub async fn workshop_plan(app: AppHandle, id: String) -> Result<Vec<Coming>> {
    with_server(app, move |check, server| check.plan_add(server, &id)).await
}

#[tauri::command]
pub async fn workshop_install(app: AppHandle, id: String) -> Result<Added> {
    let found = with_server(app.clone(), move |check, server| check.add(server, &id)).await?;
    on_state(app, move |state| install(state, found)).await
}

/// After an answer: the next of `ids` to allow.
#[tauri::command]
pub async fn workshop_prompt(app: AppHandle, ids: Vec<String>) -> Result<Option<PermissionPrompt>> {
    on_state(app, move |state| next_prompt(state, &ids)).await
}

/// What the package file at `path` would add, with what it changes.
#[tauri::command]
pub async fn workshop_file_plan(app: AppHandle, path: PathBuf) -> Result<Vec<Coming>> {
    on_state(app, move |state| file_plan(state, &path)).await
}

#[tauri::command]
pub async fn workshop_install_file(app: AppHandle, path: PathBuf) -> Result<Named> {
    on_state(app, move |state| install_file(state, &path)).await
}

/// `accept`: the `(id, version)` of updates that change more and that the player said yes to.
#[tauri::command]
pub async fn workshop_update(app: AppHandle, accept: Vec<(String, String)>) -> Result<UpdateReport> {
    let url = server_url(app.clone()).await?;
    let job = job(app.clone(), app.state::<Jobs>().start());
    let check = on_state(app.clone(), |state| UpdateCheck::new(state, &state.active_profile)).await?;
    // The launcher answers while this waits for the server.
    let found = blocking(move || check.download(&HttpSource::new(&url, job)?)).await?;
    on_state(app, move |state| found.install(state, &accept)).await
}

fn signed<T>(account: &Mutex<Option<(String, Session)>>, url: &str, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
    match account.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        Some((server, session)) if server == url => work(session),
        _ => Err(CoreError::new(E_SIGN_IN, "sign in first")),
    }
}

/// The name of the account signed in, at the server now set.
#[tauri::command]
pub async fn workshop_account(app: AppHandle, account: State<'_, Account>) -> Result<Option<String>> {
    let account = account.0.clone();
    let url = server_url(app).await?;
    Ok(signed(&account, &url, |session| Ok(session.login.clone())).ok())
}

#[tauri::command]
pub async fn workshop_sign_in(app: AppHandle, account: State<'_, Account>) -> Result<String> {
    let account = account.0.clone();
    let url = server_url(app.clone()).await?;
    let job = job(app.clone(), app.state::<Jobs>().start());
    blocking(move || {
        let session = publish::sign_in(&url, &job, |address| {
            app.opener().open_url(address, None::<&str>).map_err(|e| CoreError::new(E_SIGN_IN, e.to_string()))
        })?;
        let login = session.login.clone();
        *account.lock().unwrap_or_else(PoisonError::into_inner) = Some((url, session));
        Ok(login)
    })
    .await
}

#[tauri::command]
pub async fn workshop_publish(app: AppHandle, account: State<'_, Account>, folder: PathBuf) -> Result<Published> {
    let account = account.0.clone();
    let url = server_url(app.clone()).await?;
    let job = job(app.clone(), app.state::<Jobs>().start());
    blocking(move || signed(&account, &url, |session| publish::publish(&url, session, &folder, &job))).await
}

/// What the player has sent, with each version's review.
#[tauri::command]
pub async fn workshop_mine(app: AppHandle, account: State<'_, Account>) -> Result<Vec<Submission>> {
    let account = account.0.clone();
    let url = server_url(app).await?;
    blocking(move || signed(&account, &url, |session| publish::mine(&url, session, &Job::default()))).await
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gtcore::launch::E_PROFILE_LOCKED;
    use launcher::state::LauncherPaths;

    use super::super::mods::toggle;
    use super::*;

    fn remote(id: &str, latest: &str) -> RemoteMod {
        RemoteMod {
            id: id.into(),
            name: id.into(),
            author: "a".into(),
            publisher: None,
            summary: String::new(),
            latest_version: latest.into(),
            is_unsafe: false,
            enhancement: false,
            permissions: Vec::new(),
            areas: None,
            source: None,
            needs: None,
        }
    }

    #[test]
    fn a_package_file_is_installed_turned_on_and_asked_about() {
        let root = std::env::temp_dir().join(format!("gt-beyond-workshop-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = root.join("source");
        fs::create_dir_all(source.join("build/adc")).unwrap();
        fs::write(
            source.join("mod.toml"),
            format!(
                "id = \"file-mod\"\nname = \"File Mod\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"{}\"\napi = \"^1\"\npermissions = [\"net\"]\n",
                gtcore::GAME_ID
            ),
        )
        .unwrap();
        let call = "gtts:physics::setPhysics";
        let module = format!("ADCH012\0\x01{}{call}", call.len() as u8 as char);
        fs::write(source.join("build/adc/main.adc"), module).unwrap();
        let package = root.join("file-mod.gtmod");
        gtcore::package::pack_dir(&source, &package).unwrap();
        let mut state = LauncherState::open(LauncherPaths::new(&root.join("data")), None).unwrap();

        // Vanilla takes nothing, and nothing is left behind.
        assert!(install_file(&mut state, &package).is_err());
        assert_eq!(file_plan(&state, &package).unwrap_err().code, E_PROFILE_LOCKED);
        assert!(state.library.mods.is_empty());

        state.create_preset("p", "P", None).unwrap();
        state.select_profile("p").unwrap();
        let coming = file_plan(&state, &package).unwrap();
        assert_eq!((coming[0].name.as_str(), coming[0].version.as_str(), &coming[0].areas[..]), ("File Mod", "1.0.0", &["physics".to_string()][..]));
        assert!(state.library.mods.is_empty());
        assert!(fs::read_dir(root.join("data")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));
        assert_eq!(install_file(&mut state, &package).unwrap().id, "file-mod");
        // Not on until the player says so.
        let prompt = toggle(&mut state, "file-mod", true).unwrap().prompt.unwrap();
        assert_eq!(prompt.permissions, ["net"]);
        assert!(state.active_profile_config().unwrap().enabled.is_empty());
        state.respond_permission_prompt("file-mod", true).unwrap();
        toggle(&mut state, "file-mod", true).unwrap();
        assert_eq!(state.active_profile_config().unwrap().enabled, ["file-mod"]);

        // Ours came from a file: the server's newer number is not an update of it.
        let card = cards(&state, vec![remote("file-mod", "2.0.0")]).unwrap().remove(0);
        assert_eq!((card.installed.as_deref(), card.update), (Some("1.0.0"), false));
        fs::remove_dir_all(root).unwrap();
    }
}
