//! The build: unpack the disc's executables, compile every unit of the game's source that is not
//! an object yet, link the game image, put the host beside it and write `build.json`. What it
//! says on stdout is protocol 1.
//!
//! A unit is one file, or many files of a folder compiled together as one (an eighth of the
//! time); files that declare something differently cannot share one, and such a unit is halved.
//! An object is named by the hash of what went into it, so a rerun compiles only what changed,
//! and it gets that name only when its compiler succeeded.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;

use gtcore::art::Vol;
use gtcore::delta;
use gtcore::job::Job;
use gtcore::sha256_hex;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    CoreError, E_BUILD_COMPILER, E_BUILD_DISK_FULL, E_BUILD_INPUT, E_BUILD_INTERNAL, E_BUILD_MEMORY, Result, decrypt,
    process,
};

pub const PROTOCOL: u32 = 1;
const LAUNCH_CONTRACT: u32 = 1;
/// The share of the bar before the first object and after the last one.
const BEFORE: f64 = 0.02;
const COMPILING: f64 = 0.95;
/// What a file costs a compiler besides its own bytes.
const FILE_COST: u64 = 512;

pub struct Options {
    /// Holds `PSP_GAME`.
    pub disc: PathBuf,
    pub out: PathBuf,
    pub jobs: usize,
    pub source: PathBuf,
    pub zig: PathBuf,
    /// An already decrypted EBOOT, instead of unpacking the disc's (development).
    pub eboot: Option<PathBuf>,
}

/// `<source>/source.json`, written by tools/release/make_game_source.py. Paths are relative to
/// the source folder, which every compile and the link run in.
#[derive(Debug, Deserialize)]
pub struct Source {
    /// Changes whenever anything in the folder does.
    pub version: String,
    /// `(the files of one unit, name of their flags)`.
    units: Vec<(Vec<String>, String)>,
    /// `{zig_lib}` stands for the toolchain's `lib` folder.
    flags: BTreeMap<String, Vec<String>>,
    /// For `zig ld.lld`; `{rsp}` is the list of objects and `{out}` the image.
    link: Vec<String>,
    /// Per system: the host's files, its executable first.
    host: BTreeMap<String, Vec<String>>,
}

impl Source {
    pub fn load(folder: &Path) -> Result<Self> {
        let path = folder.join("source.json");
        let bytes = fs::read(&path).map_err(|e| bad_input(format!("{}: {e}", path.display())))?;
        serde_json::from_slice(&bytes).map_err(|e| bad_input(format!("{}: {e}", path.display())))
    }

    /// What `gt-build --version` says and `build.json` records, so another source rebuilds.
    pub fn build_version(&self) -> String {
        format!("{}+{}", env!("CARGO_PKG_VERSION"), self.version.get(..12).unwrap_or(&self.version))
    }
}

/// One line of the protocol. A launcher that cannot be told is gone.
pub fn send(message: &Value) {
    let mut out = io::stdout().lock();
    if writeln!(out, "{message}").and_then(|()| out.flush()).is_err() {
        process::abort();
    }
}

fn phase(id: &str) {
    send(&json!({"type": "phase", "id": id}));
}

fn bad_input(message: impl Into<String>) -> CoreError {
    CoreError::new(E_BUILD_INPUT, message)
}

fn io_error(path: &Path) -> impl Fn(io::Error) -> CoreError {
    move |e| {
        let full = matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded);
        let code = if full { E_BUILD_DISK_FULL } else { E_BUILD_INTERNAL };
        CoreError::new(code, format!("{}: {e}", path.display()))
    }
}

/// What a compiler or linker that failed on `what` means to the player, with its first message.
fn failure(what: &str, status: ExitStatus, stderr: &str) -> CoreError {
    let first = stderr
        .lines()
        .find(|line| line.contains("error:"))
        .or_else(|| stderr.lines().find(|line| !line.trim().is_empty()));
    #[cfg(unix)]
    let killed = std::os::unix::process::ExitStatusExt::signal(&status) == Some(9);
    #[cfg(not(unix))]
    let killed = false;
    let code = if stderr.contains("No space left on device") || stderr.contains("not enough space") {
        E_BUILD_DISK_FULL
    } else if killed || stderr.contains("out of memory") || stderr.contains("annot allocate memory") {
        E_BUILD_MEMORY
    } else {
        E_BUILD_COMPILER
    };
    let message = first.map_or_else(|| format!("{what}: {status}"), |line| format!("{what}: {}", line.trim()));
    CoreError::new(code, message)
}

/// `work` over `items` on `jobs` threads; the first error ends the run.
fn parallel<'a, I: Sync, T: Send>(jobs: usize, items: &'a [I], work: impl Fn(&'a I) -> Result<T> + Sync) -> Result<Vec<T>> {
    let next = AtomicUsize::new(0);
    let failed: Mutex<Option<CoreError>> = Mutex::new(None);
    let results: Mutex<Vec<(usize, T)>> = Mutex::new(Vec::with_capacity(items.len()));
    thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, items.len().max(1)) {
            scope.spawn(|| {
                while failed.lock().unwrap_or_else(PoisonError::into_inner).is_none() {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else { break };
                    match work(item) {
                        Ok(done) => results.lock().unwrap_or_else(PoisonError::into_inner).push((at, done)),
                        Err(e) => {
                            failed.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(error);
    }
    let mut results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    results.sort_unstable_by_key(|(at, _)| *at);
    Ok(results.into_iter().map(|(_, done)| done).collect())
}

/// One hash over everything a unit may include: every header, and every `.c` file that is no unit's own
/// (game_image_glue.c includes race_hooks.c). A change of one compiles everything again.
/// shortcut: no list of which unit reads which file; make one if headers start changing often.
fn included_digest(folder: &Path, compiled: &HashMap<&str, ([u8; 32], u64)>) -> Result<Vec<u8>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(&dir).map_err(io_error(&dir))? {
            let entry = entry.map_err(io_error(&dir))?;
            let path = entry.path();
            if entry.file_type().map_err(io_error(&path))?.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.strip_prefix(folder).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let included = match path.extension().and_then(|e| e.to_str()) {
                Some("h" | "inc" | "hpp") => true,
                Some("c") => !compiled.contains_key(name.as_str()),
                _ => false,
            };
            if included {
                found.push((name, path));
            }
        }
    }
    found.sort_unstable();
    let mut hasher = Sha256::new();
    for (name, path) in found {
        let bytes = fs::read(&path).map_err(io_error(&path))?;
        hasher.update(format!("{name}\0{}\0", bytes.len()));
        hasher.update(&bytes);
    }
    Ok(hasher.finalize().to_vec())
}

/// Whether `path` is a whole ELF64 object: its section table, at the end, is all there. A file a
/// power cut left short or empty is compiled again.
fn whole_object(path: &Path) -> bool {
    let mut header = [0u8; 64];
    let Ok(mut file) = File::open(path) else { return false };
    let (Ok(()), Ok(meta)) = (file.read_exact(&mut header), file.metadata()) else { return false };
    let half = |at: usize| u64::from(u16::from_le_bytes([header[at], header[at + 1]]));
    let table = u64::from_le_bytes(header[40..48].try_into().expect("8 bytes"));
    let sections = half(58) * half(60);
    header.starts_with(b"\x7fELF\x02") && sections > 0 && table.checked_add(sections).is_some_and(|end| end <= meta.len())
}

/// How far the compile is, in source bytes. Sent under its lock, so the fraction never drops.
struct Progress {
    weight: u64,
    files: usize,
    /// Weight done, files done, fraction last sent.
    at: Mutex<(u64, usize, f64)>,
}

impl Progress {
    fn add(&self, weight: u64, files: usize) {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        at.0 += weight;
        at.1 += files;
        let fraction = BEFORE + COMPILING * at.0 as f64 / self.weight.max(1) as f64;
        // A thousandth is all a bar can show.
        if fraction - at.2 >= 0.001 || at.1 == self.files {
            at.2 = fraction;
            send(&json!({"type": "progress", "fraction": fraction, "done": at.1, "total": self.files}));
        }
    }
}

/// Replace `path` by `write`'s file in one step.
fn put(path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".tmp");
    let part = PathBuf::from(part);
    write(&part).and_then(|()| fs::rename(&part, path)).map_err(|e| {
        let _ = fs::remove_file(&part);
        io_error(path)(e)
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Flags {
    /// As `source.json` has them: what objects are named after, so that moving the toolchain
    /// compiles nothing again.
    written: String,
    /// With the toolchain's place filled in.
    args: Vec<String>,
}

/// Files compiled as one, and the object that comes of it.
struct Unit<'a> {
    files: &'a [String],
    flags: &'a Flags,
    object: PathBuf,
    weight: u64,
}

struct Compiler<'a> {
    zig: &'a Path,
    zig_version: &'a [u8],
    source: &'a Path,
    out: &'a Path,
    included: Vec<u8>,
    /// Per source file: its hash and length.
    content: HashMap<&'a str, ([u8; 32], u64)>,
    progress: Progress,
    /// Markers of halved units, which the clean-up keeps.
    split: Mutex<Vec<PathBuf>>,
}

impl<'a> Compiler<'a> {
    fn unit(&self, files: &'a [String], flags: &'a Flags) -> Unit<'a> {
        let mut hasher = Sha256::new();
        for part in [self.zig_version, flags.written.as_bytes(), &self.included] {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
        let mut weight = 0;
        for file in files {
            let (hash, len) = &self.content[file.as_str()];
            hasher.update(format!("{file}\0"));
            hasher.update(hash);
            weight += len + FILE_COST;
        }
        let key = hex(&hasher.finalize());
        let object = self.out.join("obj").join(&key[..2]).join(format!("{key}.o"));
        Unit { files, flags, object, weight }
    }

    /// The units `unit` stands for: itself, or the parts an earlier run had to make of it.
    fn parts(&self, unit: Unit<'a>) -> Vec<Unit<'a>> {
        let marker = unit.object.with_extension("split");
        if unit.files.len() < 2 || !marker.exists() {
            return vec![unit];
        }
        self.split.lock().unwrap_or_else(PoisonError::into_inner).push(marker);
        self.halves(&unit).into_iter().flat_map(|half| self.parts(half)).collect()
    }

    fn halves(&self, unit: &Unit<'a>) -> [Unit<'a>; 2] {
        let (first, second) = unit.files.split_at(unit.files.len() / 2);
        [self.unit(first, unit.flags), self.unit(second, unit.flags)]
    }

    /// The objects of `unit`, compiling what is not there.
    fn objects(&self, unit: &Unit<'a>) -> Result<Vec<PathBuf>> {
        if whole_object(&unit.object) {
            return Ok(vec![unit.object.clone()]);
        }
        match self.compile(unit) {
            Ok(()) => {
                self.progress.add(unit.weight, unit.files.len());
                Ok(vec![unit.object.clone()])
            }
            Err(e) if unit.files.len() > 1 && e.code == E_BUILD_COMPILER => {
                let marker = unit.object.with_extension("split");
                fs::write(&marker, "").map_err(io_error(&marker))?;
                self.split.lock().unwrap_or_else(PoisonError::into_inner).push(marker);
                let mut objects = Vec::new();
                for half in self.halves(unit) {
                    for part in self.parts(half) {
                        objects.extend(self.objects(&part)?);
                    }
                }
                Ok(objects)
            }
            Err(e) => Err(e),
        }
    }

    fn compile(&self, unit: &Unit) -> Result<()> {
        let folder = unit.object.parent().unwrap_or(self.out);
        fs::create_dir_all(folder).map_err(io_error(folder))?;
        // A group is one file of #include lines; each file still finds the headers beside it.
        let group = unit.object.with_extension("c");
        let (what, input) = match unit.files {
            [file] => (file.clone(), PathBuf::from(file)),
            files => {
                let root = self.source.to_string_lossy().replace('\\', "/");
                let text: String = files.iter().map(|f| format!("#include \"{root}/{f}\"\n")).collect();
                fs::write(&group, text).map_err(io_error(&group))?;
                (format!("{} and {} more", files[0], files.len() - 1), group.clone())
            }
        };
        let part = unit.object.with_extension("o.tmp");
        let mut command = Command::new(self.zig);
        command.current_dir(self.source).arg("clang").args(&unit.flags.args).arg("-c").arg(input).arg("-o").arg(&part);
        let (status, stderr) = process::run(command).map_err(io_error(self.zig))?;
        let _ = fs::remove_file(&group);
        if !status.success() {
            let _ = fs::remove_file(&part);
            let error = failure(&what, status, &stderr);
            // A group about to be halved is not news for the log.
            if unit.files.len() == 1 || error.code != E_BUILD_COMPILER {
                eprintln!("{what}: {status}\n{stderr}");
            }
            return Err(error);
        }
        fs::rename(&part, &unit.object).map_err(io_error(&unit.object))
    }
}

/// Every file of every unit, hashed once.
fn contents<'a>(source: &Path, units: &'a [(Vec<String>, String)], jobs: usize) -> Result<HashMap<&'a str, ([u8; 32], u64)>> {
    let files: Vec<&str> = units.iter().flat_map(|(files, _)| files.iter().map(String::as_str)).collect();
    let hashed = parallel(jobs, &files, |file| {
        let bytes = fs::read(source.join(file)).map_err(|e| bad_input(format!("{file}: {e}")))?;
        Ok((*file, (<[u8; 32]>::from(Sha256::digest(&bytes)), bytes.len() as u64)))
    })?;
    Ok(hashed.into_iter().collect())
}

/// The decrypted EBOOT in `out`, and the SHA-256 of what it was made from.
fn unpack(options: &Options) -> Result<String> {
    let out = &options.out;
    match &options.eboot {
        Some(eboot) => {
            let bytes = fs::read(eboot).map_err(|e| bad_input(format!("{}: {e}", eboot.display())))?;
            put(&out.join("EBOOT.dec.BIN"), |part| fs::write(part, &bytes))?;
            Ok(sha256_hex(&bytes))
        }
        None => decrypt::unpack(&options.disc, out),
    }
}

/// Run the build of `options`; `send`s everything but the closing `error`.
pub fn build(options: &Options) -> Result<()> {
    let source = Source::load(&options.source)?;
    // Not canonicalize: on Windows that gives a \\?\ path, which takes no forward slashes after it.
    let zig = std::path::absolute(&options.zig).ok().filter(|zig| zig.is_file())
        .ok_or_else(|| bad_input(format!("no compiler at {}", options.zig.display())))?;
    let zig_version = Command::new(&zig)
        .arg("version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .ok_or_else(|| bad_input(format!("{} does not run", zig.display())))?
        .stdout;
    let version = source.build_version();
    send(&json!({
        "type": "hello", "protocol": PROTOCOL, "builder": "gt-build", "version": version,
        "launch_contract": LAUNCH_CONTRACT,
    }));
    let out = std::path::absolute(&options.out).map_err(io_error(&options.out))?;
    let game = out.join("game");
    fs::create_dir_all(&game).map_err(io_error(&game))?;
    // Nothing reads a half-made build as the last one.
    let manifest = out.join("build.json");
    if let Err(e) = fs::remove_file(&manifest)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(io_error(&manifest)(e));
    }
    // What a release no longer has must not stay: these two are this build's alone.
    for folder in [out.join("builtin"), out.join("run")] {
        if let Err(e) = fs::remove_dir_all(&folder)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(io_error(&folder)(e));
        }
    }

    phase("decrypt");
    let disc_sha256 = unpack(options)?;

    phase("compile");
    let zig_lib = zig.parent().unwrap_or(Path::new("")).join("lib");
    let zig_lib = zig_lib.to_string_lossy();
    let flags: BTreeMap<&str, Flags> = source
        .flags
        .iter()
        .map(|(name, written)| {
            let args = written.iter().map(|f| f.replace("{zig_lib}", &zig_lib)).collect();
            (name.as_str(), Flags { written: written.join("\0"), args })
        })
        .collect();
    let folder = std::path::absolute(&options.source).map_err(io_error(&options.source))?;
    let content = contents(&folder, &source.units, options.jobs)?;
    let files = source.units.iter().map(|(files, _)| files.len()).sum();
    let weight = content.values().map(|(_, len)| len + FILE_COST).sum();
    let compiler = Compiler {
        zig: &zig,
        zig_version: &zig_version,
        source: &folder,
        out: &out,
        included: included_digest(&folder, &content)?,
        content,
        progress: Progress { weight, files, at: Mutex::new((0, 0, 0.0)) },
        split: Mutex::new(Vec::new()),
    };
    let mut units = Vec::new();
    for (files, named) in &source.units {
        let flags = flags.get(named.as_str()).ok_or_else(|| bad_input(format!("source.json: no flags '{named}'")))?;
        units.extend(compiler.parts(compiler.unit(files, flags)));
    }
    let kept = units.iter().filter(|u| whole_object(&u.object));
    let (kept_weight, kept_files) = kept.fold((0, 0), |(w, n), u| (w + u.weight, n + u.files.len()));
    compiler.progress.add(kept_weight, kept_files);
    let objects: Vec<PathBuf> = parallel(options.jobs, &units, |unit| compiler.objects(unit))?.concat();

    phase("link");
    let rsp = out.join("link.rsp");
    let list: String = objects.iter().map(|o| format!("\"{}\"\n", o.to_string_lossy().replace('\\', "/"))).collect();
    fs::write(&rsp, list).map_err(io_error(&rsp))?;
    let image = game.join("gt_game.bin");
    let part = game.join("gt_game.bin.tmp");
    let mut link = Command::new(&zig);
    link.current_dir(&options.source).arg("ld.lld").args(
        source.link.iter().map(|a| a.replace("{rsp}", &rsp.to_string_lossy()).replace("{out}", &part.to_string_lossy())),
    );
    let (status, stderr) = process::run(link).map_err(io_error(&zig))?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        eprintln!("linking the game: {status}\n{stderr}");
        return Err(failure("linking the game", status, &stderr));
    }
    fs::rename(&part, &image).map_err(io_error(&image))?;

    phase("finish");
    let system = std::env::consts::OS;
    let host = source.host.get(system).filter(|h| !h.is_empty());
    let host = host.ok_or_else(|| bad_input(format!("source.json has no host for {system}")))?;
    let mut executable = None;
    let mut made = vec![out.join("EBOOT.dec.BIN"), image];
    for file in host {
        let from = options.source.join(file);
        let name = from.file_name().ok_or_else(|| bad_input(format!("source.json: not a file: {file}")))?;
        let to = game.join(name);
        if !from.is_file() {
            return Err(bad_input(format!("{} is missing", from.display())));
        }
        put(&to, |part| fs::copy(&from, part).map(drop))?;
        executable.get_or_insert_with(|| (format!("game/{}", name.to_string_lossy()), to.clone()));
        made.push(to);
    }
    let (executable, path) = executable.expect("the host list is not empty");
    // What the host reads besides the disc: fonts, tables, schemas.
    copy_tree(&options.source.join("data"), &out, &mut made)?;
    built_in_options(&options.source.join("builtin"), &options.disc, &out, &mut made)?;
    // Every file the game is made of, with its size: the launcher builds again when one is missing or differs.
    let mut sizes = BTreeMap::new();
    for file in &made {
        let size = fs::metadata(file).map_err(io_error(file))?.len();
        sizes.insert(file.strip_prefix(&out).unwrap_or(file).to_string_lossy().replace('\\', "/"), size);
    }
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(&path).map_err(io_error(&path))?, &mut HashWriter(&mut hasher)).map_err(io_error(&path))?;
    let executable_sha256: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let text = json!({
        "schema": "gt.build.v1", "builder": "gt-build", "version": version, "launch_contract": LAUNCH_CONTRACT,
        "disc_sha256": disc_sha256, "executable": executable, "elf": "EBOOT.dec.BIN",
        "executable_sha256": executable_sha256, "files": sizes,
    });
    put(&manifest, |part| fs::write(part, format!("{text:#}\n")))?;
    let mut keep = compiler.split.into_inner().unwrap_or_else(PoisonError::into_inner);
    keep.extend(objects);
    remove_stale(&out.join("obj"), &keep);
    send(&json!({"type": "progress", "fraction": 1.0, "done": files, "total": files}));
    send(&json!({"type": "done", "manifest": "build.json"}));
    Ok(())
}

/// The PC settings in the game's own menus (tools/pcoptions): each `<path>.gtpd` under `deltas` is our
/// difference to the disc's `<path>` in GT.VOL, and the result goes to `<out>/builtin`, which the game
/// takes as `--builtin`. Nothing without `deltas`.
fn built_in_options(deltas: &Path, disc: &Path, out: &Path, made: &mut Vec<PathBuf>) -> Result<()> {
    let names = delta_names(deltas, "")?;
    if names.is_empty() {
        return Ok(());
    }
    let originals = out.join("builtin.disc");
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    Vol::open(&disc.join("PSP_GAME/USRDIR/GT.VOL"))?.unpack(&paths, &originals, &Job::default())?;
    for name in &names {
        let original = originals.join(name);
        let source = fs::read(&original).map_err(|e| bad_input(format!("{}: {e}", original.display())))?;
        let delta = deltas.join(format!("{name}.gtpd"));
        let changed = delta::apply(&fs::read(&delta).map_err(io_error(&delta))?, &source)?;
        let to = out.join("builtin/GT.VOL").join(name);
        let folder = to.parent().expect("a file has a folder");
        fs::create_dir_all(folder).map_err(io_error(folder))?;
        put(&to, |part| fs::write(part, &changed))?;
        made.push(to);
    }
    fs::remove_dir_all(&originals).map_err(io_error(&originals))
}

/// The paths of the `.gtpd` files under `folder`, without that ending; none when there is no `folder`.
fn delta_names(folder: &Path, prefix: &str) -> Result<Vec<String>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(folder)(e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error(folder))?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.path().is_dir() {
            names.extend(delta_names(&entry.path(), &format!("{name}/"))?);
        } else if let Some(name) = name.strip_suffix(".gtpd") {
            names.push(name.to_string());
        }
    }
    Ok(names)
}

/// Every file under `from`, at the same place under `to`, each added to `made`; nothing when there is no `from`.
fn copy_tree(from: &Path, to: &Path, made: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error(from)(e)),
    };
    fs::create_dir_all(to).map_err(io_error(to))?;
    for entry in entries {
        let entry = entry.map_err(io_error(from))?;
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy_tree(&path, &target, made)?;
        } else {
            put(&target, |part| fs::copy(&path, part).map(drop))?;
            made.push(target);
        }
    }
    Ok(())
}

/// Objects of an older source, and leftovers of a killed run. Only tidiness: errors are ignored.
fn remove_stale(objects: &Path, keep: &[PathBuf]) {
    let keep: BTreeSet<&Path> = keep.iter().map(PathBuf::as_path).collect();
    for folder in fs::read_dir(objects).into_iter().flatten().flatten() {
        for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            if !keep.contains(file.path().as_path()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
