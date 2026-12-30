//! Headless launcher state: installed mods, permission grants, profiles,
//! settings, recipe installation and launch planning (C18 over C16/C17).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use carpaint::Layouts;
use carpaint::made::prepare_launch;
use gtcore::installer::{InstallReport, Installer};
use gtcore::launch::{
    BUILTIN_MODS, E_PROFILE_EXISTS, E_PROFILE_MOD_MISSING, GameFiles, LaunchPlan, LaunchPaths, LeftOut, Library,
    ProfileConfig, ProfileStore, VANILLA_ID, build_launch_plan, leave_out, load_library, save_dir_for, select,
    valid_profile_id, WhyLeftOut,
};
use gtcore::recipe::Recipe;
use gtcore::saves::{find_psp_saves, import_saves, recover_saves, reset_saves};
use gtcore::settings::Settings;
use gtcore::job::Job;
use gtcore::{CoreError, E_CAR_ID, E_DEP_MISSING, Manifest, Result, car_numbers};

use crate::disc_images;
use crate::lock::{DirLock, Held, lock_data_dir, lock_game, stay};
use crate::integrity::{self, installed_sha};
use crate::play::{PadCtl, PlayOutcome, WindowCtl, play};
use workshop_client::source::{HttpSource, RemoteVersion};
use crate::update::pin_of;

pub const E_PERMISSION_DENIED: &str = "E_PERMISSION_DENIED";
pub const E_UNDECLARED_PERMISSION: &str = "E_UNDECLARED_PERMISSION";
pub const E_INSTALL_IO: &str = "E_INSTALL_IO";
pub const E_INSTALL_DENIED: &str = "E_INSTALL_DENIED";
pub const E_LAUNCHER_IO: &str = "E_LAUNCHER_IO";
pub const E_PROFILE_UNKNOWN: &str = "E_PROFILE_UNKNOWN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherPaths {
    pub state_dir: PathBuf,
    pub mods_dir: PathBuf,
    pub data_root: PathBuf,
    pub standard_memstick: PathBuf,
    /// The game's program instead of the built one.
    pub executable: Option<String>,
    /// Developer: a `gt_native` whose files are in the checkout around it.
    pub game_exe: Option<PathBuf>,
}

impl LauncherPaths {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        let state_dir = state_dir.into();
        Self {
            mods_dir: state_dir.join("mods"),
            data_root: state_dir.clone(),
            standard_memstick: PathBuf::from("work/recomp/memstick"),
            executable: None,
            game_exe: None,
            state_dir,
        }
    }
}

/// One installed copy of a mod.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Build {
    pub version: String,
    /// Of the package; `None` for a mod installed from a folder.
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionGrant {
    pub granted: bool,
    pub permissions: Vec<String>,
    #[serde(default, rename = "unsafe")]
    pub is_unsafe: bool,
    /// The copies that were answered for. An unsafe mod is asked about for
    /// each; other mods by their permissions alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub builds: Vec<Build>,
}

impl PermissionGrant {
    fn names(&self, manifest: &Manifest, sha256: Option<&str>) -> bool {
        self.builds.iter().any(|b| b.version == manifest.version && b.sha256.as_deref() == sha256)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct PermissionBook {
    #[serde(default)]
    pub grants: BTreeMap<String, PermissionGrant>,
    /// Requests for more than `grants` approves that the player turned down.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refused: BTreeMap<String, PermissionGrant>,
}

impl PermissionBook {
    pub fn granted(&self, mod_id: &str, manifest: &Manifest) -> bool {
        self.granted_build(mod_id, manifest, installed_sha(manifest).as_deref())
    }

    /// `granted` for a copy whose package checksum is `sha256`.
    pub(crate) fn granted_build(&self, mod_id: &str, manifest: &Manifest, sha256: Option<&str>) -> bool {
        if !manifest.needs_permission() {
            return true;
        }
        self.grants
            .get(mod_id)
            // An approval also covers asking for less: an older pinned version.
            .map(|g| {
                g.granted
                    && manifest.permissions.iter().all(|p| g.permissions.contains(p))
                    && (!manifest.effective_unsafe() || (g.is_unsafe && g.names(manifest, sha256)))
            })
            .unwrap_or(false)
    }

    pub fn denied(&self, mod_id: &str, manifest: &Manifest) -> bool {
        self.denied_build(mod_id, manifest, installed_sha(manifest).as_deref())
    }

    pub(crate) fn denied_build(&self, mod_id: &str, manifest: &Manifest, sha256: Option<&str>) -> bool {
        [&self.grants, &self.refused].iter().any(|book| {
            book.get(mod_id).is_some_and(|g| {
                !g.granted
                    && g.permissions == manifest.permissions
                    && (!manifest.effective_unsafe() || g.names(manifest, sha256))
            })
        })
    }

    /// The version a mod without a pin gets: the newest one that is approved, or
    /// that the player installed from a folder and has not refused. A download
    /// nobody approved is passed over. Without either, the newest, which is then
    /// asked about.
    pub(crate) fn preferred<'a>(&self, library: &'a Library, mod_id: &str) -> Option<&'a Manifest> {
        let usable = library.mods.get(mod_id)?.iter().rev().find(|m| {
            self.granted(mod_id, m) || (installed_sha(m).is_none() && !self.denied(mod_id, m))
        });
        usable.or_else(|| library.get(mod_id, None))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionPrompt {
    pub mod_id: String,
    pub name: String,
    pub permissions: Vec<String>,
    #[serde(rename = "unsafe")]
    pub is_unsafe: bool,
    pub enhancement: bool,
    pub version: String,
    pub sha256: Option<String>,
    /// What the mod changes (`gtcore::areas`), from this copy's files.
    #[serde(default)]
    pub areas: Vec<String>,
}

impl PermissionPrompt {
    pub(crate) fn for_mod(manifest: &Manifest) -> Self {
        Self::for_build(manifest, installed_sha(manifest))
    }

    pub(crate) fn for_build(manifest: &Manifest, sha256: Option<String>) -> Self {
        Self {
            version: manifest.version.clone(),
            sha256,
            mod_id: manifest.id.clone(),
            name: manifest.name.clone(),
            permissions: manifest.permissions.clone(),
            is_unsafe: manifest.effective_unsafe(),
            enhancement: manifest.enhancement,
            areas: gtcore::areas::of_dir(Path::new(&manifest.root)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InstallResult {
    pub mod_id: String,
    pub name: String,
    pub version: String,
    pub permissions: Vec<String>,
    #[serde(rename = "unsafe")]
    pub is_unsafe: bool,
    pub enhancement: bool,
    pub requires_permission_prompt: bool,
    pub installed_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LauncherFile {
    schema: String,
    active_profile: String,
    /// The mod server; the default until the player clears it.
    #[serde(default)]
    server: String,
    /// The car on the home screen, "" for the default.
    #[serde(default, deserialize_with = "text")]
    car: String,
    /// The launcher's own sound, in per cent.
    #[serde(default = "full", deserialize_with = "percent")]
    music_volume: u8,
    #[serde(default = "full", deserialize_with = "percent")]
    menu_volume: u8,
}

fn full() -> u8 {
    100
}

/// A damaged volume or car is no reason to keep the player out: it counts as never set.
fn percent<'de, D: serde::Deserializer<'de>>(from: D) -> std::result::Result<u8, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(from)?;
    Ok(value.as_u64().and_then(|v| u8::try_from(v).ok()).filter(|&v| v <= 100).unwrap_or_else(full))
}

fn text<'de, D: serde::Deserializer<'de>>(from: D) -> std::result::Result<String, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(from)?;
    Ok(value.as_str().unwrap_or_default().to_string())
}

pub struct LauncherState {
    pub paths: LauncherPaths,
    pub settings: Settings,
    pub store: ProfileStore,
    pub active_profile: String,
    /// The mod server of `launcher.json`; empty when the player chose none.
    pub server: String,
    /// The car the player chose for the home screen; "" for the default. The disc may not have it.
    pub car: String,
    /// The launcher's music and menu sounds, in per cent.
    pub music_volume: u8,
    pub menu_volume: u8,
    /// Every installed version, and the folders that could not be loaded.
    pub library: Library,
    pub grants: PermissionBook,
    pub pending_prompt: Option<PermissionPrompt>,
    pub last_report: Option<InstallReport>,
    /// Held while this launcher may change things; `None` when it only reads.
    lock: Option<DirLock>,
    /// The player's data folder stays where it is while this lives, also for a reader.
    _place: Vec<Held>,
}

impl LauncherState {
    /// The launcher of `paths.state_dir`; a second one is refused while this lives.
    pub fn open(paths: LauncherPaths, active_profile_override: Option<String>) -> Result<Self> {
        let lock = lock_data_dir(&paths.state_dir)?;
        Self::load(paths, active_profile_override, Some(lock))
    }

    /// For commands that only report: works while another launcher is open. A launch plan still writes the files it
    /// names, whole: `gtmod dev` and the test tools start the game by the plan alone.
    pub fn open_read_only(paths: LauncherPaths, active_profile_override: Option<String>) -> Result<Self> {
        Self::load(paths, active_profile_override, None)
    }

    fn load(paths: LauncherPaths, active_profile_override: Option<String>, lock: Option<DirLock>) -> Result<Self> {
        // First of all: nothing is made in a folder that is just being moved away.
        let mut place = Vec::new();
        for dir in [&paths.state_dir, &paths.data_root] {
            place.extend(stay(dir)?);
        }
        let profiles_root = paths.state_dir.join("profiles");
        fs::create_dir_all(&profiles_root)
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", paths.state_dir.display())))?;
        if paths.mods_dir == paths.state_dir.join("mods") {
            fs::create_dir_all(&paths.mods_dir)
                .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", paths.mods_dir.display())))?;
        }
        let settings = Settings::load_or_default(&paths.state_dir.join("settings.json"), lock.is_some())?;
        let grants_path = paths.state_dir.join("grants.json");
        let grants = if grants_path.is_file() {
            serde_json::from_str::<PermissionBook>(
                &fs::read_to_string(&grants_path)
                    .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", grants_path.display())))?,
            )
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("grants.json: {e}")))?
        } else {
            PermissionBook::default()
        };
        let file_path = paths.state_dir.join("launcher.json");
        let file = if file_path.is_file() {
            serde_json::from_str::<LauncherFile>(
                &fs::read_to_string(&file_path)
                    .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", file_path.display())))?,
            )
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("launcher.json: {e}")))?
        } else {
            LauncherFile {
                schema: "gt.launcher.v1".to_string(),
                active_profile: VANILLA_ID.to_string(),
                server: workshop_client::DEFAULT_SERVER.to_string(),
                car: String::new(),
                music_volume: full(),
                menu_volume: full(),
            }
        };
        let active = active_profile_override.unwrap_or(file.active_profile);
        if !valid_profile_id(&active) {
            return Err(CoreError::new(E_PROFILE_UNKNOWN, format!("invalid profile id '{active}'")));
        }
        let mut state = Self {
            paths,
            settings,
            store: ProfileStore::new(profiles_root),
            active_profile: active,
            server: file.server,
            car: file.car,
            music_volume: file.music_volume,
            menu_volume: file.menu_volume,
            library: Library::default(),
            grants,
            pending_prompt: None,
            last_report: None,
            lock,
            _place: place,
        };
        state.refresh_mods();
        Ok(state)
    }

    pub fn refresh_mods(&mut self) {
        self.library = load_library(&self.paths.mods_dir);
    }

    /// Each installed mod as the active preset runs it: the pinned version of an
    /// enabled mod, else the newest. Screens show this one and its permissions.
    pub fn shown_mods(&self) -> Result<Vec<&Manifest>> {
        let profile = self.active_profile_config()?;
        Ok(self
            .library
            .mods
            .keys()
            .filter_map(|id| self.running(&profile, id).or_else(|| self.library.get(id, None)))
            .collect())
    }

    /// The memory stick root that holds a preset's save.
    pub fn save_root(&self, preset: &str) -> Result<PathBuf> {
        save_dir_for(preset, &self.paths.data_root, &self.paths.standard_memstick, false)
    }

    /// Where the backups of a preset's save are kept.
    pub fn backup_dir(&self, preset: &str) -> PathBuf {
        self.paths.state_dir.join("backups").join(preset)
    }

    /// A new preset without mods. Its save is a copy of another preset's, or
    /// empty; what an earlier preset of the same id left is backed up.
    pub fn create_preset(&mut self, id: &str, name: &str, copy_save_from: Option<&str>) -> Result<ProfileConfig> {
        ProfileConfig::new(id, name).validate()?;
        // Checked before any save is touched.
        if id == VANILLA_ID || self.store.profile_path(id).exists() {
            return Err(CoreError::new(E_PROFILE_EXISTS, format!("profile '{id}' already exists")));
        }
        let source = match copy_save_from {
            Some(source) => {
                self.store.load(source)?;
                Some(self.save_root(source)?)
            }
            None => None,
        };
        reset_saves(&self.save_root(id)?, source.as_deref(), &self.backup_dir(id))?;
        // Last, so that a preset is only listed once its save is complete.
        self.store.create(id, name)
    }

    /// Remove a preset; its save stays on disk.
    pub fn delete_preset(&mut self, id: &str) -> Result<()> {
        // Selected first, so that a kill never leaves the launcher on a missing preset.
        if self.active_profile == id {
            self.select_profile(VANILLA_ID)?;
        }
        self.store.delete(id)
    }

    /// Import the PSP or PPSSPP saves in `dir` into the active preset's save.
    /// Refused while a game runs, also one that outlived its launcher: it would write over them.
    pub fn import_saves(&mut self, dir: &Path) -> Result<usize> {
        let _no_game = lock_game(&self.paths.data_root.join("logs"))?;
        let preset = self.active_profile_config()?.id;
        import_saves(&find_psp_saves(dir)?, &self.save_root(&preset)?, &self.backup_dir(&preset))
    }

    /// Ask the player about `manifest` unless already answered.
    pub(crate) fn require_permission(&mut self, manifest: &Manifest) -> bool {
        if self.grants.granted(&manifest.id, manifest) {
            return true;
        }
        if !self.grants.denied(&manifest.id, manifest) {
            self.pending_prompt = Some(PermissionPrompt::for_mod(manifest));
        }
        false
    }

    pub fn active_profile_config(&self) -> Result<ProfileConfig> {
        self.store.load(&self.active_profile)
    }

    pub fn select_profile(&mut self, id: &str) -> Result<()> {
        if !valid_profile_id(id) {
            return Err(CoreError::new(gtcore::launch::E_PROFILE_FIELD, format!("invalid profile id '{id}'")));
        }
        self.store.load(id)?;
        self.active_profile = id.to_string();
        self.write_launcher_file()
    }

    /// Sets the mod server: an address [`HttpSource`] accepts, or "" for none.
    pub fn set_server(&mut self, url: &str) -> Result<()> {
        let url = url.trim();
        if !url.is_empty() {
            HttpSource::new(url, Job::default())?;
        }
        self.server = url.to_string();
        self.write_launcher_file()
    }

    /// The car on the home screen, "" for the default.
    pub fn set_car(&mut self, code: &str) -> Result<()> {
        self.car = code.to_string();
        self.write_launcher_file()
    }

    pub fn set_volumes(&mut self, music: u8, menu: u8) -> Result<()> {
        (self.music_volume, self.menu_volume) = (music.min(100), menu.min(100));
        self.write_launcher_file()
    }

    fn write_launcher_file(&self) -> Result<()> {
        let file = LauncherFile {
            schema: "gt.launcher.v1".to_string(),
            active_profile: self.active_profile.clone(),
            server: self.server.clone(),
            car: self.car.clone(),
            music_volume: self.music_volume,
            menu_volume: self.menu_volume,
        };
        write_atomic(&self.paths.state_dir.join("launcher.json"), serde_json::to_string_pretty(&file).unwrap().as_bytes())
    }

    pub fn list_profiles(&self) -> Vec<ProfileConfig> {
        let mut profiles = vec![self.store.load(VANILLA_ID).expect("Vanilla always loads")];
        profiles.extend(self.store.list().unwrap_or_default().into_iter().filter(|p| p.id != VANILLA_ID));
        profiles
    }

    /// The presets whose file cannot be read, by their id.
    pub fn broken_presets(&self) -> Vec<String> {
        let all = self.store.list_all().unwrap_or_default();
        all.into_iter().filter(|(id, profile)| id != VANILLA_ID && profile.is_err()).map(|(id, _)| id).collect()
    }

    pub fn save_settings(&mut self, settings: Settings) -> Result<()> {
        settings.validate()?;
        settings.save_atomic(&self.paths.state_dir.join("settings.json"))?;
        self.settings = settings;
        Ok(())
    }

    /// Changes the settings file as it is now, so that what the game wrote to it stays.
    pub fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        self.settings = gtcore::settings::update(&self.paths.state_dir.join("settings.json"), change)?;
        Ok(self.settings.clone())
    }

    pub fn save_grants(&self) -> Result<()> {
        write_atomic(
            &self.paths.state_dir.join("grants.json"),
            (serde_json::to_string_pretty(&self.grants).expect("grants serialize") + "\n").as_bytes(),
        )
    }

    pub(crate) fn scan_undeclared_permissions(manifest: &Manifest) -> Result<()> {
        let root = Path::new(&manifest.root);
        let mut scripts = manifest.scripts.clone();
        if let Some(entry) = &manifest.data_entry {
            if !scripts.contains(entry) {
                scripts.push(entry.clone());
            }
        }
        for rel in scripts {
            let path = root.join(&rel);
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            for (module, permission) in [
                ("gtts:unsafe/fs", "fs"),
                ("gtts:unsafe/json", "json"),
                ("gtts:unsafe/mem", "mem"),
                ("gtts:unsafe/net", "net"),
            ] {
                if text.contains(module) {
                    if !manifest.permissions.iter().any(|p| p == permission) {
                        return Err(CoreError::new(
                            E_UNDECLARED_PERMISSION,
                            format!(
                                "mod '{}' imports {module} but does not declare permission '{permission}'",
                                manifest.id
                            ),
                        )
                        .with_mod(manifest.id.clone()));
                    }
                    if !manifest.effective_unsafe() {
                        return Err(CoreError::new(
                            E_UNDECLARED_PERMISSION,
                            format!(
                                "mod '{}' imports {module} but does not set unsafe = true",
                                manifest.id
                            ),
                        )
                        .with_mod(manifest.id.clone()));
                    }
                }
            }
        }
        Ok(())
    }

    fn copy_tree(source: &Path, dest: &Path) -> Result<()> {
        fs::create_dir_all(dest)
            .map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", dest.display())))?;
        for entry in fs::read_dir(source)
            .map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", source.display())))?
        {
            let entry = entry.map_err(|e| CoreError::new(E_INSTALL_IO, e.to_string()))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(CoreError::new(
                    E_INSTALL_DENIED,
                    format!("symlinks are not allowed in mod sources: {}", path.display()),
                ));
            }
            let target = dest.join(entry.file_name());
            if meta.is_dir() {
                Self::copy_tree(&path, &target)?;
            } else if meta.is_file() {
                fs::copy(&path, &target)
                    .map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", target.display())))?;
            }
        }
        Ok(())
    }

    /// Install a dev mod folder into the launcher's mod library. Declared
    /// permissions produce a pending prompt; undeclared unsafe imports are
    /// rejected before anything is copied.
    pub fn install_from_dir(&mut self, source: &Path) -> Result<InstallResult> {
        self.install(source, false)
    }

    /// [`Self::install_from_dir`]; `ours`: the folder is a staging folder of the library, moved and not copied.
    fn install(&mut self, source: &Path, ours: bool) -> Result<InstallResult> {
        let manifest = Manifest::load(source)?;
        manifest.check_api()?;
        Self::scan_undeclared_permissions(&manifest)?;
        if manifest.version.to_ascii_lowercase().ends_with(".sha256") {
            // The name of another version's checksum file (`integrity.rs`).
            return Err(CoreError::new(E_INSTALL_DENIED, format!("version '{}' must not end in .sha256", manifest.version)));
        }
        let id_dir = self.paths.mods_dir.join(&manifest.id);
        let installed_dir = id_dir.join(&manifest.version);
        if source == installed_dir || source == id_dir {
            return Err(CoreError::new(E_INSTALL_DENIED, "source equals installed mod directory"));
        }
        let staging = self.paths.mods_dir.join(format!(".install-{}-{}", manifest.id, std::process::id()));
        let _ = fs::remove_dir_all(&staging);
        if ours {
            fs::rename(source, &staging).map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", staging.display())))?;
        } else {
            Self::copy_tree(source, &staging)?;
        }
        // Before anything is replaced: the player's yes was for what is installed now.
        self.forget_grant(&manifest.id);
        self.save_grants()?;
        fs::create_dir_all(&id_dir)
            .map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", id_dir.display())))?;
        // The old one is only set aside until the new one is in its place.
        let old = self.paths.mods_dir.join(format!(".replaced-{}-{}", manifest.id, std::process::id()));
        let _ = fs::remove_dir_all(&old);
        let replaces = installed_dir.exists();
        let mut swapped = if replaces { fs::rename(&installed_dir, &old) } else { Ok(()) };
        if swapped.is_ok() {
            swapped = fs::rename(&staging, &installed_dir);
            if swapped.is_err() && replaces {
                let _ = fs::rename(&old, &installed_dir);
            }
        }
        swapped.map_err(|e| {
            let _ = fs::remove_dir_all(&staging);
            CoreError::new(E_INSTALL_IO, format!("{}: {e}", installed_dir.display()))
        })?;
        // What is installed now did not come from a package.
        let _ = fs::remove_file(id_dir.join(format!("{}.sha256", manifest.version)));
        let _ = fs::remove_dir_all(&old);
        let installed_manifest = Manifest::load(&installed_dir)?;
        let permissions = installed_manifest.permissions.clone();
        let requires_prompt = installed_manifest.needs_permission();
        if requires_prompt {
            self.pending_prompt = Some(PermissionPrompt::for_mod(&installed_manifest));
        }
        let result = InstallResult {
            mod_id: installed_manifest.id.clone(),
            name: installed_manifest.name.clone(),
            version: installed_manifest.version.clone(),
            permissions,
            is_unsafe: installed_manifest.effective_unsafe(),
            enhancement: installed_manifest.enhancement,
            requires_permission_prompt: requires_prompt,
            installed_path: installed_manifest.root.clone(),
        };
        self.refresh_mods();
        Ok(result)
    }

    fn forget_grant(&mut self, mod_id: &str) {
        self.grants.grants.remove(mod_id);
        self.grants.refused.remove(mod_id);
    }

    /// Move a checked, unpacked package to `<mods>/<id>/<version>/` and note the
    /// package's checksum beside it.
    pub(crate) fn add_to_library(&mut self, unpacked: &Path, v: &RemoteVersion) -> Result<()> {
        let io = |path: &Path, e: std::io::Error| CoreError::new(E_INSTALL_IO, format!("{}: {e}", path.display()));
        Manifest::load(unpacked)?.check_api()?;
        // They would share a folder where upper and lower case are one.
        if self.library.mods.get(&v.id).is_some_and(|all| {
            all.iter().any(|m| m.version != v.version && m.version.eq_ignore_ascii_case(&v.version))
        }) {
            let message = format!("'{}' {} differs only in case from an installed version", v.id, v.version);
            return Err(CoreError::new(E_INSTALL_IO, message).with_mod(&v.id));
        }
        // An approval given to the player's own mod is not one for a download.
        if self.library.get(&v.id, None).is_some_and(|m| installed_sha(m).is_none()) {
            self.forget_grant(&v.id);
            self.save_grants()?;
        }
        let id_dir = self.paths.mods_dir.join(&v.id);
        let target = id_dir.join(&v.version);
        fs::create_dir_all(&id_dir).map_err(|e| io(&id_dir, e))?;
        if target.exists() {
            // Not in the library, so it could not be loaded.
            fs::remove_dir_all(&target).map_err(|e| io(&target, e))?;
        }
        let record = integrity::record(unpacked, &v.sha256)?;
        write_atomic(&id_dir.join(format!("{}.sha256", v.version)), record.as_bytes())?;
        fs::rename(unpacked, &target).map_err(|e| io(&target, e))
    }

    /// Answer the pending install permission prompt for `mod_id`.
    pub fn respond_permission_prompt(&mut self, mod_id: &str, accept: bool) -> Result<PermissionGrant> {
        let Some(prompt) = self.pending_prompt.clone() else {
            return Err(CoreError::new(E_PERMISSION_DENIED, "no permission prompt is pending"));
        };
        if prompt.mod_id != mod_id {
            return Err(CoreError::new(
                E_PERMISSION_DENIED,
                format!("pending permission prompt is for '{}', not '{mod_id}'", prompt.mod_id),
            ));
        }
        let mut grant = PermissionGrant {
            granted: accept,
            permissions: prompt.permissions.clone(),
            is_unsafe: prompt.is_unsafe,
            builds: vec![Build { version: prompt.version.clone(), sha256: prompt.sha256.clone() }],
        };
        // A further yes (or no) adds to what was answered before.
        let earlier = if accept { &self.grants.grants } else { &self.grants.refused };
        let earlier = earlier.get(mod_id).or_else(|| self.grants.grants.get(mod_id));
        if let Some(earlier) = earlier.filter(|g| g.granted == accept) {
            // Native code can do anything, so its earlier builds stay covered.
            // Other mods get what was asked this time, not the sum of all times.
            if accept && grant.is_unsafe && earlier.is_unsafe {
                for permission in &earlier.permissions {
                    if !grant.permissions.contains(permission) {
                        grant.permissions.push(permission.clone());
                    }
                }
            }
            grant.is_unsafe |= accept && earlier.is_unsafe;
            for build in &earlier.builds {
                if !grant.builds.contains(build) {
                    grant.builds.push(build.clone());
                }
            }
        }
        // Turning down more than is approved keeps what is approved.
        let keeps = !accept && self.grants.grants.get(mod_id).is_some_and(|g| g.granted);
        if keeps {
            self.grants.refused.insert(mod_id.to_string(), grant.clone());
        } else {
            self.grants.refused.remove(mod_id);
            self.grants.grants.insert(mod_id.to_string(), grant.clone());
        }
        self.pending_prompt = None;
        self.save_grants()?;
        Ok(grant)
    }

    /// Install a `.gtmod` package through safe extraction, then run the dev
    /// folder install path so permissions/undeclared-use checks apply.
    pub fn install_from_package(&mut self, package: &Path) -> Result<InstallResult> {
        let mods_dir = &self.paths.mods_dir;
        fs::create_dir_all(mods_dir).map_err(|e| CoreError::new(E_INSTALL_IO, format!("{}: {e}", mods_dir.display())))?;
        crate::update::check_room_for_file(package, mods_dir)?;
        // By this name `Staging` clears it away after a launcher that was killed.
        let staging = mods_dir.join(format!(".download-{}-package", std::process::id()));
        let _ = fs::remove_dir_all(&staging);
        gtcore::package::unpack_file(package, &staging)?;
        let result = self.install(&staging, true);
        let _ = fs::remove_dir_all(&staging);
        result
    }

    /// The version of `mod_id` the active preset runs, or would run.
    fn running(&self, profile: &ProfileConfig, mod_id: &str) -> Option<&Manifest> {
        match profile.pins.get(mod_id) {
            Some(pin) => self.library.get(mod_id, Some(&pin.version)),
            None if profile.enabled.iter().any(|e| e == mod_id) => self.library.get(mod_id, None),
            None => self.grants.preferred(&self.library, mod_id),
        }
    }

    /// What enabling `mod_id` in the active preset turns on: it and the installed
    /// mods it needs that are off, dependencies first.
    pub fn needed_to_enable(&self, mod_id: &str) -> Result<Vec<Manifest>> {
        let profile = self.active_profile_config()?;
        let (mut seen, mut order) = (BTreeSet::new(), Vec::new());
        self.collect_needed(&profile, mod_id, None, &mut seen, &mut order)?;
        self.refuse_car_twice(&profile, &order)?;
        Ok(order)
    }

    /// Two mods that add a car of one id cannot both be on: refuses `coming` when one of them would.
    fn refuse_car_twice(&self, profile: &ProfileConfig, coming: &[Manifest]) -> Result<()> {
        let mut cars = BTreeMap::new();
        let stays = |id: &&String| coming.iter().all(|m| m.id != **id);
        for m in profile.enabled.iter().filter(stays).filter_map(|id| self.running(profile, id)) {
            cars.extend(car_numbers::new_ids(m).cars.into_iter().map(|car| (car, m)));
        }
        for m in coming {
            for car in car_numbers::new_ids(m).cars {
                if let Some(other) = cars.insert(car.clone(), m) {
                    let (first, second) = (&other.name, &m.name);
                    let message =
                        format!("mods '{first}' and '{second}' both add the car '{car}'; only one of the two can be on");
                    return Err(CoreError::new(E_CAR_ID, message).with_mod(&m.id));
                }
            }
        }
        Ok(())
    }

    fn collect_needed(
        &self,
        profile: &ProfileConfig,
        mod_id: &str,
        needed_by: Option<&str>,
        seen: &mut BTreeSet<String>,
        order: &mut Vec<Manifest>,
    ) -> Result<()> {
        // A cycle stops here and is reported when the preset is resolved.
        if !seen.insert(mod_id.to_string()) {
            return Ok(());
        }
        let manifest = self.running(profile, mod_id).ok_or_else(|| match needed_by {
            None => CoreError::new(E_PROFILE_MOD_MISSING, format!("mod '{mod_id}' is not installed")),
            Some(other) => {
                let message = format!("mod '{other}' needs '{mod_id}', which is not installed");
                CoreError::new(E_DEP_MISSING, message).with_mod(other)
            }
        })?;
        for dep in &manifest.depends {
            if !profile.enabled.contains(dep) && !BUILTIN_MODS.contains(&dep.as_str()) {
                self.collect_needed(profile, dep, Some(mod_id), seen, order)?;
            }
        }
        order.push(manifest.clone());
        Ok(())
    }

    /// Turn on `mod_id` and the installed mods it needs, once all are approved.
    pub fn enable_mod(&mut self, mod_id: &str) -> Result<ProfileConfig> {
        let needed = self.needed_to_enable(mod_id)?;
        for manifest in &needed {
            if !self.require_permission(manifest) {
                return Err(CoreError::new(
                    E_PERMISSION_DENIED,
                    format!("mod '{}' requires permission grant before enabling", manifest.id),
                )
                .with_mod(manifest.id.clone()));
            }
        }
        let mut profile = self.active_profile_config()?;
        for manifest in &needed {
            profile.enable(&manifest.id);
            profile.pins.entry(manifest.id.clone()).or_insert_with(|| pin_of(manifest));
        }
        self.store.save(&profile)?;
        Ok(profile)
    }

    /// The question to put to the player before the active preset may run mod
    /// `mod_id`, or `None` when it is approved. A refusal is asked again here:
    /// the player is asking for the mod.
    pub fn ask_permission(&mut self, mod_id: &str) -> Result<Option<PermissionPrompt>> {
        let profile = self.active_profile_config()?;
        let manifest = self
            .running(&profile, mod_id)
            .ok_or_else(|| CoreError::new(E_PROFILE_MOD_MISSING, format!("mod '{mod_id}' is not installed")))?;
        if self.grants.granted(mod_id, manifest) {
            return Ok(None);
        }
        let prompt = PermissionPrompt::for_mod(manifest);
        self.pending_prompt = Some(prompt.clone());
        Ok(Some(prompt))
    }

    pub fn disable_mod(&mut self, mod_id: &str) -> Result<ProfileConfig> {
        let mut profile = self.active_profile_config()?;
        profile.disable(mod_id);
        self.store.save(&profile)?;
        Ok(profile)
    }

    pub fn move_mod(&mut self, mod_id: &str, delta: isize) -> Result<ProfileConfig> {
        let mut profile = self.active_profile_config()?;
        profile.move_mod(mod_id, delta)?;
        self.store.save(&profile)?;
        Ok(profile)
    }

    pub fn launch_plan(&mut self) -> Result<LaunchPlan> {
        self.plan(true, &[])
    }

    /// `disc_left`: why the mods with a `[disc]` that have no converted files have none; without a reason here, no
    /// image was picked.
    fn plan(&mut self, with_mods: bool, disc_left: &[LeftOut]) -> Result<LaunchPlan> {
        // The game's own Options screen writes the file too.
        self.settings = Settings::load_or_default(&self.paths.state_dir.join("settings.json"), self.lock.is_some())?;
        let mut profile = self.active_profile_config()?;
        let preset = profile.clone();
        // Decided by the preset as it is: its save stays the one the game uses.
        let modded_save = !profile.enabled.is_empty();
        if !with_mods {
            profile.enabled.clear();
            profile.order.clear();
            profile.pins.clear();
        }
        let name = |id: &str| self.library.get(id, None).map_or_else(|| id.to_string(), |m| m.name.clone());
        let gone = |id: &&String| self.library.get(id, profile.pins.get(*id).map(|pin| &*pin.version)).is_none();
        let mut left_out: Vec<LeftOut> = profile.enabled.iter().filter(gone).map(|id| LeftOut { mod_id: id.clone(), name: name(id), why: WhyLeftOut::NotInstalled }).collect();
        left_out.iter().for_each(|left| profile.disable(&left.mod_id));
        let mut manifests = select(&profile, &self.library)?;
        // Before the mods that need these are looked at.
        manifests.retain_mut(|manifest| {
            let Some(spec) = &manifest.disc else { return true };
            let made = disc_images::ready(&self.paths.data_root, manifest);
            manifest.converted = made.as_ref().map(|dir| dir.to_string_lossy().replace('\\', "/"));
            if made.is_none() && manifest.check_api().is_ok() {
                let told = disc_left.iter().find(|left| left.mod_id == manifest.id).cloned();
                left_out.push(told.unwrap_or_else(|| LeftOut {
                    mod_id: manifest.id.clone(),
                    name: manifest.name.clone(),
                    why: WhyLeftOut::NoDisc { game: spec.name.clone() },
                }));
                return false;
            }
            true
        });
        left_out.extend(leave_out(&mut manifests, name));
        left_out.iter().for_each(|left| profile.disable(&left.mod_id));
        for manifest in &manifests {
            if !self.require_permission(manifest) {
                return Err(CoreError::new(
                    E_PERMISSION_DENIED,
                    format!("launch blocked: mod '{}' permissions were not granted", manifest.id),
                )
                .with_mod(manifest.id.clone()));
            }
        }
        for manifest in &manifests {
            if let Some(pinned) = profile.pins.get(&manifest.id).and_then(|p| p.sha256.as_deref()) {
                integrity::verify(manifest, pinned, self.lock.is_some())?;
            }
        }
        // The game must never start on a half-swapped save folder. A reader
        // leaves it alone: the other launcher may be in the middle of the swap.
        if self.lock.is_some() {
            recover_saves(&self.save_root(&profile.id)?)?;
        }
        let paths = self.launch_paths()?;
        let mut plan = build_launch_plan(&profile, &manifests, &self.settings, &paths)?;
        plan.left_out = left_out;
        // None of its mods may be left.
        if modded_save {
            let save = save_dir_for(&profile.id, &paths.data_root, &paths.standard_memstick, true)?;
            plan.set_save_dir(&save)?;
        }
        let list = self.mods_list_path(&profile.id);
        write_atomic(&list, &self.mods_list(&preset))?;
        plan.argv.extend(["--mods-list".to_string(), list.to_string_lossy().replace('\\', "/")]);
        Ok(plan)
    }

    fn mods_list_path(&self, preset: &str) -> PathBuf {
        self.paths.data_root.join("profiles").join(preset).join("mods.json")
    }

    /// What the game's Mods page shows: the installed mods, those of the preset first, in load order.
    fn mods_list(&self, profile: &ProfileConfig) -> Vec<u8> {
        let mut ids: Vec<&String> = profile.order.iter().chain(profile.enabled.iter().filter(|id| !profile.order.contains(id))).collect();
        ids.extend(self.library.mods.keys().filter(|id| !profile.enabled.contains(*id)));
        let mods: Vec<serde_json::Value> = ids
            .into_iter()
            .filter(|id| !BUILTIN_MODS.contains(&id.as_str()))
            .filter_map(|id| self.running(profile, id))
            .map(|m| {
                serde_json::json!({
                    "id": m.id, "name": m.name, "version": m.version, "author": m.author,
                    "on": profile.enabled.contains(&m.id),
                    // Only the launcher asks for a permission.
                    "allowed": self.grants.granted(&m.id, m),
                    // The page refuses to switch on a second mod with one of these.
                    "cars": car_numbers::new_ids(m).cars,
                    "areas": gtcore::areas::of_dir(Path::new(&m.root)),
                    "path": m.root.replace('\\', "/"),
                })
            })
            .collect();
        // No mod can be on in the preset of the plain game.
        serde_json::json!({ "preset": profile.name, "plain": profile.id == VANILLA_ID, "mods": mods }).to_string().into_bytes()
    }

    /// The mods the player switched on the game's Mods page, `{"<id>": <on>}`, beside [`Self::mods_list_path`].
    fn take_switches(&mut self) {
        let path = self.mods_list_path(&self.active_profile).with_file_name("mods.wanted.json");
        let Ok(text) = fs::read_to_string(&path) else { return };
        let _ = fs::remove_file(&path);
        for (id, on) in serde_json::from_str::<BTreeMap<String, bool>>(&text).unwrap_or_default() {
            let switched = if on { self.enable_mod(&id) } else { self.disable_mod(&id) };
            if let Err(e) = switched {
                eprintln!("gtlauncher: mod '{id}' was not switched: {e}");
            }
        }
    }

    /// The program that plays the game.
    pub fn game_program(&self) -> Result<PathBuf> {
        Ok(self.launch_paths()?.game.executable)
    }

    /// The files a launch plan is built from.
    pub(crate) fn launch_paths(&self) -> Result<LaunchPaths> {
        let mut game = match &self.paths.game_exe {
            Some(executable) => GameFiles::development(executable)?,
            None => GameFiles::built(&self.paths.data_root)?,
        };
        if let Some(executable) = &self.paths.executable {
            game.executable = executable.into();
        }
        Ok(LaunchPaths {
            data_root: self.paths.data_root.clone(),
            standard_memstick: self.paths.standard_memstick.clone(),
            settings: self.paths.state_dir.join("settings.json"),
            game,
        })
    }

    /// Start the game with the active preset and wait for it.
    pub fn play(&mut self, pads: &dyn PadCtl, window: &dyn WindowCtl) -> Result<PlayOutcome> {
        let preset = self.active_profile.clone();
        loop {
            let plan = self.prepare_play()?;
            plan.left_out.iter().for_each(|left| eprintln!("gtlauncher: left out: {left}"));
            for problem in prepare_launch(&plan, &self.paths.data_root, &Layouts::by_this_program(), &Job::default())? {
                eprintln!("gtlauncher: {} {}: {}", problem.name, problem.livery.unwrap_or_default(), problem.message);
            }
            let helper = crate::build::bundled_builder().unwrap_or_default();
            for problem in trackprep::prepare_launch(&plan, &self.paths.data_root, &helper, &Job::default())? {
                eprintln!("gtlauncher: {} {}: {}", problem.name, problem.id, problem.message);
            }
            let outcome = play(&plan, pads, window)?;
            self.after_play(&preset);
            if outcome != PlayOutcome::Again {
                return Ok(outcome);
            }
        }
    }

    /// The plan of a game about to start.
    pub fn prepare_play(&mut self) -> Result<LaunchPlan> {
        self.prepare(true, &[])
    }

    /// The same for `preset`, whichever is chosen now: a game that starts again plays the one it had.
    pub fn prepare_play_of(&mut self, preset: &str) -> Result<LaunchPlan> {
        self.as_preset(preset, |state| state.prepare(true, &[]))
    }

    /// [`Self::prepare_play_of`] after [`disc_images::prepare`], whose reasons are `disc_left`.
    pub fn prepare_play_after_discs(&mut self, preset: &str, disc_left: &[LeftOut]) -> Result<LaunchPlan> {
        self.as_preset(preset, |state| state.prepare(true, disc_left))
    }

    /// The mods of `preset` that make content from a disc and would be in the game, and prunes what was converted
    /// for mods that are gone.
    pub fn disc_mods(&mut self, preset: &str) -> Result<Vec<Manifest>> {
        if self.lock.is_some() {
            let installed = self.library.mods.keys().map(String::as_str).collect();
            disc_images::prune(&self.paths.data_root, &installed);
        }
        self.as_preset(preset, |state| {
            let mut profile = state.active_profile_config()?;
            let gone: Vec<String> = profile
                .enabled
                .iter()
                .filter(|id| state.library.get(id, profile.pins.get(*id).map(|pin| &*pin.version)).is_none())
                .cloned()
                .collect();
            gone.iter().for_each(|id| profile.disable(id));
            let mut manifests = select(&profile, &state.library)?;
            leave_out(&mut manifests, str::to_string);
            manifests.retain(|manifest| manifest.disc.is_some());
            Ok(manifests)
        })
    }

    /// Runs `work` with `preset` as the active one; the player's choice stays.
    fn as_preset<T>(&mut self, preset: &str, work: impl FnOnce(&mut Self) -> T) -> T {
        let chosen = std::mem::replace(&mut self.active_profile, preset.to_string());
        let done = work(self);
        self.active_profile = chosen;
        done
    }

    /// The active preset with its mods left out and its save kept: after a crash, to tell the
    /// game from a mod.
    pub fn prepare_play_without_mods(&mut self) -> Result<LaunchPlan> {
        self.prepare(false, &[])
    }

    fn prepare(&mut self, with_mods: bool, disc_left: &[LeftOut]) -> Result<LaunchPlan> {
        // The game runs in a folder of its own, so every path it gets must be absolute.
        let absolute = |path: &mut PathBuf| {
            *path = std::path::absolute(&path)
                .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", path.display())))?;
            Ok::<_, CoreError>(())
        };
        absolute(&mut self.paths.state_dir)?;
        absolute(&mut self.paths.mods_dir)?;
        absolute(&mut self.paths.data_root)?;
        absolute(&mut self.paths.standard_memstick)?;
        self.refresh_mods();
        // Of a game whose end the launcher did not see: they count now, not after the next one. A reader leaves them alone.
        if self.lock.is_some() {
            self.take_switches();
        }
        self.plan(with_mods, disc_left)
    }

    /// Read back the settings and the mods of `played`, which the player may have changed in the game.
    /// Another preset may have been chosen in the window meanwhile.
    pub fn after_play(&mut self, played: &str) {
        self.as_preset(played, Self::take_switches);
        let path = self.paths.state_dir.join("settings.json");
        if path.is_file() {
            // The race was run either way: an unreadable file leaves the settings as they were.
            match Settings::load(&path) {
                Ok(settings) => self.settings = settings,
                Err(e) => eprintln!("gtlauncher: settings not read back: {e}"),
            }
        }
    }

    pub fn install_recipe(
        &mut self,
        recipe_path: &Path,
        source_path: &Path,
        mod_id: &str,
    ) -> Result<InstallReport> {
        let text = fs::read_to_string(recipe_path)
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", recipe_path.display())))?;
        let recipe = Recipe::parse_str(&text)?;
        if !valid_profile_id(mod_id) {
            return Err(CoreError::new(E_INSTALL_DENIED, format!("invalid recipe mod id '{mod_id}'")));
        }
        let dest = self
            .paths
            .data_root
            .join("profiles")
            .join(&self.active_profile)
            .join("data")
            .join(mod_id);
        let cache = self.paths.state_dir.join("cache").join("recipes");
        let report = Installer::new().install(&recipe, source_path, &dest, &cache)?;
        self.last_report = Some(report.clone());
        Ok(report)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", parent.display())))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&tmp)
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", tmp.display())))?;
        file.write_all(bytes)
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", tmp.display())))?;
        file.sync_all()
            .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", tmp.display())))?;
    }
    fs::rename(&tmp, path)
        .map_err(|e| CoreError::new(E_LAUNCHER_IO, format!("{}: {e}", path.display())))?;
    Ok(())
}
