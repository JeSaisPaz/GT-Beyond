//! Dependencies and updates. A downloaded package waits in a folder of its own beside the library
//! until it is checked; a preset changes only after its save is backed up.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gtcore::approval::{Keys, approval_text};
use gtcore::archive::{Limits, validate_entry_name};
use gtcore::areas::{self, AREAS};
use gtcore::job::{E_CANCELLED, Job};
use gtcore::launch::{
    BUILTIN_MODS, E_PROFILE_LOCKED, Library, ModPin, ProfileConfig, VANILLA_ID, select,
};
use gtcore::manifest::{compare_versions, is_release_version, is_valid_mod_id};
use gtcore::package::unpack_file_with_job;
use gtcore::resolver::{Clash, find_clashes};
use gtcore::saves::{BACKUPS_KEPT, backup_save};
use gtcore::{
    CoreError, E_DEP_MISSING, E_MANIFEST_FIELD, E_ORDER_CYCLE, E_PACKAGE_SIZE, Manifest, Result,
    resolve, sha256_file_with_job,
};

use crate::integrity::installed_sha;
use crate::setup::{DiskSpace, SpaceProbe, check_room};
use workshop_client::source::{
    E_CHECKSUM, E_MOD_UNAVAILABLE, E_SOURCE, E_SOURCE_TIMEOUT, HttpSource, MAX_PACKAGE_BYTES,
    ModSource, PLAY_UPDATE_DEADLINE, RemoteVersion, interrupted,
};
use crate::state::{LauncherState, PermissionBook, PermissionPrompt};

/// A preset, a share code or a chain of dependencies holds at most this many mods.
pub const MAX_MODS: usize = 64;
/// Most that one operation (add, update, apply) unpacks: a few mods with tracks.
pub const MAX_UNPACKED_BYTES: u64 = 20 << 30;

fn io_err(path: &std::path::Path, e: std::io::Error) -> CoreError {
    CoreError::new(crate::state::E_INSTALL_IO, format!("{}: {e}", path.display()))
}

pub(crate) fn pin_of(manifest: &Manifest) -> ModPin {
    ModPin { version: manifest.version.clone(), sha256: installed_sha(manifest) }
}

/// A mod id that is also a plain folder name on every system.
pub(crate) fn check_id(id: &str) -> Result<()> {
    if is_valid_mod_id(id) && validate_entry_name(id, &Limits::default()).is_ok() {
        return Ok(());
    }
    Err(CoreError::new(E_MANIFEST_FIELD, format!("invalid mod id '{id}'")))
}

pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a source says about mod `id`, before any of it names a file.
pub(crate) fn check_remote(v: &RemoteVersion, id: &str) -> Result<()> {
    if v.id == id && is_release_version(&v.version) && is_sha256(&v.sha256) && v.size <= MAX_PACKAGE_BYTES {
        return Ok(());
    }
    Err(CoreError::new(E_SOURCE, format!("the mod server's description of '{id}' is not accepted"))
        .with_mod(id))
}

/// An update that waits for the player's yes, noted so that it is not unpacked and looked at again before every Play.
#[derive(serde::Serialize, serde::Deserialize)]
struct Waits {
    /// Of the package, and the version it would replace.
    sha256: String,
    from: String,
    asks: Widening,
}

/// Checked, unpacked packages on their way into the library. Dropping it
/// removes what was not installed.
pub(crate) struct Staging {
    dir: PathBuf,
    /// `<id>.gtmod`, a download that was not taken, and `<id>@<sha256>.part`, one that broke off: one of each for a
    /// mod, so that they are not fetched again before every Play.
    kept: PathBuf,
    /// Each with whether the owner of the Workshop has not signed it.
    mods: Vec<(RemoteVersion, Manifest, bool)>,
    /// How much may still be unpacked.
    left: u64,
    space: &'static (dyn SpaceProbe + Sync),
}

impl Staging {
    pub(crate) fn new(mods_dir: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Two may run at once, as the launcher is not held while an update downloads. Any other run's folder was
        // left by a launcher that was killed: only one works on this data at a time.
        let ours = format!(".download-{}-", std::process::id());
        for entry in fs::read_dir(mods_dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".download") && !name.starts_with(&ours) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        let dir = mods_dir.join(format!("{ours}{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
        let kept = mods_dir.join(".kept");
        Ok(Self { dir, kept, mods: Vec::new(), left: MAX_UNPACKED_BYTES, space: &DiskSpace })
    }

    /// Download `v` and check all of it: size, checksum, archive limits, that it
    /// holds the mod it claims to and that it uses no undeclared permission.
    pub(crate) fn fetch(&mut self, src: &dyn ModSource, id: &str, v: &RemoteVersion) -> Result<Manifest> {
        check_remote(v, id)?;
        if let Some((_, manifest, _)) = self.mods.iter().find(|(m, ..)| m == v) {
            return Ok(manifest.clone());
        }
        let number = self.mods.len();
        let package = self.dir.join(format!("{number}.gtmod"));
        let unpacked = self.dir.join(number.to_string());
        let _ = fs::remove_file(&package);
        let _ = fs::remove_dir_all(&unpacked);
        let quiet = Job::default();
        let job = src.job().unwrap_or(&quiet);
        let name = if v.name.is_empty() { id } else { &v.name };
        // An older server does not say what it unpacks to.
        let unpacks = v.unpacked.unwrap_or(v.size);
        let kept = self.kept.join(format!("{id}.gtmod"));
        let here = fs::metadata(&kept).is_ok_and(|m| m.len() == v.size) && {
            check_room(self.space, &self.dir, name, unpacks)?;
            // The same file under two names, where the disk can.
            (fs::hard_link(&kept, &package).is_ok() || fs::copy(&kept, &package).is_ok())
                && sha256_file_with_job(&package, job).is_ok_and(|sha| sha == v.sha256)
        };
        job.check()?;
        if !here {
            let _ = fs::remove_file(&package);
            let part = package.with_extension("part");
            let kept_part = self.kept.join(format!("{id}@{}.part", v.sha256));
            let there = fs::metadata(&kept_part).map_or(0, |m| m.len());
            check_room(self.space, &self.dir, name, v.size.saturating_sub(there).saturating_add(unpacks))?;
            // Taken away, so that no other download writes to it.
            let _ = fs::rename(&kept_part, &part);
            if let Err(e) = src.fetch(v, &package) {
                if interrupted(&e) && part.is_file() && fs::create_dir_all(&self.kept).is_ok() {
                    self.forget_parts(id);
                    let _ = fs::rename(&part, &kept_part);
                }
                return Err(e);
            }
            self.forget_parts(id);
        }
        let size = fs::metadata(&package).map_err(|e| io_err(&package, e))?.len();
        // The size is compared first: a file of the wrong size is never read.
        let damaged = size != v.size
            || !here
                && sha256_file_with_job(&package, job)
                    .map_err(|e| job.check().err().unwrap_or_else(|| io_err(&package, e)))?
                    != v.sha256;
        if damaged {
            let message = format!("the download of '{id}' {} is damaged or was changed", v.version);
            return Err(CoreError::new(E_CHECKSUM, message).with_mod(id));
        }
        // The archive may use what this operation has left, and no more.
        let mut limits = Limits::default();
        let short = self.left < limits.max_track_total;
        limits.max_total_size = limits.max_total_size.min(self.left);
        limits.max_track_total = limits.max_track_total.min(self.left);
        let info = unpack_file_with_job(&package, &unpacked, &limits, job).map_err(|e| {
            if !(short && e.code == E_PACKAGE_SIZE) {
                return e;
            }
            let message = format!(
                "stopped: these mods would unpack to more than the {} GiB allowed at once ({})",
                MAX_UNPACKED_BYTES >> 30,
                e.message
            );
            CoreError::new(E_PACKAGE_SIZE, message).with_mod(id)
        })?;
        for file in &info.files {
            let path = unpacked.join(file);
            let size = fs::metadata(&path).map_err(|e| io_err(&path, e))?.len();
            self.left = self.left.saturating_sub(size);
        }
        let manifest = Manifest::load(&unpacked)?;
        if manifest.id != v.id || manifest.version != v.version {
            let message = format!(
                "the package of '{id}' {} holds '{}' {}",
                v.version, manifest.id, manifest.version
            );
            return Err(CoreError::new(E_SOURCE, message).with_mod(id));
        }
        LauncherState::scan_undeclared_permissions(&manifest)?;
        let unsigned = src.keys().is_some_and(|keys| !signed(keys, src, &package, v, job));
        job.check()?;
        self.mods.push((v.clone(), manifest.clone(), unsigned));
        Ok(manifest)
    }

    /// Whether a manifest that `fetch` returned came without the owner's signature.
    pub(crate) fn unsigned(&self, manifest: &Manifest) -> bool {
        self.mods.iter().any(|(_, m, unsigned)| *unsigned && m.root == manifest.root)
    }

    /// Remove what earlier downloads of `id` left unfinished.
    fn forget_parts(&self, id: &str) {
        for entry in fs::read_dir(&self.kept).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().split_once('@').is_some_and(|(mod_id, _)| mod_id == id) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Keep the package of download `number` for later. Only a shortcut: losing it costs another download.
    fn keep(&self, number: usize) {
        if fs::create_dir_all(&self.kept).is_ok() {
            let kept = self.kept.join(format!("{}.gtmod", self.mods[number].0.id));
            let _ = fs::rename(self.dir.join(format!("{number}.gtmod")), kept);
        }
    }

    /// Passes `result` on. When the server stopped answering on the way, what has arrived is kept: the player asks
    /// again, and the server need not send it twice.
    pub(crate) fn or_keep<T>(&self, result: Result<T>) -> Result<T> {
        if result.as_ref().is_err_and(interrupted) {
            self.keep_all();
        }
        result
    }

    pub(crate) fn keep_all(&self) {
        (0..self.mods.len()).for_each(|number| self.keep(number));
    }

    /// The package checksum of a manifest that `fetch` returned.
    fn sha_of(&self, manifest: &Manifest) -> Option<&str> {
        self.mods.iter().find(|(_, m, _)| m.root == manifest.root).map(|(v, ..)| v.sha256.as_str())
    }

    /// What `<id>.waits` says of the update `v` of the version `from`: the question it waits with.
    fn waiting(&self, v: &RemoteVersion, from: &str) -> Option<Widening> {
        let waits: Waits = serde_json::from_slice(&fs::read(self.kept.join(format!("{}.waits", v.id))).ok()?).ok()?;
        (waits.sha256 == v.sha256 && waits.from == from).then_some(waits.asks)
    }

    /// Only a shortcut: losing it costs another look at the package.
    fn remember(&self, waits: &Waits) {
        if fs::create_dir_all(&self.kept).is_ok()
            && let Ok(text) = serde_json::to_vec(waits)
        {
            let _ = fs::write(self.kept.join(format!("{}.waits", waits.asks.id)), text);
        }
    }

    /// Move the downloads in `take` into the library and keep the packages of
    /// the others. Returns what was installed.
    pub(crate) fn commit(
        self,
        state: &mut LauncherState,
        take: &[Manifest],
    ) -> Result<Vec<RemoteVersion>> {
        let mut installed = Vec::new();
        for (number, (v, manifest, _)) in self.mods.iter().enumerate() {
            if take.iter().any(|m| m.root == manifest.root) {
                state.add_to_library(&self.dir.join(number.to_string()), v)?;
                let _ = fs::remove_file(self.kept.join(format!("{}.gtmod", v.id)));
                let _ = fs::remove_file(self.kept.join(format!("{}.waits", v.id)));
                installed.push(v.clone());
            } else {
                self.keep(number);
            }
        }
        state.refresh_mods();
        Ok(installed)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Whether the owner signed the package `v`, or, for an update the server approved by itself, every file in it that
/// matters. What is signed is worked out from the package here. A warning hangs on it, nothing is refused.
fn signed(keys: &Keys, src: &dyn ModSource, package: &Path, v: &RemoteVersion, job: &Job) -> bool {
    let Ok(scan) = gtcore::scan::scan_package_with_job(package, &Limits::default(), job) else { return false };
    let text = approval_text(&v.id, &v.version, &v.sha256, scan.unsafe_flag);
    v.signature.as_deref().is_some_and(|signature| keys.verify(&text, signature))
        // The server never approves an unsafe mod by itself.
        || !scan.unsafe_flag && src.known(&v.id).is_ok_and(|known| keys.cover(&v.id, &scan.needs_approval, &known))
}

/// Collects a mod and what it needs that a preset lacks, dependencies first.
struct Walk<'a> {
    src: &'a dyn ModSource,
    library: &'a Library,
    grants: &'a PermissionBook,
    enabled: &'a [String],
    staging: &'a mut Staging,
    chain: Vec<String>,
    order: Vec<Manifest>,
}

impl Walk<'_> {
    /// The installed version of `v`, or a checked download of it.
    fn get(&mut self, v: &RemoteVersion) -> Result<Manifest> {
        match self.library.get(&v.id, Some(&v.version)) {
            Some(installed) => Ok(installed.clone()),
            None => self.staging.fetch(self.src, &v.id, v),
        }
    }

    fn visit(&mut self, manifest: Manifest) -> Result<()> {
        self.chain.push(manifest.id.clone());
        for dep in &manifest.depends {
            if let Some(at) = self.chain.iter().position(|id| id == dep) {
                let cycle = self.chain[at..].join(" -> ");
                return Err(CoreError::new(E_ORDER_CYCLE, format!("dependency cycle: {cycle} -> {dep}")));
            }
            if self.order.iter().any(|m| &m.id == dep)
                || self.enabled.contains(dep)
                || BUILTIN_MODS.contains(&dep.as_str())
            {
                continue;
            }
            if self.order.len() + self.chain.len() >= MAX_MODS {
                return Err(CoreError::new(E_SOURCE, format!("'{}' needs too many mods", self.chain[0])));
            }
            let found = match self.grants.preferred(self.library, dep) {
                // The player's own folder: the server has no say in it.
                Some(installed) if installed_sha(installed).is_none() => installed.clone(),
                installed => {
                    check_id(dep)?;
                    let (latest, pulled) = self.src.listing(dep)?;
                    match (installed.filter(|m| !pulled.contains(&m.version)), latest) {
                        (Some(installed), _) => installed.clone(),
                        (None, Some(v)) => {
                            check_remote(&v, dep)?;
                            self.get(&v)?
                        }
                        (None, None) => {
                            let message = format!("mod '{}' needs '{dep}', which is not available", manifest.id);
                            return Err(CoreError::new(E_DEP_MISSING, message).with_mod(&manifest.id));
                        }
                    }
                }
            };
            self.visit(found)?;
        }
        self.chain.pop();
        self.order.push(manifest);
        Ok(())
    }
}

fn closure(
    src: &dyn ModSource,
    (library, grants): (&Library, &PermissionBook),
    enabled: &[String],
    staging: &mut Staging,
    root: &RemoteVersion,
) -> Result<Vec<Manifest>> {
    let mut walk = Walk { src, library, grants, enabled, staging: &mut *staging, chain: Vec::new(), order: Vec::new() };
    let done = walk.get(root).and_then(|root| walk.visit(root)).map(|()| walk.order);
    staging.or_keep(done)
}

pub fn changeable(profile: &ProfileConfig) -> Result<()> {
    if profile.id == VANILLA_ID {
        return Err(CoreError::new(E_PROFILE_LOCKED, "the Vanilla preset cannot be changed; use another preset"));
    }
    Ok(())
}

/// Pin every unpinned mod of every preset to the version it runs now, so that
/// installing a newer one changes nothing by itself.
pub(crate) fn freeze_pins(state: &LauncherState) -> Result<()> {
    for mut profile in state.list_profiles() {
        if profile.id == VANILLA_ID {
            continue;
        }
        let before = profile.pins.len();
        for id in &profile.enabled {
            if !profile.pins.contains_key(id)
                && let Some(manifest) = state.library.get(id, None)
            {
                profile.pins.insert(id.clone(), pin_of(manifest));
            }
        }
        if profile.pins.len() != before {
            state.store.save(&profile)?;
        }
    }
    Ok(())
}

pub(crate) fn backup(state: &LauncherState, preset: &str) -> Result<()> {
    backup_save(&state.save_root(preset)?, &state.backup_dir(preset), BACKUPS_KEPT)?;
    Ok(())
}

/// What `areas.rs` finds in these mods, in the order of [`AREAS`].
fn areas_of<'a>(mods: impl Iterator<Item = &'a Manifest>) -> Vec<String> {
    let found: BTreeSet<String> = mods.flat_map(|m| areas::of_dir(Path::new(&m.root))).collect();
    AREAS.iter().filter(|a| found.contains(**a)).map(|a| a.to_string()).collect()
}

/// A mod about to be installed, and what it changes.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Coming {
    pub id: String,
    pub name: String,
    pub version: String,
    pub areas: Vec<String>,
    /// The Workshop's owner has not signed it.
    pub unsigned: bool,
}

/// The mod in the package file, and what it changes. Nothing is installed.
pub fn plan_file(state: &LauncherState, package: &Path) -> Result<Coming> {
    let staging = Staging::new(&state.paths.mods_dir)?;
    check_room_for_file(package, &staging.dir)?;
    let dir = staging.dir.join("file");
    gtcore::package::unpack_file(package, &dir)?;
    Ok(coming(&Manifest::load(&dir)?))
}

/// Refuses the package file before it is unpacked in `dir` where not even as much is free as it has itself.
pub(crate) fn check_room_for_file(package: &Path, dir: &Path) -> Result<()> {
    let need = fs::metadata(package).map_err(|e| io_err(package, e))?.len();
    let name = package.file_name().unwrap_or_default().to_string_lossy();
    check_room(&DiskSpace, dir, &name, need)
}

fn coming(m: &Manifest) -> Coming {
    Coming {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        areas: areas_of([m].into_iter()),
        unsigned: false,
    }
}

/// Add mod `id` and what it needs to the active preset, at the server's newest versions ([`Addition::install`]).
pub fn add_with_dependencies(
    src: &dyn ModSource,
    state: &mut LauncherState,
    id: &str,
) -> Result<Vec<RemoteVersion>> {
    match UpdateCheck::new(state, &state.active_profile)?.add(src, id)? {
        Some(found) => found.install(state),
        None => Ok(Vec::new()),
    }
}

/// A mod and what it needs, checked and waiting beside the library, in load order.
pub struct Addition {
    check: UpdateCheck,
    staging: Staging,
    order: Vec<Manifest>,
}

impl Addition {
    /// Takes the mods into the library and the preset. Returns what was downloaded, in load order. Permissions are
    /// asked through `pending_prompt`; the launch plan refuses a mod until granted.
    pub fn install(self, state: &mut LauncherState) -> Result<Vec<RemoteVersion>> {
        let Self { check, staging, order } = self;
        if let Err(e) = check.same_library(state).and_then(|()| {
            if state.active_profile_config()? == check.profile { Ok(()) } else { Err(changed()) }
        }) {
            staging.keep_all();
            return Err(e);
        }
        freeze_pins(state)?;
        let downloaded = staging.commit(state, &order)?;
        backup(state, &check.profile.id)?;
        let mut profile = state.active_profile_config()?;
        let mut added = Vec::new();
        for m in &order {
            let Some(installed) = state.library.get(&m.id, Some(&m.version)) else {
                return Err(CoreError::new(crate::state::E_INSTALL_IO, format!("'{}' did not install", m.id)));
            };
            profile.enable(&m.id);
            profile.pins.insert(m.id.clone(), pin_of(installed));
            added.push(installed.clone());
        }
        state.store.save(&profile)?;
        // Stops at the first mod the player has to be asked about.
        let _ = added.iter().all(|m| state.require_permission(m));
        Ok(order
            .iter()
            .filter_map(|m| downloaded.iter().find(|v| v.id == m.id && v.version == m.version).cloned())
            .collect())
    }
}

/// The update that comes before a game, from the server at `url`; the caller starts the game whatever the answer.
pub fn update_before_play(url: &str, state: &mut LauncherState) -> Result<UpdateReport> {
    UpdateCheck::new(state, &state.active_profile)?.download_before_play(url)?.install(state, &[])
}

#[derive(Debug, Default, serde::Serialize)]
pub struct UpdateReport {
    pub updated: Vec<String>,
    /// Mods brought in by these updates that the Workshop's owner has not signed.
    pub unsigned: Vec<String>,
    /// Updates not taken because of a clash.
    pub kept_old: Vec<(String, Clash)>,
    /// Updates waiting for the player's permission.
    pub held: Vec<PermissionPrompt>,
    /// The one of them to ask about now: the one a yes or no applies to.
    pub ask: Option<PermissionPrompt>,
    /// Updates not taken because they change more than the version in use: they wait for the player's yes.
    pub widened: Vec<Widening>,
    /// Mods switched off: the server pulled the version the preset ran, or a mod they need.
    pub pulled: Vec<String>,
    /// Updates not taken for another reason; the old version stays.
    pub failed: Vec<(String, CoreError)>,
    pub offline: bool,
    /// The server took longer than the update before Play waits.
    pub timed_out: bool,
}

/// An update that would change something the version in use does not.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Widening {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Only what is new.
    pub areas: Vec<String>,
}

enum Obstacle {
    Clash(Clash),
    Error(CoreError),
}

/// Why `next` may not replace `now`: a clash that is new, or it stops resolving.
fn obstacle(now: &[Manifest], next: &[Manifest]) -> Option<Obstacle> {
    let before = find_clashes(now).unwrap_or_default();
    match find_clashes(next) {
        Err(e) => return Some(Obstacle::Error(e)),
        Ok(found) => {
            if let Some(clash) = found.into_iter().find(|c| !before.contains(c)) {
                return Some(Obstacle::Clash(clash));
            }
        }
    }
    match resolve(next, &[], "") {
        Err(e) if resolve(now, &[], "").is_ok() => Some(Obstacle::Error(e)),
        _ => None,
    }
}

fn replaced(now: &[Manifest], set: &[Manifest]) -> Vec<Manifest> {
    let mut next: Vec<Manifest> = now.iter().filter(|m| set.iter().all(|s| s.id != m.id)).cloned().collect();
    next.extend_from_slice(set);
    next
}

/// A mod with a newer version: its id, and that version with what it newly needs.
type Update = (String, Vec<Manifest>);

/// The updates that can be taken from `current`, and why the others cannot. Some only fit together: all of them
/// are tried, else one by one.
fn fitting(current: &[Manifest], updates: Vec<Update>) -> (Vec<Update>, Vec<(String, Obstacle)>) {
    let all = updates.iter().fold(current.to_vec(), |next, (_, set)| replaced(&next, set));
    let together = obstacle(current, &all).is_none();
    let (mut now, mut taken, mut refused) = (current.to_vec(), Vec::new(), Vec::new());
    for (id, set) in updates {
        let next = replaced(&now, &set);
        if !together && let Some(why) = obstacle(&now, &next) {
            refused.push((id, why));
            continue;
        }
        now = next;
        taken.push((id, set));
    }
    (taken, refused)
}

/// What the update of `id` to `set` would change that the mods it replaces do not, unless the player said yes to
/// that version.
fn widening(current: &[Manifest], id: &str, set: &[Manifest], accepted: &[(String, String)]) -> Option<Widening> {
    let new = set.iter().find(|m| m.id == id)?;
    if accepted.iter().any(|(i, v)| i == id && *v == new.version) {
        return None;
    }
    let before = areas_of(current.iter().filter(|m| set.iter().any(|s| s.id == m.id)));
    let mut areas = areas_of(set.iter());
    areas.retain(|area| !before.contains(area));
    (!areas.is_empty()).then(|| Widening { id: id.to_string(), name: new.name.clone(), version: new.version.clone(), areas })
}

/// Bring the mods of `preset` to the server's newest versions, before Play. An
/// update that cannot be taken leaves the old version in place and says why;
/// `src` of `None`, or an unreachable server, changes nothing. Mods installed
/// from a folder are the player's own and are never replaced.
pub fn update_preset(
    src: Option<&dyn ModSource>,
    state: &mut LauncherState,
    preset: &str,
) -> Result<UpdateReport> {
    update_preset_accepting(src, state, preset, &[])
}

/// [`update_preset`], with the `(id, version)` of the updates that change more and were allowed to.
pub fn update_preset_accepting(
    src: Option<&dyn ModSource>,
    state: &mut LauncherState,
    preset: &str,
    accepted: &[(String, String)],
) -> Result<UpdateReport> {
    let check = UpdateCheck::new(state, preset)?;
    let Some(src) = src else {
        return Ok(UpdateReport { offline: !check.profile.enabled.is_empty(), ..UpdateReport::default() });
    };
    check.download(src)?.install(state, accepted)
}

/// What a download needs to know of the launcher. It is read while the launcher is held; [`Self::download`],
/// [`Self::add`] and `share::fetch_share` then wait for the server without it, and what they return takes it again to
/// install. No file stays open in between.
pub struct UpdateCheck {
    profile: ProfileConfig,
    pub library: Library,
    grants: PermissionBook,
    pub(crate) mods_dir: PathBuf,
}

/// The library or the preset is no longer the one a download was made for.
pub const E_CHANGED: &str = "E_CHANGED";

fn changed() -> CoreError {
    CoreError::new(E_CHANGED, "the mods were changed during the download; try again")
}

/// The updates of a preset, checked and waiting beside the library.
pub struct Downloaded {
    check: UpdateCheck,
    current: Vec<Manifest>,
    staging: Staging,
    updates: Vec<Update>,
    /// The installed versions the server took back.
    pulled: Vec<(String, String)>,
    report: UpdateReport,
}

impl UpdateCheck {
    pub fn new(state: &LauncherState, preset: &str) -> Result<Self> {
        Ok(Self {
            profile: state.store.load(preset)?,
            library: Library { mods: state.library.mods.clone(), errors: Vec::new() },
            grants: state.grants.clone(),
            mods_dir: state.paths.mods_dir.clone(),
        })
    }

    /// Refuses when another mod was installed or removed since.
    pub(crate) fn same_library(&self, state: &LauncherState) -> Result<()> {
        if state.paths.mods_dir == self.mods_dir && state.library.mods == self.library.mods { Ok(()) } else { Err(changed()) }
    }

    /// Downloads and checks mod `id` and what it needs, at the server's newest versions; `None` when the preset has it.
    pub fn add(self, src: &dyn ModSource, id: &str) -> Result<Option<Addition>> {
        check_id(id)?;
        changeable(&self.profile)?;
        if self.profile.enabled.iter().any(|e| e == id) {
            return Ok(None);
        }
        let Some(latest) = src.latest(id)? else {
            return Err(CoreError::new(E_MOD_UNAVAILABLE, format!("the mod server has no mod '{id}'")).with_mod(id));
        };
        check_remote(&latest, id)?;
        let mut staging = Staging::new(&self.mods_dir)?;
        let order = closure(src, (&self.library, &self.grants), &self.profile.enabled, &mut staging, &latest)?;
        if self.profile.enabled.len() + order.len() > MAX_MODS {
            return Err(CoreError::new(E_SOURCE, format!("a preset holds at most {MAX_MODS} mods")));
        }
        // Nothing is installed or saved unless the preset can then be started.
        let mut result = select(&self.profile, &self.library)?;
        result.extend_from_slice(&order);
        resolve(&result, &[], "")?;
        Ok(Some(Addition { check: self, staging, order }))
    }

    /// What [`Self::add`] would bring, so that the player can be told first. The downloads are checked and kept for it;
    /// nothing is installed. What each mod changes is worked out from its files, not taken from the server.
    pub fn plan_add(self, src: &dyn ModSource, id: &str) -> Result<Vec<Coming>> {
        let Some(Addition { staging, order, .. }) = self.add(src, id)? else {
            return Ok(Vec::new());
        };
        let coming = order.iter().map(|m| Coming { unsigned: staging.unsigned(m), ..coming(m) }).collect();
        staging.keep_all();
        Ok(coming)
    }

    /// [`Self::download`] from the server at `url`, for at most `PLAY_UPDATE_DEADLINE`.
    pub fn download_before_play(self, url: &str) -> Result<Downloaded> {
        self.download_for_play(&HttpSource::new(url, Job::default())?.deadline(PLAY_UPDATE_DEADLINE))
    }

    /// [`Self::download`] before a game, where no yes can follow: an update known to wait for one is only named again.
    pub fn download_for_play(self, src: &dyn ModSource) -> Result<Downloaded> {
        self.gather(src, true)
    }

    /// Asks about every mod first, so that a pull is heard however long the updates take, and then gets the updates,
    /// the smallest first. When the server stops answering, what has arrived until then is used.
    pub fn download(self, src: &dyn ModSource) -> Result<Downloaded> {
        self.gather(src, false)
    }

    fn gather(self, src: &dyn ModSource, for_play: bool) -> Result<Downloaded> {
        let current = select(&self.profile, &self.library)?;
        let mut staging = Staging::new(&self.mods_dir)?;
        let (mut report, mut pulled) = (UpdateReport::default(), Vec::new());
        let mut wanted = Vec::new();
        for (at, old) in current.iter().enumerate().filter(|(_, old)| installed_sha(old).is_some()) {
            let found = src.listing(&old.id).and_then(|(latest, gone)| {
                if gone.contains(&old.version) {
                    pulled.push((old.id.clone(), old.version.clone()));
                }
                latest.map_or(Ok(None), |v| check_remote(&v, &old.id).map(|()| Some(v)))
            });
            match found {
                Ok(Some(v)) if compare_versions(&v.version, &old.version).is_gt() => {
                    match staging.waiting(&v, &old.version).filter(|_| for_play) {
                        Some(asks) => report.widened.push(asks),
                        None => wanted.push((at, v)),
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    if note(&mut report, &old.id, e)? {
                        wanted.clear();
                        break;
                    }
                }
            }
        }
        wanted.sort_by_key(|(_, v)| v.size);
        // Each with where its mod stands in the preset.
        let mut updates: Vec<(usize, Update)> = Vec::new();
        for (at, v) in wanted {
            match closure(src, (&self.library, &self.grants), &self.profile.enabled, &mut staging, &v) {
                Ok(set) => updates.push((at, (v.id, set))),
                Err(e) => {
                    if note(&mut report, &v.id, e)? {
                        break;
                    }
                }
            }
        }
        updates.sort_by_key(|(at, _)| *at);
        let updates = updates.into_iter().map(|(_, update)| update).collect();
        Ok(Downloaded { check: self, current, staging, updates, pulled, report })
    }
}

/// Notes in `report` why mod `id` has no update, and says whether the server has to be left alone now.
fn note(report: &mut UpdateReport, id: &str, e: CoreError) -> Result<bool> {
    if e.code == E_CANCELLED {
        return Err(e);
    }
    let stop = interrupted(&e);
    if stop {
        report.offline = true;
        report.timed_out = e.code == E_SOURCE_TIMEOUT;
    } else {
        report.failed.push((id.to_string(), e));
    }
    Ok(stop)
}

/// Turns off the mods of `preset` that still run a pulled version, and those that need them.
fn switch_off(state: &mut LauncherState, preset: &str, pulled: &[(String, String)]) -> Result<Vec<String>> {
    if pulled.is_empty() {
        return Ok(Vec::new());
    }
    let mut profile = state.store.load(preset)?;
    let running = select(&profile, &state.library)?;
    let mut off: Vec<String> = running
        .iter()
        .filter(|m| pulled.iter().any(|(id, version)| *id == m.id && *version == m.version))
        .map(|m| m.id.clone())
        .collect();
    while let Some(m) = running.iter().find(|m| !off.contains(&m.id) && m.depends.iter().any(|d| off.contains(d))) {
        off.push(m.id.clone());
    }
    for id in &off {
        profile.disable(id);
    }
    if !off.is_empty() {
        state.store.save(&profile)?;
    }
    Ok(off)
}

impl Downloaded {
    /// Takes the updates into the library and the preset. When the player has changed one of the two since, the
    /// downloads are only kept for the next time; what the server took back is switched off all the same.
    pub fn install(self, state: &mut LauncherState, accepted: &[(String, String)]) -> Result<UpdateReport> {
        let (preset, pulled) = (self.check.profile.id.clone(), self.pulled.clone());
        let now = state.store.load(&preset)?;
        let same = now == self.check.profile
            && state.paths.mods_dir == self.check.mods_dir
            && select(&now, &state.library).is_ok_and(|mods| mods == self.current);
        let mut report = if same {
            self.take(state, &preset, accepted)?
        } else {
            self.staging.commit(state, &[])?;
            self.report
        };
        report.pulled = switch_off(state, &preset, &pulled)?;
        Ok(report)
    }

    fn take(self, state: &mut LauncherState, preset: &str, accepted: &[(String, String)]) -> Result<UpdateReport> {
        let Self { mut current, staging, mut updates, mut report, .. } = self;
        if updates.is_empty() {
            return Ok(report);
        }
        let mut ask = None;
        updates.retain(|(_, set)| {
            let mut approved = true;
            for m in set {
                let sha = staging.sha_of(m).map(str::to_string).or_else(|| installed_sha(m));
                if state.grants.granted_build(&m.id, m, sha.as_deref()) {
                    continue;
                }
                approved = false;
                if ask.is_none() && !state.grants.denied_build(&m.id, m, sha.as_deref()) {
                    ask = Some(PermissionPrompt::for_build(m, sha.clone()));
                }
                report.held.push(PermissionPrompt::for_build(m, sha));
            }
            approved
        });
        if ask.is_some() {
            report.ask.clone_from(&ask);
            state.pending_prompt = ask;
        }
        let (mut taken, mut refused) = fitting(&current, updates);
        // An update that does more than the player has had until now waits until they have been told. Only one that
        // could be taken is asked about.
        for (id, set) in &taken {
            let Some(asks) = widening(&current, id, set, accepted) else { continue };
            let sha = set.iter().find(|m| m.id == *id).and_then(|m| staging.sha_of(m));
            let from = current.iter().find(|m| m.id == *id);
            if let (Some(sha), Some(from)) = (sha, from) {
                staging.remember(&Waits { sha256: sha.to_string(), from: from.version.clone(), asks: asks.clone() });
            }
            report.widened.push(asks);
        }
        if !report.widened.is_empty() {
            taken.retain(|(id, _)| report.widened.iter().all(|w| w.id != *id));
            // What is left may have fitted only together with one that waits.
            let (still, more) = fitting(&current, taken);
            taken = still;
            refused.extend(more);
        }
        for (id, why) in refused {
            match why {
                Obstacle::Clash(clash) => report.kept_old.push((id, clash)),
                Obstacle::Error(e) => report.failed.push((id, e)),
            }
        }
        let mut changed = Vec::new();
        for (id, set) in taken {
            current = replaced(&current, &set);
            changed.extend(set);
            report.updated.push(id);
        }
        // No backup, no update.
        if !changed.is_empty()
            && let Err(e) = backup(state, preset)
        {
            report.failed.extend(report.updated.drain(..).map(|id| (id, e.clone())));
            changed.clear();
        }
        if changed.is_empty() {
            // Nothing enters the library; the downloads are kept for later.
            staging.commit(state, &[])?;
            return Ok(report);
        }
        freeze_pins(state)?;
        report.unsigned = changed.iter().filter(|m| staging.unsigned(m)).map(|m| m.id.clone()).collect();
        staging.commit(state, &changed)?;
        let mut profile = state.store.load(preset)?;
        for m in &changed {
            let installed = state.library.get(&m.id, Some(&m.version)).ok_or_else(|| {
                CoreError::new(crate::state::E_INSTALL_IO, format!("'{}' did not install", m.id))
            })?;
            profile.enable(&m.id);
            profile.pins.insert(m.id.clone(), pin_of(installed));
        }
        state.store.save(&profile)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use gtcore::sha256_hex;

    /// Serves packages from a folder.
    struct Folder(PathBuf);

    impl ModSource for Folder {
        fn latest(&self, _: &str) -> Result<Option<RemoteVersion>> {
            Ok(None)
        }
        fn exact(&self, _: &str, _: &str) -> Result<Option<RemoteVersion>> {
            Ok(None)
        }
        fn fetch(&self, v: &RemoteVersion, to: &std::path::Path) -> Result<()> {
            fs::copy(self.0.join(&v.id), to).map(drop).map_err(|e| io_err(to, e))
        }
    }

    #[test]
    fn one_operation_stops_at_its_unpack_limit() {
        let root = std::env::temp_dir().join(format!("gtlauncher-budget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let remote: Vec<RemoteVersion> = ["a", "b"]
            .into_iter()
            .map(|id| {
                let dir = root.join(format!("src-{id}"));
                fs::create_dir_all(dir.join("build/adc")).unwrap();
                let toml = format!(
                    "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"{}\"\napi = \"^1\"\n",
                    gtcore::GAME_ID
                );
                fs::write(dir.join("mod.toml"), toml).unwrap();
                // 1000 bytes that do not compress to nothing.
                let data: Vec<u8> = (0..1000u32).map(|n| (n * n % 251) as u8).collect();
                fs::write(dir.join("data.bin"), data).unwrap();
                let package = root.join(id);
                gtcore::package::pack_dir(&dir, &package).unwrap();
                let bytes = fs::read(&package).unwrap();
                RemoteVersion {
                    id: id.into(),
                    version: "1.0.0".into(),
                    sha256: sha256_hex(&bytes),
                    size: bytes.len() as u64,
                    ..Default::default()
                }
            })
            .collect();
        assert_eq!(MAX_UNPACKED_BYTES, 20 << 30);
        let dir = root.join("staging");
        fs::create_dir_all(&dir).unwrap();
        // Room for one of the two.
        let kept = root.join("kept");
        let mut staging = Staging { dir, kept, mods: Vec::new(), left: 1500, space: &DiskSpace };
        let source = Folder(root.clone());
        staging.fetch(&source, "a", &remote[0]).unwrap();
        assert!(staging.left < 500, "{}", staging.left);
        let error = staging.fetch(&source, "b", &remote[1]).unwrap_err();
        assert_eq!(error.code, E_PACKAGE_SIZE);
        assert!(error.message.contains("20 GiB"), "{error}");
        assert_eq!(staging.mods.len(), 1);
        assert!(!staging.dir.join("1").exists(), "nothing of the second mod stays unpacked");

        // No room: said with both numbers, and nothing is asked of the server.
        struct Free(u64);
        impl SpaceProbe for Free {
            fn free(&self, _: &Path) -> Result<u64> {
                Ok(self.0)
            }
        }
        staging.left = MAX_UNPACKED_BYTES;
        let large = RemoteVersion { size: 4 << 30, unpacked: Some(5 << 30), name: "Harbour".into(), ..remote[1].clone() };
        staging.space = &Free(9_640_000_000);
        let error = staging.fetch(&source, "b", &large).unwrap_err();
        assert_eq!(error.code, crate::setup::E_NO_ROOM);
        assert_eq!(error.message, "'Harbour' needs 9.7 GB on this disk, and 9.6 GB are free");
        assert!(!staging.dir.join("1.gtmod").exists());
        // What has arrived of it before need not come again.
        fs::create_dir_all(&staging.kept).unwrap();
        fs::write(staging.kept.join(format!("b@{}.part", large.sha256)), vec![0; 40_000_000]).unwrap();
        assert_eq!(staging.fetch(&source, "b", &large).unwrap_err().code, E_CHECKSUM);
        drop(staging);
        let _ = fs::remove_dir_all(root);
    }
}
