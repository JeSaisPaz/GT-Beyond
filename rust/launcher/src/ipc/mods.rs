//! Mods, presets and save import. Every command runs off the UI thread on the
//! window's one `LauncherState`; names and descriptions go back as plain data.

use std::fs;
use std::path::{Path, PathBuf};

use gtcore::launch::{BUILTIN_MODS, Library, ProfileConfig, VANILLA_ID, select, valid_profile_id};
use gtcore::resolver::{ClashKind, Replaced, find_clashes, find_overlaps};
use gtcore::saves::find_psp_saves;
use gtcore::{CoreError, Manifest, Result};
use launcher::setup::{SetupState, Stage};
use launcher::share::{Shared, encode_share, fetch_share, plan_share};
use workshop_client::source::{HttpSource, ModSource, NoServer};
use launcher::state::{LauncherState, PermissionPrompt};
use launcher::update::UpdateCheck;
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, Manager, UriSchemeContext, UriSchemeResponder, Wry};

use super::setup::{Jobs, Launcher, data_dir, job};

const E_JOB: &str = "E_JOB";
const ICON: &str = "icon.png";
/// A picture larger than this is not shown.
const MAX_ICON_BYTES: u64 = 1024 * 1024;

/// Something the player should know about a mod: a locale key and its `{vars}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub key: &'static str,
    pub other: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ModCard {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The mod has a picture, served as `modicon://localhost/<id>`.
    pub icon: bool,
    pub enabled: bool,
    #[serde(rename = "unsafe")]
    pub is_unsafe: bool,
    pub enhancement: bool,
    pub permissions: Vec<String>,
    /// What the mod changes (`gtcore::areas`), from its installed files.
    pub areas: Vec<String>,
    pub warnings: Vec<Warning>,
}

fn icon_of(manifest: &Manifest) -> Option<PathBuf> {
    let path = Path::new(&manifest.root).join(ICON);
    let meta = fs::symlink_metadata(&path).ok()?;
    (meta.is_file() && meta.len() <= MAX_ICON_BYTES).then_some(path)
}

/// The installed mods as `preset` has them: its enabled ones first, in load
/// order, then the others, then the folders that could not be read.
pub fn cards(state: &LauncherState, preset: &str) -> Result<Vec<ModCard>> {
    let profile = state.store.load(preset)?;
    let enabled: Vec<&Manifest> = profile
        .order
        .iter()
        .chain(profile.enabled.iter().filter(|id| !profile.order.contains(id)))
        .filter_map(|id| state.library.get(id, profile.pins.get(id).map(|p| p.version.as_str())))
        .collect();
    let running: Vec<Manifest> = enabled.iter().map(|&m| m.clone()).collect();
    // A patch file that cannot be read shows when the game is started.
    let clashes = find_clashes(&running).unwrap_or_default();
    let overlaps = find_overlaps(&running, &profile.order);
    let name_of = |id: &str| state.library.get(id, None).map_or_else(|| id.to_string(), |m| m.name.clone());
    let others = state
        .library
        .mods
        .keys()
        .filter(|id| !profile.enabled.contains(id))
        .filter_map(|id| state.library.get(id, None));

    let mut cards: Vec<ModCard> = enabled
        .iter()
        .copied()
        .chain(others)
        .filter(|m| !BUILTIN_MODS.contains(&m.id.as_str()))
        .map(|m| {
            let on = profile.enabled.contains(&m.id);
            let mut warnings = Vec::new();
            let mut warn = |key, other: Option<String>| warnings.push(Warning { key, other });
            if m.effective_unsafe() {
                warn("mods.warn.unsafe", None);
            }
            if m.check_api().is_err() && !m.is_for_newer() {
                warn("mods.warn.old", None);
            } else if m.check_api().is_err() {
                warn("mods.warn.api", Some(m.api.trim_start_matches(['^', '~', '=', '>', ' ']).to_string()));
            }
            if on && !state.grants.granted(&m.id, m) {
                warn("mods.warn.permission", None);
            }
            for dep in &m.depends {
                if state.library.get(dep, None).is_none() {
                    warn("mods.warn.missing", Some(dep.clone()));
                } else if on && !profile.enabled.contains(dep) {
                    warn("mods.warn.needs", Some(name_of(dep)));
                }
            }
            for clash in clashes.iter().filter(|c| on && (c.first == m.id || c.second == m.id)) {
                let other = if clash.first == m.id { &clash.second } else { &clash.first };
                warn("mods.warn.clash", Some(name_of(other)));
            }
            // What the other replaces too, and which of the two wins.
            let mut told: Vec<(&str, &str)> = Vec::new();
            for o in overlaps.iter().filter(|o| on && (o.first == m.id || o.second == m.id)) {
                let pair = if o.first == m.id { ("mods.warn.loses", o.second.as_str()) } else { ("mods.warn.wins", o.first.as_str()) };
                if !told.contains(&pair) {
                    told.push(pair);
                    warn(pair.0, Some(name_of(pair.1)));
                }
            }
            ModCard {
                id: m.id.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                icon: icon_of(m).is_some(),
                enabled: on,
                is_unsafe: m.effective_unsafe(),
                enhancement: m.enhancement,
                permissions: m.permissions.clone(),
                areas: gtcore::areas::of_dir(Path::new(&m.root)),
                warnings,
            }
        })
        .collect();
    cards.extend(state.library.errors.iter().map(|(folder, error)| {
        let name = folder.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        ModCard {
            id: String::new(),
            name,
            version: String::new(),
            icon: false,
            enabled: false,
            is_unsafe: false,
            enhancement: false,
            permissions: Vec::new(),
            areas: Vec::new(),
            warnings: vec![Warning { key: "mods.warn.broken", other: Some(error.message.clone()) }],
        }
    }));
    Ok(cards)
}

#[derive(Debug, Serialize)]
pub struct Toggle {
    /// Names of the mods turned on with it.
    pub also: Vec<String>,
    /// Set when nothing changed because the player has to answer first.
    pub prompt: Option<PermissionPrompt>,
}

/// Turn a mod of the active preset on (with what it needs) or off.
pub fn toggle(state: &mut LauncherState, id: &str, enabled: bool) -> Result<Toggle> {
    if !enabled {
        state.disable_mod(id)?;
        return Ok(Toggle { also: Vec::new(), prompt: None });
    }
    let needed = state.needed_to_enable(id)?;
    if let Some(unapproved) = needed.iter().find(|m| !state.grants.granted(&m.id, m)) {
        let prompt = state.ask_permission(&unapproved.id)?;
        return Ok(Toggle { also: Vec::new(), prompt });
    }
    state.enable_mod(id)?;
    let also = needed.into_iter().filter(|m| m.id != id).map(|m| m.name).collect();
    Ok(Toggle { also, prompt: None })
}

#[derive(Debug, Serialize)]
pub struct PresetCard {
    pub id: String,
    pub name: String,
    /// Vanilla: cannot be changed or deleted.
    pub locked: bool,
    pub mods: usize,
    /// Its file cannot be read; `name` is its folder's.
    pub broken: bool,
}

#[derive(Debug, Serialize)]
pub struct Presets {
    pub active: String,
    pub presets: Vec<PresetCard>,
}

pub fn presets(state: &LauncherState) -> Presets {
    let presets = state
        .list_profiles()
        .into_iter()
        .map(|p| PresetCard {
            locked: p.id == VANILLA_ID,
            mods: p.enabled.len(),
            id: p.id,
            name: p.name,
            broken: false,
        })
        .chain(state.broken_presets().into_iter().map(|id| PresetCard {
            name: id.clone(),
            id,
            locked: false,
            mods: 0,
            broken: true,
        }))
        .collect();
    Presets { active: state.active_profile.clone(), presets }
}

/// A folder name for a preset the player named: ASCII, lower case, not in use.
fn free_id(state: &LauncherState, name: &str) -> String {
    let mut slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-').chars().take(48).collect::<String>();
    // "preset-" keeps Windows' device names (con, nul, ...) out.
    let base = if slug.is_empty() { "preset".to_string() } else { format!("preset-{slug}") };
    let taken = |id: &str| state.store.profile_path(id).exists();
    let mut id = base.clone();
    let mut number = 2;
    while taken(&id) {
        id = format!("{base}-{number}");
        number += 1;
    }
    debug_assert!(valid_profile_id(&id));
    id
}

/// A new preset named `name`, selected.
pub fn new_preset(state: &mut LauncherState, name: &str, copy_from: Option<&str>) -> Result<String> {
    let id = free_id(state, name);
    state.create_preset(&id, name.trim(), copy_from)?;
    state.select_profile(&id)?;
    Ok(id)
}

#[derive(Debug, Serialize)]
pub struct SharedCard {
    pub id: String,
    /// The id again when nobody says it.
    pub name: String,
    /// What it changes; empty when nobody says it.
    pub areas: Vec<String>,
    pub version: String,
    /// Has to be downloaded.
    pub download: bool,
    pub available: bool,
}

/// What a share code holds, before anything is installed.
pub fn preview(library: &Library, src: &dyn ModSource, code: &str) -> Result<Vec<SharedCard>> {
    let plan = plan_share(code, src, library)?;
    Ok(plan
        .mods
        .iter()
        .map(|m| {
            let coming = plan.install.iter().find(|v| v.id == m.id);
            let here = library.get(&m.id, Some(&m.version));
            let name = coming.map(|v| v.name.clone()).or_else(|| here.map(|m| m.name.clone()));
            SharedCard {
                id: m.id.clone(),
                name: name.filter(|name| !name.is_empty()).unwrap_or_else(|| m.id.clone()),
                areas: match (coming, here) {
                    (Some(v), _) => v.areas.clone(),
                    (None, Some(m)) => gtcore::areas::of_dir(Path::new(&m.root)),
                    (None, None) => Vec::new(),
                },
                version: m.version.clone(),
                download: coming.is_some(),
                available: !plan.unavailable.contains(m),
            }
        })
        .collect())
}

#[derive(Debug, Serialize)]
pub struct Applied {
    /// The new preset.
    pub id: String,
    /// Names of its mods that the Workshop's owner has not signed.
    pub unsigned: Vec<String>,
}

/// Downloads the mods of `code` for a new preset, unless none can be called `name`.
pub fn fetch(check: UpdateCheck, src: &dyn ModSource, code: &str, name: &str) -> Result<Shared> {
    ProfileConfig::new("new", name.trim()).validate()?;
    fetch_share(&plan_share(code, src, &check.library)?, src, check)
}

/// A new preset holding the mods of a code. Nothing is left behind on failure.
pub fn apply(state: &mut LauncherState, shared: Shared, name: &str, copy_from: Option<&str>) -> Result<Applied> {
    let before = state.active_profile.clone();
    let id = match new_preset(state, name, copy_from) {
        Ok(id) => id,
        Err(e) => {
            shared.keep();
            return Err(e);
        }
    };
    match shared.install(state) {
        Ok(unsigned) => Ok(Applied { id, unsigned }),
        Err(e) => {
            state.select_profile(&before)?;
            state.delete_preset(&id)?;
            Err(e)
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct ClashCard {
    pub first: Named,
    pub second: Named,
    pub kind: &'static str,
    /// The script target, table record or file; empty for a declared conflict.
    pub what: String,
}

/// Every pair of enabled mods of `preset` that change the same thing; then those that replace the same pictures,
/// sounds, car models or engine sounds, of which `second` wins and the game starts all the same.
pub fn clash_cards(state: &LauncherState, preset: &str) -> Result<Vec<ClashCard>> {
    let profile = state.store.load(preset)?;
    let manifests = select(&profile, &state.library)?;
    let named = |id: &str| Named {
        id: id.to_string(),
        name: manifests.iter().find(|m| m.id == id).map_or_else(|| id.to_string(), |m| m.name.clone()),
    };
    let overlaps = find_overlaps(&manifests, &profile.order).into_iter().map(|o| {
        // Sounds and cars are few and known by their names, pictures are many.
        let (kind, what) = match o.what {
            Replaced::Picture => ("picture", o.names.len().to_string()),
            Replaced::Sound => ("sound", o.names.join(", ")),
            Replaced::CarModel => ("model", o.names.join(", ")),
            Replaced::CarEngine => ("engine", o.names.join(", ")),
        };
        ClashCard { first: named(&o.first), second: named(&o.second), kind, what }
    });
    Ok(find_clashes(&manifests)?
        .into_iter()
        .map(|clash| {
            let (kind, what) = match clash.what {
                ClashKind::Declared => ("declared", String::new()),
                ClashKind::CarId { id } => ("car", id),
                ClashKind::Script { target } => ("script", target),
                ClashKind::Row { table, record } => ("row", format!("{table} {record}")),
                ClashKind::File { path } => ("file", path),
            };
            ClashCard { first: named(&clash.first), second: named(&clash.second), kind, what }
        })
        .chain(overlaps)
        .collect())
}

/// Setup step 5 is over, imported or skipped.
pub fn finish_import(data: &Path) -> Result<()> {
    let Some(mut state) = SetupState::load(data)? else { return Ok(()) };
    if state.stage == Stage::SaveImport {
        state.stage = Stage::Done;
        state.save(data)?;
    }
    Ok(())
}

/// Run `work` on the launcher state off the UI thread.
pub(super) async fn on_state<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&mut LauncherState) -> Result<T> + Send + 'static,
) -> Result<T> {
    let data = data_dir()?;
    tauri::async_runtime::spawn_blocking(move || app.state::<Launcher>().with(&data, work))
        .await
        .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

/// Asks the mod server of the settings, off the UI thread, with what a download has to know of the launcher: other
/// commands still answer while this waits. Cancelled by `cancel_job`.
pub(super) async fn with_server<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(UpdateCheck, &dyn ModSource) -> Result<T> + Send + 'static,
) -> Result<T> {
    let job = job(app.clone(), app.state::<Jobs>().start());
    let (url, check) =
        on_state(app, |state| Ok((state.server.clone(), UpdateCheck::new(state, &state.active_profile)?))).await?;
    tauri::async_runtime::spawn_blocking(move || {
        if url.is_empty() { work(check, &NoServer) } else { work(check, &HttpSource::new(&url, job)?) }
    })
    .await
    .map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

#[tauri::command]
pub async fn list_mods(app: AppHandle, preset: String) -> Result<Vec<ModCard>> {
    on_state(app, move |state| {
        state.refresh_mods();
        cards(state, &preset)
    })
    .await
}

#[tauri::command]
pub async fn set_enabled(app: AppHandle, id: String, enabled: bool) -> Result<Toggle> {
    on_state(app, move |state| toggle(state, &id, enabled)).await
}

#[tauri::command]
pub async fn move_mod(app: AppHandle, id: String, delta: i32) -> Result<()> {
    on_state(app, move |state| state.move_mod(&id, delta as isize).map(drop)).await
}

#[tauri::command]
pub async fn answer_permission(app: AppHandle, id: String, accept: bool) -> Result<()> {
    on_state(app, move |state| state.respond_permission_prompt(&id, accept).map(drop)).await
}

#[tauri::command]
pub async fn list_presets(app: AppHandle) -> Result<Presets> {
    on_state(app, |state| Ok(presets(state))).await
}

#[tauri::command]
pub async fn create_preset(app: AppHandle, name: String, copy_from: Option<String>) -> Result<String> {
    on_state(app, move |state| new_preset(state, &name, copy_from.as_deref())).await
}

#[tauri::command]
pub async fn select_preset(app: AppHandle, id: String) -> Result<()> {
    on_state(app, move |state| state.select_profile(&id)).await
}

#[tauri::command]
pub async fn delete_preset(app: AppHandle, id: String) -> Result<()> {
    on_state(app, move |state| state.delete_preset(&id)).await
}

#[tauri::command]
pub async fn share_code(app: AppHandle, preset: String) -> Result<String> {
    on_state(app, move |state| encode_share(&state.store.load(&preset)?, &state.library)).await
}

#[tauri::command]
pub async fn preview_code(app: AppHandle, code: String) -> Result<Vec<SharedCard>> {
    with_server(app, move |check, server| preview(&check.library, server, &code)).await
}

#[tauri::command]
pub async fn apply_code(app: AppHandle, code: String, name: String, copy_from: Option<String>) -> Result<Applied> {
    let new = name.clone();
    let shared = with_server(app.clone(), move |check, server| fetch(check, server, &code, &new)).await?;
    on_state(app, move |state| apply(state, shared, &name, copy_from.as_deref())).await
}

#[tauri::command]
pub async fn clashes(app: AppHandle, preset: String) -> Result<Vec<ClashCard>> {
    on_state(app, move |state| clash_cards(state, &preset)).await
}

/// The names of the game's save folders in `dir`.
#[tauri::command]
pub async fn find_saves(dir: String) -> Result<Vec<String>> {
    let found = tauri::async_runtime::spawn_blocking(move || find_psp_saves(Path::new(&dir)))
        .await
        .map_err(|e| CoreError::new(E_JOB, e.to_string()))??;
    Ok(found.iter().filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).collect())
}

#[tauri::command]
pub async fn import_saves(app: AppHandle, dir: String) -> Result<usize> {
    on_state(app, move |state| state.import_saves(Path::new(&dir))).await
}

#[tauri::command]
pub async fn finish_save_import(app: AppHandle) -> Result<()> {
    let data = data_dir()?;
    on_state(app, move |_| finish_import(&data)).await
}

/// Serves `modicon://localhost/<id>`: the newest installed `icon.png` of a mod.
/// Only an installed mod's id reaches a file.
pub fn serve_icon(context: UriSchemeContext<'_, Wry>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = context.app_handle().clone();
    let id = request.uri().path().trim_start_matches('/').to_string();
    // Off the UI thread: a download may be holding the launcher state.
    tauri::async_runtime::spawn_blocking(move || {
        let icon = data_dir().and_then(|data| {
            app.state::<Launcher>()
                .with(&data, |state| Ok(state.library.get(&id, None).and_then(icon_of)))
        });
        let response = match icon.ok().flatten().and_then(|path| fs::read(path).ok()) {
            Some(bytes) => Response::builder()
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(bytes),
            None => Response::builder().status(StatusCode::NOT_FOUND).body(Vec::new()),
        };
        responder.respond(response.expect("static headers"));
    });
}

#[cfg(test)]
mod tests {
    use launcher::setup::SETUP_SCHEMA;
    use std::cell::Cell;

    use launcher::share::{E_SHARE_CODE, encode_share};
    use workshop_client::source::RemoteVersion;
    use launcher::state::LauncherPaths;
    use launcher::update::E_CHANGED;

    use super::*;

    fn write_mod(root: &Path, id: &str, extra: &str) -> PathBuf {
        let dir = root.join(format!("src-{id}"));
        fs::create_dir_all(&dir).unwrap();
        let toml = format!(
            "id = \"{id}\"\nname = \"The {id}\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"{}\"\napi = \"^1\"\n{extra}",
            gtcore::GAME_ID
        );
        fs::write(dir.join("mod.toml"), toml).unwrap();
        dir
    }

    fn open(root: &Path) -> LauncherState {
        let mut paths = LauncherPaths::new(root.join("data"));
        paths.standard_memstick = root.join("data/memstick");
        LauncherState::open(paths, None).unwrap()
    }

    fn keys(card: &ModCard) -> Vec<(&str, Option<&str>)> {
        card.warnings.iter().map(|w| (w.key, w.other.as_deref())).collect()
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gt-beyond-mods-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// One mod, as the server tells of it.
    struct One(RemoteVersion, PathBuf, Cell<usize>);

    /// The server that has the mod in `dir`, and counts its downloads.
    fn server_of(dir: &Path, id: &str) -> One {
        fs::create_dir_all(dir.join("build/adc")).unwrap();
        let package = dir.with_extension("gtmod");
        gtcore::package::pack_dir(dir, &package).unwrap();
        let version = RemoteVersion {
            id: id.into(),
            version: "1.0.0".into(),
            sha256: gtcore::sha256_file(&package).unwrap(),
            size: fs::metadata(&package).unwrap().len(),
            unpacked: None,
            name: "The racer".into(),
            areas: vec!["physics".into()],
            signature: None,
        };
        One(version, package, Cell::new(0))
    }

    impl ModSource for One {
        fn latest(&self, id: &str) -> Result<Option<RemoteVersion>> {
            Ok((id == self.0.id).then(|| self.0.clone()))
        }
        fn exact(&self, id: &str, _: &str) -> Result<Option<RemoteVersion>> {
            self.latest(id)
        }
        fn fetch(&self, _: &RemoteVersion, to: &Path) -> Result<()> {
            self.2.set(self.2.get() + 1);
            fs::copy(&self.1, to).map(drop).map_err(|e| CoreError::new("E_TEST", e.to_string()))
        }
    }

    /// A code names versions and checksums only: the player reads who the mods are and what they change.
    #[test]
    fn a_share_code_says_the_names_and_the_areas_of_its_mods() {
        let root = temp_root("code-names");
        let dir = write_mod(&root, "racer", "");
        let call = "gtts:physics::setPhysics";
        fs::create_dir_all(dir.join("build/adc")).unwrap();
        fs::write(dir.join("build/adc/x.adc"), format!("ADCH012\0\x01{}{call}", call.len() as u8 as char)).unwrap();
        let server = server_of(&dir, "racer");
        let mut state = open(&root);
        new_preset(&mut state, "p", None).unwrap();
        launcher::update::add_with_dependencies(&server, &mut state, "racer").unwrap();
        let code = encode_share(&state.active_profile_config().unwrap(), &state.library).unwrap();

        let told = |state: &LauncherState| {
            let card = preview(&state.library, &server, &code).unwrap().remove(0);
            (card.name, card.areas, card.download)
        };
        let expected = |download| ("The racer".to_string(), vec!["physics".to_string()], download);
        assert_eq!(told(&state), expected(false));
        let other = temp_root("code-names-other");
        assert_eq!(told(&open(&other)), expected(true));
        for root in [root, other] {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_code_whose_preset_cannot_be_made_is_not_downloaded_twice() {
        let (root, other) = (temp_root("code-again"), temp_root("code-again-other"));
        let server = server_of(&write_mod(&root, "racer", ""), "racer");
        let mut sharer = open(&other);
        new_preset(&mut sharer, "p", None).unwrap();
        launcher::update::add_with_dependencies(&server, &mut sharer, "racer").unwrap();
        let code = encode_share(&sharer.active_profile_config().unwrap(), &sharer.library).unwrap();
        server.2.set(0);

        let mut state = open(&root);
        let get = |state: &LauncherState, name: &str| fetch(UpdateCheck::new(state, "vanilla").unwrap(), &server, &code, name);
        // The page allows 64 letters; these are 129 bytes.
        assert_eq!(get(&state, &"赛".repeat(43)).map(drop).unwrap_err().code, "E_PROFILE_FIELD");
        assert_eq!(server.2.get(), 0, "downloaded for a name that cannot be");
        // The save to begin with is gone, then another mod comes in between.
        let shared = get(&state, "Shared").unwrap();
        assert!(apply(&mut state, shared, "Shared", Some("gone")).is_err());
        let shared = get(&state, "Shared").unwrap();
        state.install_from_dir(&write_mod(&root, "other", "")).unwrap();
        assert_eq!(apply(&mut state, shared, "Shared", None).unwrap_err().code, E_CHANGED);
        let shared = get(&state, "Shared").unwrap();
        apply(&mut state, shared, "Shared", None).unwrap();
        assert_eq!(server.2.get(), 1);
        for root in [root, other] {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_mod_for_a_newer_library_is_refused_at_installation_and_marked_on_its_card() {
        let root = temp_root("newer");
        let mut state = open(&root);
        new_preset(&mut state, "Race day!", None).unwrap();
        let dir = write_mod(&root, "newer", "");
        state.install_from_dir(&dir).unwrap();
        assert!(!keys(&cards(&state, "preset-race-day").unwrap()[0]).iter().any(|w| w.0 == "mods.warn.api"));
        let toml = fs::read_to_string(dir.join("mod.toml")).unwrap().replace("^1", "^1.99");
        fs::write(dir.join("mod.toml"), &toml).unwrap();
        let error = state.install_from_dir(&dir).unwrap_err();
        assert_eq!(error.code, gtcore::E_API_INCOMPATIBLE);
        assert!(error.message.contains("'^1.99'") && error.message.contains(gtcore::API_VERSION), "{}", error.message);
        // One that is there already, after a step back to an older GT Beyond.
        fs::write(root.join("data/mods/newer/1.0.0/mod.toml"), &toml).unwrap();
        state.refresh_mods();
        assert_eq!(keys(&cards(&state, "preset-race-day").unwrap()[0]), [("mods.warn.api", Some("1.99"))]);
        // An update of GT Beyond would not help this one.
        fs::write(root.join("data/mods/newer/1.0.0/mod.toml"), toml.replace("^1.99", "~1.0")).unwrap();
        state.refresh_mods();
        assert_eq!(keys(&cards(&state, "preset-race-day").unwrap()[0]), [("mods.warn.old", None)]);
    }

    #[test]
    fn cards_warn_and_toggling_asks_and_takes_dependencies_along() {
        let root = temp_root("cards");
        let mut state = open(&root);
        let dir = write_mod(&root, "lib", "unsafe = true\n");
        fs::write(dir.join(ICON), b"png").unwrap();
        state.install_from_dir(&dir).unwrap();
        state.install_from_dir(&write_mod(&root, "app", "depends = [\"lib\"]\n")).unwrap();
        state.install_from_dir(&write_mod(&root, "rival", "conflicts = [\"app\"]\n")).unwrap();
        state.install_from_dir(&write_mod(&root, "lost", "depends = [\"nowhere\"]\n")).unwrap();
        fs::create_dir_all(root.join("data/mods/junk")).unwrap();
        fs::write(root.join("data/mods/junk/mod.toml"), "nonsense [").unwrap();
        state.refresh_mods();
        new_preset(&mut state, "Race day!", None).unwrap();
        assert_eq!(state.active_profile, "preset-race-day");

        // The dependency wants a yes first: nothing is turned on.
        let first = toggle(&mut state, "app", true).unwrap();
        assert_eq!(first.prompt.unwrap().mod_id, "lib");
        assert!(state.store.load("preset-race-day").unwrap().enabled.is_empty());
        state.respond_permission_prompt("lib", false).unwrap();
        // Refused, and asked again because the player tries again.
        assert!(toggle(&mut state, "app", true).unwrap().prompt.is_some());
        state.respond_permission_prompt("lib", true).unwrap();
        assert_eq!(toggle(&mut state, "app", true).unwrap().also, ["The lib"]);
        toggle(&mut state, "rival", true).unwrap();
        assert_eq!(toggle(&mut state, "lost", true).unwrap_err().code, gtcore::E_DEP_MISSING);

        let cards = cards(&state, "preset-race-day").unwrap();
        let ids: Vec<&str> = cards.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["lib", "app", "rival", "lost", ""]);
        assert!(cards[0].icon && cards[0].is_unsafe && !cards[1].icon);
        assert_eq!(keys(&cards[1]), [("mods.warn.clash", Some("The rival"))]);
        assert_eq!(keys(&cards[3]), [("mods.warn.missing", Some("nowhere"))]);
        assert_eq!((cards[4].name.as_str(), cards[4].warnings[0].key), ("junk", "mods.warn.broken"));

        let clashes = clash_cards(&state, "preset-race-day").unwrap();
        assert_eq!(clashes.len(), 1);
        assert_eq!((clashes[0].first.name.as_str(), clashes[0].second.name.as_str()), ("The app", "The rival"));
        assert_eq!(clashes[0].kind, "declared");
        toggle(&mut state, "lib", false).unwrap();
        assert!(keys(&super::cards(&state, "preset-race-day").unwrap()[0]).contains(&("mods.warn.needs", Some("The lib"))));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn names_become_free_folder_names_and_presets_are_listed() {
        let root = temp_root("names");
        let mut state = open(&root);
        for (name, id) in [("Con", "preset-con"), ("Con", "preset-con-2"), ("中文", "preset"), ("../..", "preset-2")] {
            assert_eq!(new_preset(&mut state, name, Some("vanilla")).unwrap(), id);
        }
        let listed = presets(&state);
        assert_eq!(listed.active, "preset-2");
        assert!(listed.presets[0].locked && listed.presets[0].id == "vanilla");
        assert_eq!(listed.presets.len(), 5);
        assert_eq!(new_preset(&mut state, "  ", None).unwrap_err().code, "E_PROFILE_FIELD");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_code_that_cannot_be_applied_leaves_no_preset() {
        let root = temp_root("apply");
        let mut state = open(&root);
        // A code for a mod nobody has, with no mod server set.
        let text = format!("gone 1.0.0 {}\n", "a".repeat(64));
        let frame = zstd::stream::encode_all(text.as_bytes(), 3).unwrap();
        let mut bits = 0u32;
        let mut held = 0u32;
        let mut code = String::from("GTB1-");
        for byte in frame {
            held = (held << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                code.push(b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[(held >> bits) as usize & 31] as char);
            }
        }
        code.push(b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[(held << (5 - bits)) as usize & 31] as char);
        let check = || UpdateCheck::new(&state, "vanilla").unwrap();
        let error = fetch(check(), &NoServer, &code, "Shared").map(drop).unwrap_err();
        assert_eq!(error.code, workshop_client::source::E_NO_SERVER, "{error}");
        // The code of a preset without mods. Another mod was installed while its mods were fetched.
        let empty = fetch(check(), &NoServer, &encode_share(&state.active_profile_config().unwrap(), &state.library).unwrap(), "Shared").unwrap();
        state.install_from_dir(&write_mod(&root, "other", "")).unwrap();
        assert_eq!(apply(&mut state, empty, "Shared", None).unwrap_err().code, E_CHANGED);
        assert_eq!(presets(&state).presets.len(), 1);
        assert_eq!(preview(&state.library, &NoServer, "junk").unwrap_err().code, E_SHARE_CODE);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_import_step_ends_once() {
        let root = temp_root("import-step");
        finish_import(&root).unwrap();
        assert!(SetupState::load(&root).unwrap().is_none());
        let state = SetupState { schema: SETUP_SCHEMA.to_string(), stage: Stage::SaveImport, iso: None, updating: false };
        state.save(&root).unwrap();
        finish_import(&root).unwrap();
        assert_eq!(SetupState::load(&root).unwrap().unwrap().stage, Stage::Done);
        let _ = fs::remove_dir_all(root);
    }
}
