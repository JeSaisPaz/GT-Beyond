//! First start: copy what GT Beyond needs from the disc image into the data folder, then convert
//! what the build and the screens read from it.
//!
//! Every copied file is written as `*.part`, checked and only then renamed, so a final name holds a
//! whole, right file. A rerun hashes what is there and copies only the rest:
//! a cancel, a kill, a full disk or a removed ISO costs at most the file in hand.
//!
//! The caller holds the data folder's lock ([`crate::lock::lock_data_dir`]).

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use gtcore::art::{Lang, Vol, extract_art};
use gtcore::converters::iso_lookup;
use gtcore::disc::{Content, DiscFile, REQUIRED_FILES, holds_program};
use gtcore::job::Job;
use gtcore::{CoreError, Result};
use serde::{Deserialize, Serialize};
use crate::build::current_build;
use sha2::{Digest, Sha256};

pub const E_SETUP_SPACE: &str = "E_SETUP_SPACE";
/// A mod does not fit on the disk.
pub const E_NO_ROOM: &str = "E_NO_ROOM";
pub const E_SETUP_ISO_MISSING: &str = "E_SETUP_ISO_MISSING";
pub const E_SETUP_ISO_DAMAGED: &str = "E_SETUP_ISO_DAMAGED";
pub const E_SETUP_IO: &str = "E_SETUP_IO";
pub const SETUP_SCHEMA: &str = "gt.setup.v1";

/// Free space asked for before the copy: the data (1.1 GB), the disc's art and the build.
const MIN_FREE: u64 = 4 << 30;

/// Copied besides the files the disc check reads: the game's pictures and two libraries. A release of the
/// game may have its own; the game runs without them.
const EXTRA_FILES: &[DiscFile] = &[
    DiscFile { path: "ICON0.PNG", size: 4_019, content: Content::Any },
    DiscFile { path: "PIC1.PNG", size: 49_428, content: Content::Any },
    DiscFile { path: "USRDIR/MODULE/LIBFONT.PRX", size: 20_720, content: Content::Any },
    DiscFile { path: "USRDIR/MODULE/LIBSUPPREACC.PRX", size: 19_408, content: Content::Any },
];

/// Everything the setup copies from the right disc.
pub fn setup_files() -> Vec<DiscFile> {
    [REQUIRED_FILES, EXTRA_FILES].concat()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Copy,
    Art,
    Build,
    SaveImport,
    Done,
}

/// `<data>/setup.json`: how far the first start is, so the next start continues it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupState {
    pub schema: String,
    pub stage: Stage,
    /// The disc image being copied; `None` when its path cannot be written as text.
    pub iso: Option<PathBuf>,
    /// The first start was over and a newer release is building the game again.
    #[serde(default)]
    pub updating: bool,
}

impl SetupState {
    /// `None` before the first setup.
    pub fn load(data: &Path) -> Result<Option<Self>> {
        let path = data.join("setup.json");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(&path, e)),
        };
        let bad = |why: String| CoreError::new(E_SETUP_IO, format!("{}: {why}", path.display()));
        let state: Self = serde_json::from_str(&text).map_err(|e| bad(e.to_string()))?;
        if state.schema != SETUP_SCHEMA {
            return Err(bad(format!("unknown schema '{}'", state.schema)));
        }
        Ok(Some(state))
    }

    pub fn save(&self, data: &Path) -> Result<()> {
        let path = data.join("setup.json");
        let part = data.join("setup.json.part");
        let text = serde_json::to_string_pretty(self).map_err(|e| CoreError::new(E_SETUP_IO, e.to_string()))?;
        File::create(&part)
            .and_then(|mut file| file.write_all(text.as_bytes()).and_then(|()| file.sync_all()))
            .and_then(|()| fs::rename(&part, &path))
            .map_err(|e| io_error(&path, e))
    }
}

pub trait SpaceProbe {
    fn free(&self, dir: &Path) -> Result<u64>;
}

/// The real free space of the disk `dir` is on.
pub struct DiskSpace;

impl SpaceProbe for DiskSpace {
    fn free(&self, dir: &Path) -> Result<u64> {
        fs4::available_space(dir).map_err(|e| io_error(dir, e))
    }
}

/// Refuses mod `name` before its `need` bytes are written, with how much it needs and how much is free.
pub fn check_room(space: &dyn SpaceProbe, dir: &Path, name: &str, need: u64) -> Result<()> {
    let free = space.free(dir)?;
    if need <= free {
        return Ok(());
    }
    // Rounded so that the two never look the same.
    let (need, free) = (need.div_ceil(100_000_000) as f64 / 10.0, (free / 100_000_000) as f64 / 10.0);
    Err(CoreError::new(E_NO_ROOM, format!("'{name}' needs {need:.1} GB on this disk, and {free:.1} GB are free")))
}

fn io_error(path: &Path, e: io::Error) -> CoreError {
    let full = matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded);
    CoreError::new(if full { E_SETUP_SPACE } else { E_SETUP_IO }, format!("{}: {e}", path.display()))
}

/// Copy `files` (paths under `PSP_GAME/`) from `iso` to `<data>/disc/PSP_GAME/`, skipping those
/// already there and right. `job` counts bytes.
pub fn copy_disc(iso: &Path, data: &Path, files: &[DiscFile], space: &dyn SpaceProbe, job: &Job) -> Result<()> {
    job.check()?;
    fs::create_dir_all(data).map_err(|e| io_error(data, e))?;
    let root = data.join("disc").join("PSP_GAME");
    let total = files.iter().map(|f| f.size).sum();
    let mut done = 0;
    let mut missing = Vec::new();
    for file in files {
        if !holds(&root.join(file.path), file, job, &mut done, total)? {
            missing.push(file);
        }
    }

    // A broken setup.json counts as none: the files themselves say what is copied.
    let before = SetupState::load(data).ok().flatten();
    let reached = before.as_ref().map(|s| s.stage).filter(|&s| s != Stage::Copy);
    // With nothing to read, the path given is unchecked: the recorded one stays.
    let iso_read = if missing.is_empty() {
        before.and_then(|s| s.iso)
    } else {
        std::path::absolute(iso).ok().filter(|p| p.to_str().is_some())
    };
    let mut state = SetupState { schema: SETUP_SCHEMA.to_string(), stage: Stage::Copy, iso: iso_read, updating: false };
    if !missing.is_empty() {
        let mut source = File::open(iso)
            .map_err(|e| CoreError::new(E_SETUP_ISO_MISSING, format!("{}: {e}", iso.display())))?;
        // The big volume goes with art and build still ahead, less what is already copied; a
        // small file repaired later needs its own room only.
        let need = if missing.iter().any(|f| f.path == "USRDIR/GT.VOL") {
            MIN_FREE.saturating_sub(done)
        } else {
            missing.iter().map(|f| f.size).sum()
        };
        let free = space.free(data)?;
        if free < need {
            return Err(CoreError::new(
                E_SETUP_SPACE,
                format!("{}: {} MB free, {} MB needed", data.display(), free >> 20, need >> 20),
            ));
        }
        state.save(data)?;
        for &file in &missing {
            copy_file(&mut source, iso, &root, file, job, &mut done, total)?;
        }
    }
    // A later stage stays, unless a file had to be copied again.
    state.stage = reached.filter(|_| missing.is_empty()).unwrap_or(Stage::Art);
    state.save(data)
}

/// Stage Art: the tables and texts the build reads, then the art the launcher shows. A rerun
/// continues, and the stage moves to `Build` only when both are done.
pub fn convert_art(data: &Path, lang: Lang, job: &Job) -> Result<()> {
    let disc = data.join("disc");
    // The unpack takes a moment beside the conversion, so only the conversion is reported.
    let silent = Job::with_cancel(job.cancel.clone(), |_, _| {});
    let mut vol = Vol::open(&disc.join("PSP_GAME/USRDIR/GT.VOL"))?;
    vol.unpack(&["specdb/", "textdata/"], &data.join("game/extracted/vol"), &silent)?;
    extract_art(&disc, &data.join("art"), lang, job)?;
    advance(data, Stage::Art, Stage::Build)
}

/// Writes down that the step of `from` is done; another stage is left as it is.
pub fn advance(data: &Path, from: Stage, to: Stage) -> Result<()> {
    match SetupState::load(data)? {
        Some(state) if state.stage == from => SetupState { stage: to, ..state }.save(data),
        _ => Ok(()),
    }
}

/// After an update the game an older release built is still there, and the first start is over: it
/// goes back to the build, which [`finish_build`] ends where it was.
pub fn rebuild_after_update(data: &Path, builder_version: &str) -> Result<()> {
    match SetupState::load(data)? {
        Some(state) if state.stage == Stage::Done && current_build(&data.join("build"), builder_version).is_none() => {
            SetupState { stage: Stage::Build, updating: true, ..state }.save(data)
        }
        _ => Ok(()),
    }
}

/// The build of the window's first start, or of an update, is done.
pub fn finish_build(data: &Path) -> Result<()> {
    match SetupState::load(data)? {
        Some(state) if state.stage == Stage::Build => {
            let stage = if state.updating { Stage::Done } else { Stage::SaveImport };
            SetupState { stage, updating: false, ..state }.save(data)
        }
        _ => Ok(()),
    }
}

/// Whether `path` already is `file`.
fn holds(path: &Path, file: &DiscFile, job: &Job, done: &mut u64, total: u64) -> Result<bool> {
    let Some(size) = fs::metadata(path).ok().map(|m| m.len()).filter(|&size| file.fits(size)) else {
        return Ok(false);
    };
    let Ok(mut existing) = File::open(path) else {
        return Ok(false);
    };
    let mut after = *done;
    let digest = hash(&mut existing, size, job, &mut after, total, |_| Ok(()))?;
    let right = is_right(file, path, digest.as_deref());
    if right {
        *done = after;
    }
    Ok(right)
}

/// Whether the whole file at `path`, of this SHA-256, is `file`.
fn is_right(file: &DiscFile, path: &Path, digest: Option<&str>) -> bool {
    digest.is_some_and(|digest| match file.content {
        Content::Exact(sha256) => digest == sha256,
        Content::Program(sha256) => fs::read(path).is_ok_and(|bytes| holds_program(&bytes, sha256)),
        Content::Any => true,
    })
}

fn copy_file(
    source: &mut File,
    iso: &Path,
    root: &Path,
    file: &DiscFile,
    job: &Job,
    done: &mut u64,
    total: u64,
) -> Result<()> {
    // The image can vanish under us (a pulled USB stick); anything else unreadable is the image.
    let unreadable = || {
        if iso.exists() {
            let message = format!("PSP_GAME/{} does not match the original: wrong or damaged disc image", file.path);
            CoreError::new(E_SETUP_ISO_DAMAGED, message)
        } else {
            CoreError::new(E_SETUP_ISO_MISSING, format!("{}: the disc image is gone", iso.display()))
        }
    };
    let (extent, length) = iso_lookup(source, &format!("PSP_GAME/{}", file.path)).map_err(|_| unreadable())?;
    if !file.fits(length as u64) || source.seek(SeekFrom::Start(extent * 2048)).is_err() {
        return Err(unreadable());
    }
    let dest = root.join(file.path);
    let mut part = dest.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut write = || -> Result<()> {
        let folder = dest.parent().unwrap_or(root);
        fs::create_dir_all(folder).map_err(|e| io_error(folder, e))?;
        let mut out = File::create(&part).map_err(|e| io_error(&part, e))?;
        let digest = hash(source, length as u64, job, done, total, |bytes| {
            out.write_all(bytes).map_err(|e| io_error(&part, e))
        })?;
        if !is_right(file, &part, digest.as_deref()) {
            return Err(unreadable());
        }
        out.sync_all().map_err(|e| io_error(&part, e))?;
        fs::rename(&part, &dest).map_err(|e| io_error(&dest, e))
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })
}

/// The SHA-256 of the next `size` bytes of `from`, each piece passed to `out` on the way.
/// `None` when `from` cannot give that many.
fn hash(
    from: &mut File,
    size: u64,
    job: &Job,
    done: &mut u64,
    total: u64,
    mut out: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Option<String>> {
    let mut chunk = vec![0u8; 1 << 20];
    let mut hasher = Sha256::new();
    let mut left = size;
    while left > 0 {
        job.check()?;
        let part = &mut chunk[..left.min(1 << 20) as usize];
        if from.read_exact(part).is_err() {
            return Ok(None);
        }
        out(part)?;
        hasher.update(&*part);
        left -= part.len() as u64;
        *done += part.len() as u64;
        job.report(*done, total);
    }
    Ok(Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}
