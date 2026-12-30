//! Content from a disc image the player picks (`docs/specs/2026-12-30-disc-images-design.md`): which mods of a
//! preset need converting, the question for the image, the converter run in the box, and where the results lie:
//! `<data>/converted/<mod>/<key>/`, a folder with `tracks/`, `pictures/` and `sounds/` as a mod has them, written
//! aside and renamed when complete. A new converter or box, or a version of the disc that the mod no longer lists,
//! converts again; nothing else needs the image.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use discbox::{Folder, IsoDisc, Limits, Makes, code};
use gtcore::disc_image::{self, DiscImage};
use gtcore::job::Job;
use gtcore::launch::{LeftOut, WhyLeftOut};
use gtcore::manifest::{DiscSpec, MAX_CONVERTER_BYTES};
use gtcore::{CoreError, Manifest, Result, sha256_hex};
use serde::{Deserialize, Serialize};

use crate::setup::SpaceProbe;

pub const FOLDER: &str = "converted";
/// Counts up when the box or the launcher's writing of its results gives other files from the same input.
const BOX: u32 = 1;
const E_IO: &str = code::IO;
/// The converter's results are not what the game could use.
pub const E_OUTPUT: &str = code::OUTPUT;

/// Where the images lie that the player picked, by game.
const IMAGES: &str = "discs.json";
const FAILED: &str = "failed.json";
/// What the player is asked: where the image of a game lies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub game: String,
    pub name: String,
    /// The names of the mods that need it.
    pub mods: Vec<String>,
    /// Megabytes the conversions may write.
    pub space: u64,
    /// Why the image named before would not do: an `E_DISC_*` code.
    pub problem: Option<String>,
}

/// What the player has answered since he pressed Play.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Answers {
    /// The image he picked for a game.
    pub picked: BTreeMap<String, String>,
    /// Games he plays without.
    pub without: Vec<String>,
    /// Mods of the last answer that are to be tried again: their failures and, of an unknown disc, the image
    /// remembered for their game are forgotten.
    pub retry: Vec<LeftOut>,
}

pub enum Prepared {
    Ask(Question),
    /// Each mod with a `[disc]` has its files ([`ready`]) or is named here with why not.
    Ready {
        left_out: Vec<LeftOut>,
    },
}

/// How converters run: in a helper of its own, or (tests) in this process.
pub enum Runner {
    Apart(discbox::Helper),
    Here,
}

impl Runner {
    /// The helper is the game's builder beside this program. Not this program itself: on Windows it needs a DLL of
    /// its folder, and a helper in an AppContainer cannot load one.
    pub fn by_this_program() -> Self {
        Self::Apart(discbox::Helper {
            // Without it nothing converts, and each mod says so.
            program: crate::build::bundled_builder().unwrap_or_default(),
            mode: discbox::HELPER_MODE.into(),
            container: "GTBeyond.Converter".into(),
        })
    }
}

/// A job for one mod's conversion, and the flag its Cancel sets.
pub type Jobs<'a> = dyn FnMut(&str) -> (Job, Arc<AtomicBool>) + 'a;

/// Which converter, in which box, made the files from which disc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Attempt {
    converter: String,
    #[serde(rename = "box")]
    box_version: u32,
    part: String,
}

impl Attempt {
    fn key(&self) -> String {
        sha256_hex(format!("{}\n{}\n{}", self.converter, self.box_version, self.part).as_bytes())
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Failure {
    #[serde(flatten)]
    attempt: Attempt,
    /// What the mod said it would need and make; a change retries the conversion with the same converter.
    space: u64,
    makes: Vec<String>,
    code: String,
    message: String,
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let mut text = String::new();
    File::open(path).ok()?.take(1 << 20).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

fn io_error(path: &Path, e: impl std::fmt::Display) -> CoreError {
    CoreError::new(E_IO, format!("{}: {e}", path.display()))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(|e| io_error(path, e))?;
    let part = path.with_extension("part");
    File::create(&part)
        .and_then(|mut file| file.write_all(text.as_bytes()).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&part, path))
        .map_err(|e| io_error(path, e))
}

fn images(data: &Path) -> BTreeMap<String, String> {
    read_json(&data.join(IMAGES)).unwrap_or_default()
}

fn converter(manifest: &Manifest, spec: &DiscSpec) -> std::result::Result<Vec<u8>, String> {
    let path = Path::new(&manifest.root).join(&spec.converter);
    let meta = fs::symlink_metadata(&path).map_err(|_| format!("the mod has no {}", spec.converter))?;
    if !meta.is_file() || meta.len() > MAX_CONVERTER_BYTES {
        return Err(format!("{} is no file of at most 16 MiB", spec.converter));
    }
    fs::read(&path).map_err(|e| format!("{}: {e}", spec.converter))
}

/// Where the converted files of `manifest` lie, when they were made by its converter of today from a version of
/// the disc it lists. The image is not needed to know.
pub fn ready(data: &Path, manifest: &Manifest) -> Option<PathBuf> {
    let spec = manifest.disc.as_ref()?;
    let dir = data.join(FOLDER).join(&manifest.id);
    let converter = sha256_hex(&converter(manifest, spec).ok()?);
    spec.versions.iter().find_map(|version| {
        let attempt = Attempt {
            converter: converter.clone(),
            box_version: BOX,
            part: version.part.clone(),
        };
        let made = dir.join(attempt.key());
        made.is_dir().then_some(made)
    })
}

struct Todo<'a> {
    manifest: &'a Manifest,
    spec: &'a DiscSpec,
    wasm: Vec<u8>,
    attempt: Attempt,
    image: String,
}

fn left(manifest: &Manifest, why: WhyLeftOut) -> LeftOut {
    LeftOut {
        mod_id: manifest.id.clone(),
        name: manifest.name.clone(),
        why,
    }
}

fn of_disc(why: &WhyLeftOut) -> bool {
    matches!(
        why,
        WhyLeftOut::NoDisc { .. }
            | WhyLeftOut::UnknownDisc { .. }
            | WhyLeftOut::Convert { .. }
            | WhyLeftOut::DiskFull { .. }
            | WhyLeftOut::ConvertCancelled
    )
}

fn forget(data: &Path, mods: &[Manifest], retry: &[LeftOut]) -> Result<()> {
    let mut remembered = images(data);
    let before = remembered.len();
    for again in retry {
        let Some(manifest) = mods.iter().find(|m| m.id == again.mod_id) else {
            continue;
        };
        let _ = fs::remove_file(data.join(FOLDER).join(&manifest.id).join(FAILED));
        if let (WhyLeftOut::UnknownDisc { .. } | WhyLeftOut::Convert { .. }, Some(spec)) = (&again.why, &manifest.disc) {
            remembered.remove(&spec.game);
        }
    }
    if remembered.len() != before {
        write_json(&data.join(IMAGES), &remembered)?;
    }
    Ok(())
}

/// Converts what the mods of `mods` with a `[disc]` need, or says what to ask the player first. `known`: the mods
/// he was told of and plays without; they are not tried once more. A mod that cannot be converted is left out, and
/// nothing about it stops the start.
pub fn prepare(
    data: &Path,
    mods: &[Manifest],
    answers: &Answers,
    known: &[LeftOut],
    runner: &Runner,
    space: &dyn SpaceProbe,
    jobs: &mut Jobs<'_>,
) -> Result<Prepared> {
    forget(data, mods, &answers.retry)?;
    let mut remembered = images(data);
    let mut seen: BTreeMap<String, gtcore::Result<DiscImage>> = BTreeMap::new();
    let (mut left_out, mut todo) = (Vec::new(), Vec::new());
    let mut question: Option<Question> = None;
    let mut new_images = false;
    for manifest in mods {
        let Some(spec) = &manifest.disc else { continue };
        // Made before: nothing to ask and nothing to do.
        if ready(data, manifest).is_some() {
            continue;
        }
        let wasm = match converter(manifest, spec) {
            Ok(wasm) => wasm,
            Err(message) => {
                let why = WhyLeftOut::Convert {
                    code: discbox::code::MODULE.into(),
                    message,
                };
                left_out.push(left(manifest, why));
                continue;
            }
        };
        let mut attempt = Attempt {
            converter: sha256_hex(&wasm),
            box_version: BOX,
            part: String::new(),
        };
        if let Some(told) = known.iter().find(|k| k.mod_id == manifest.id && of_disc(&k.why)) {
            left_out.push(told.clone());
            continue;
        }
        if answers.without.contains(&spec.game) {
            left_out.push(left(
                manifest,
                WhyLeftOut::NoDisc {
                    game: spec.name.clone(),
                },
            ));
            continue;
        }
        let picked = answers.picked.get(&spec.game);
        let image = picked.or_else(|| remembered.get(&spec.game)).cloned();
        let found = image.as_ref().map(|path| {
            seen.entry(path.clone())
                .or_insert_with(|| disc_image::identify(Path::new(path)))
                .clone()
        });
        let disc = match found {
            Some(Ok(disc)) => disc,
            other => {
                let problem = other.and_then(|found| found.err()).map(|e| e.code);
                match &mut question {
                    Some(q) if q.game == spec.game => {
                        q.mods.push(manifest.name.clone());
                        q.space = q.space.saturating_add(spec.space);
                    }
                    Some(_) => {}
                    None => {
                        question = Some(Question {
                            game: spec.game.clone(),
                            name: spec.name.clone(),
                            mods: vec![manifest.name.clone()],
                            space: spec.space,
                            problem,
                        });
                    }
                }
                continue;
            }
        };
        if !spec.versions.iter().any(|v| v.part == disc.part && v.boot == disc.boot) {
            let why = WhyLeftOut::UnknownDisc {
                title: disc.title(),
                region: disc.region().into(),
                version: disc.version.clone(),
                knows: spec.versions.iter().map(|v| v.label.clone()).collect(),
            };
            left_out.push(left(manifest, why));
            continue;
        }
        let image = image.expect("identified");
        new_images |= remembered.insert(spec.game.clone(), image.clone()).as_ref() != Some(&image);
        attempt.part = disc.part;
        todo.push(Todo {
            manifest,
            spec,
            wasm,
            attempt,
            image,
        });
    }
    // Only images a mod knows are remembered: a wrong one is asked for again.
    if new_images {
        write_json(&data.join(IMAGES), &remembered)?;
    }
    // Nothing is converted before every question is answered.
    if let Some(question) = question {
        return Ok(Prepared::Ask(question));
    }
    for one in todo {
        let dir = data.join(FOLDER).join(&one.manifest.id);
        if let Some(failure) = read_json::<Failure>(&dir.join(FAILED))
            && failure.attempt == one.attempt
            && failure.space == one.spec.space
            && failure.makes == one.spec.makes
        {
            let why = WhyLeftOut::Convert {
                code: failure.code,
                message: failure.message,
            };
            left_out.push(left(one.manifest, why));
            continue;
        }
        if let Err(e) = fs::create_dir_all(&dir) {
            let why = WhyLeftOut::Convert {
                code: E_IO.into(),
                message: io_error(&dir, e).message,
            };
            left_out.push(left(one.manifest, why));
            continue;
        }
        // While it is put together a track lies on the disk twice; check for both and at most 2 GiB beyond.
        let wants = one.spec.space << 20;
        let need = wants.saturating_add(wants.min(2 << 30));
        let free = space.free(&dir)?;
        if free < need {
            let why = WhyLeftOut::DiskFull {
                need: need.div_ceil(1_000_000),
                free: free / 1_000_000,
            };
            left_out.push(left(one.manifest, why));
            continue;
        }
        let (job, cancel) = jobs(&one.manifest.name);
        match convert(&dir, &one, runner, &job, &cancel) {
            Ok(()) => {}
            Err(e) if e.code == discbox::E_CANCELLED => {
                left_out.push(left(one.manifest, WhyLeftOut::ConvertCancelled));
            }
            Err(e) => {
                // A full disk, a drive gone or a helper that would not start says nothing about the converter.
                if ![E_IO, discbox::code::DISC, discbox::code::HELPER].contains(&e.code.as_str()) {
                    let failure = Failure {
                        attempt: one.attempt.clone(),
                        space: one.spec.space,
                        makes: one.spec.makes.clone(),
                        code: e.code.clone(),
                        message: e.message.clone(),
                    };
                    if let Err(e) = write_json(&dir.join(FAILED), &failure) {
                        eprintln!("gt-beyond: {}", e.message);
                    }
                }
                let why = WhyLeftOut::Convert {
                    code: e.code,
                    message: e.message,
                };
                left_out.push(left(one.manifest, why));
            }
        }
    }
    Ok(Prepared::Ready { left_out })
}

/// Runs the converter into `<key>.part` and, when all is well, renames that to `<key>`.
fn convert(dir: &Path, one: &Todo<'_>, runner: &Runner, job: &Job, cancel: &Arc<AtomicBool>) -> Result<()> {
    let key = one.attempt.key();
    let part = dir.join(format!("{key}.part"));
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part).map_err(|e| io_error(&part, e))?;
    let done = (|| {
        let mut disc = IsoDisc::open(Path::new(&one.image))
            .map_err(|e| CoreError::new(discbox::code::DISC, format!("The disc image cannot be read: {e}.")))?;
        let makes = |what: &str| one.spec.makes.iter().any(|m| m == what);
        let limits = Limits::new(
            Makes {
                tracks: makes("tracks"),
                pictures: makes("pictures"),
                sounds: makes("sounds"),
            },
            one.spec.space << 20,
        );
        let mut out = Folder::new(&part, cancel);
        let made = match runner {
            Runner::Apart(helper) => discbox::run_apart(helper, &one.wasm, &mut disc, &mut out, &limits, job)?,
            Runner::Here => discbox::run(&one.wasm, &mut disc, &mut out, &limits, job)?,
        };
        if made.unlocked {
            eprintln!("gt-beyond: the converter of {} ran without the box's full lock", one.manifest.id);
        }
        job.check()?;
        let made = dir.join(&key);
        let _ = fs::remove_dir_all(&made);
        fs::rename(&part, &made).map_err(|e| io_error(&made, e))?;
        Ok(made)
    })();
    match done {
        Ok(made) => {
            // Keep other versions' results: two presets may pin two versions of one mod. Remove half-made folders.
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path == made || !path.is_dir() {
                    continue;
                }
                let key = entry.file_name().to_string_lossy().into_owned();
                // shortcut: old converted versions stay until the mod is uninstalled or the player deletes them;
                // clean up by age if a mod's converter changes often.
                if !(key.len() == 64 && key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
                    let _ = fs::remove_dir_all(path);
                }
            }
            let _ = fs::remove_file(dir.join(FAILED));
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&part);
            Err(e)
        }
    }
}

/// Removes what was converted for mods that are no longer installed.
pub fn prune(data: &Path, installed: &BTreeSet<&str>) {
    for entry in fs::read_dir(data.join(FOLDER)).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|name| !installed.contains(name)) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Bytes that converted files take.
pub fn size(data: &Path) -> u64 {
    fn of(path: &Path) -> u64 {
        let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
        if meta.is_dir() {
            fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| of(&entry.path()))
                .sum()
        } else {
            meta.len()
        }
    }
    of(&data.join(FOLDER))
}

/// Deletes all converted files; the images are asked for again only where one is no longer remembered.
pub fn clear(data: &Path) -> Result<()> {
    let path = data.join(FOLDER);
    match fs::remove_dir_all(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_error(&path, e)),
        _ => Ok(()),
    }
}
