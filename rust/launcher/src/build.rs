//! Runs `gt-build`, the program that makes the game from the player's data, and reads its
//! progress (protocol 1: one JSON object per stdout line). The launcher knows nothing else
//! about how the game is built. The builder and every compiler it starts run at low priority
//! and never outlive the run or the launcher: the builder ends them itself when its stdin
//! closes or its stdout breaks, and it never leaves the process group it was started in.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use gtcore::job::Job;
use gtcore::{CoreError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROTOCOL: u32 = 1;
pub const LAUNCH_CONTRACT: u32 = 1;
pub const E_BUILD_PROTOCOL: &str = "E_BUILD_PROTOCOL";
pub const E_BUILD_INTERNAL: &str = "E_BUILD_INTERNAL";
/// This release ships no builder.
pub const E_BUILD_MISSING: &str = "E_BUILD_MISSING";
const MAX_LINE: usize = 64 * 1024;
const MEMORY_PER_JOB: u64 = 2 << 30;
/// How often a silent builder is checked for a cancel.
const TICK: Duration = Duration::from_millis(50);
/// How long a builder whose stdin closed has to end its compilers and itself.
const GRACE: Duration = Duration::from_millis(500);
/// How long the output of a builder that has exited may stay open.
const DRAIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BuildMessage {
    Hello { protocol: u32, builder: String, version: String, launch_contract: u32 },
    Phase { id: String },
    Progress { fraction: f64, done: u64, total: u64 },
    Log { level: String, text: String },
    Error { code: String, message: String },
    Done { manifest: String },
}

/// `build.json`; paths are relative to the build folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildManifest {
    pub schema: String,
    pub builder: String,
    pub version: String,
    pub launch_contract: u32,
    pub disc_sha256: String,
    pub executable: String,
    pub elf: String,
    pub executable_sha256: String,
    /// The size of every file the build left for the game.
    #[serde(default)]
    pub files: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderCommand {
    pub program: PathBuf,
    pub disc: PathBuf,
    pub out: PathBuf,
    pub jobs: usize,
    /// The builder's stderr.
    pub log: PathBuf,
}

impl BuilderCommand {
    /// The build of the data folder `data` with as many jobs as this PC can spare.
    pub fn new(program: impl Into<PathBuf>, data: &Path) -> Self {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            program: program.into(),
            disc: data.join("disc"),
            out: data.join("build"),
            jobs: jobs(cores, free_memory()),
            log: data.join("logs/build.log"),
        }
    }

    /// `gt-build tracks`: joining HD textures into `<data>/hd-tracks`.
    pub fn tracks(program: impl Into<PathBuf>, data: &Path) -> Self {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            program: program.into(),
            disc: data.join("disc"),
            out: data.join(crate::hd_tracks::FOLDER),
            jobs: jobs(cores, free_memory()),
            log: data.join("logs/tracks.log"),
        }
    }
}

/// The builder shipped beside the launcher.
pub fn bundled_builder() -> Result<PathBuf> {
    let launcher = std::env::current_exe().map_err(|e| internal(format!("own path: {e}")))?;
    let builder = launcher.with_file_name(format!("gt-build{}", std::env::consts::EXE_SUFFIX));
    if !builder.is_file() {
        return Err(CoreError::new(E_BUILD_MISSING, format!("{} is not there", builder.display())));
    }
    Ok(builder)
}

/// Compile jobs: four cores stay free and every job gets 2 GiB of the free memory; at least 1.
pub fn jobs(cores: usize, free_mem: u64) -> usize {
    let by_memory = usize::try_from(free_mem / MEMORY_PER_JOB).unwrap_or(usize::MAX);
    cores.saturating_sub(4).min(by_memory).max(1)
}

/// Bytes of memory a new program can have now; 0 when the system does not say.
#[cfg(unix)]
fn free_memory() -> u64 {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    info.lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024)
}

#[cfg(windows)]
fn free_memory() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain struct of numbers; the call fills it after being told its size.
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut status) == 0 { 0 } else { status.ullAvailPhys }
    }
}

/// Time left after `elapsed` got the build to `fraction`; nothing under 2 %.
pub fn eta(fraction: f64, elapsed: Duration) -> Option<Duration> {
    if !(0.02..=1.0).contains(&fraction) {
        return None;
    }
    Some(elapsed.mul_f64((1.0 - fraction) / fraction))
}

fn protocol(message: impl Into<String>) -> CoreError {
    CoreError::new(E_BUILD_PROTOCOL, message)
}

fn internal(message: String) -> CoreError {
    CoreError::new(E_BUILD_INTERNAL, message)
}

/// One line of the builder. `None`: a type this launcher does not know.
pub fn parse_line(line: &str) -> Result<Option<BuildMessage>> {
    if line.len() > MAX_LINE {
        return Err(protocol(format!("a line of {} bytes", line.len())));
    }
    let value: serde_json::Value = serde_json::from_str(line).map_err(|e| protocol(e.to_string()))?;
    let kind = value.get("type").and_then(|kind| kind.as_str()).ok_or_else(|| protocol("a line without a type"))?;
    if !["hello", "phase", "progress", "log", "error", "done"].contains(&kind) {
        return Ok(None);
    }
    serde_json::from_value(value).map(Some).map_err(|e| protocol(e.to_string()))
}

/// `relative` under `out`; a path that could leave it is refused.
fn inside(out: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    if relative.is_empty() || !path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(protocol(format!("path outside its folder: {relative}")));
    }
    Ok(out.join(path))
}

fn read_manifest(out: &Path, relative: &str) -> Result<BuildManifest> {
    let path = inside(out, relative)?;
    let bytes = fs::read(&path).map_err(|e| protocol(format!("{}: {e}", path.display())))?;
    let manifest: BuildManifest =
        serde_json::from_slice(&bytes).map_err(|e| protocol(format!("{}: {e}", path.display())))?;
    if manifest.schema != "gt.build.v1" || manifest.launch_contract != LAUNCH_CONTRACT {
        return Err(protocol(format!("{}: not a gt.build.v1 build this launcher can start", path.display())));
    }
    for file in [&manifest.executable, &manifest.elf] {
        if !inside(out, file)?.is_file() {
            return Err(protocol(format!("{file} was not built")));
        }
    }
    // A virus scanner takes a library, a power cut cuts a file short: built again, not a crash at every Play.
    for (file, size) in &manifest.files {
        if !fs::metadata(inside(out, file)?).is_ok_and(|meta| meta.is_file() && meta.len() == *size) {
            return Err(protocol(format!("{file} is not the file that was built")));
        }
    }
    let sha256 = file_sha256(&inside(out, &manifest.executable)?)
        .map_err(|e| protocol(format!("{}: {e}", manifest.executable)))?;
    if !sha256.eq_ignore_ascii_case(&manifest.executable_sha256) {
        return Err(protocol(format!("{} is not the file that was built", manifest.executable)));
    }
    Ok(manifest)
}

/// The SHA-256 of a file, read in pieces: the game's executable is some 170 MB.
fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut reader = BufReader::with_capacity(1 << 20, fs::File::open(path)?);
    let mut hasher = Sha256::new();
    loop {
        let piece = reader.fill_buf()?;
        if piece.is_empty() {
            break;
        }
        hasher.update(piece);
        let len = piece.len();
        reader.consume(len);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The exit status of the builder, once it has one. A cancel of `job` stops the wait.
fn wait(tree: &mut tree::Tree, job: &Job) -> Result<ExitStatus> {
    loop {
        job.check()?;
        if let Some(status) = tree.child.try_wait().map_err(|e| internal(e.to_string()))? {
            return Ok(status);
        }
        thread::sleep(TICK);
    }
}

/// The version the builder says it is (`--version`, the last word).
pub fn builder_version(program: &Path, job: &Job) -> Result<String> {
    let fail = |e: std::io::Error| internal(format!("{} --version: {e}", program.display()));
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut tree = tree::Tree::spawn(command).map_err(fail)?;
    let status = wait(&mut tree, job)?;
    // Whatever it left behind would hold its output open.
    tree.kill();
    let mut output = Vec::new();
    if let Some(mut stdout) = tree.child.stdout.take() {
        stdout.read_to_end(&mut output).map_err(fail)?;
    }
    String::from_utf8_lossy(&output)
        .split_whitespace()
        .last()
        .filter(|_| status.success())
        .map(str::to_string)
        .ok_or_else(|| internal(format!("{} --version: {status}", program.display())))
}

/// The build in `out`, if it is whole and `version` of the builder made it.
pub fn current_build(out: &Path, version: &str) -> Option<BuildManifest> {
    read_manifest(out, "build.json").ok().filter(|manifest| manifest.version == version)
}

/// The current build, building first when there is none or an older builder made it.
pub fn ensure_build(cmd: &BuilderCommand, job: &Job, on: &mut dyn FnMut(&BuildMessage)) -> Result<BuildManifest> {
    let version = builder_version(&cmd.program, job)?;
    let manifest = match current_build(&cmd.out, &version) {
        Some(manifest) => manifest,
        None => {
            let manifest = run_build(cmd, job, on)?;
            // A builder that says `done` without writing leaves an older builder's build.json.
            if manifest.version != version {
                return Err(protocol(format!("build.json is of version {}, the builder is {version}", manifest.version)));
            }
            manifest
        }
    };
    install_run_files(&cmd.out.join("run"), &cmd.out.with_file_name("game"))?;
    Ok(manifest)
}

/// What the host reads in the folder it runs in, `<data>/game`: the builder leaves the files
/// that belong to its host in `<data>/build/run`.
fn install_run_files(from: &Path, to: &Path) -> Result<()> {
    let fail = |e: std::io::Error| internal(format!("{}: {e}", to.display()));
    let Ok(entries) = fs::read_dir(from) else { return Ok(()) };
    fs::create_dir_all(to).map_err(fail)?;
    for entry in entries {
        let entry = entry.map_err(fail)?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            install_run_files(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target).map_err(fail)?;
        }
    }
    Ok(())
}

/// Run the builder to its end. A cancel of `job` ends it and its compilers (`E_CANCELLED`);
/// `job` hears the builder's object counts, `on` every message.
pub fn run_build(cmd: &BuilderCommand, job: &Job, on: &mut dyn FnMut(&BuildMessage)) -> Result<BuildManifest> {
    let manifest = run_builder(cmd, "build", &[], job, on)?;
    read_manifest(&cmd.out, &manifest)
}

/// Join the HD textures of `pack` with the disc into `cmd.out` (`gt-build tracks`), the messages and
/// progress those of a build.
pub fn run_tracks(
    cmd: &BuilderCommand,
    pack: &Path,
    job: &Job,
    on: &mut dyn FnMut(&BuildMessage),
) -> Result<()> {
    run_builder(cmd, "tracks", &[("--pack", pack)], job, on).map(drop)
}

/// `gt-build <subcommand>` with its arguments; returns what `done` named.
fn run_builder(
    cmd: &BuilderCommand,
    subcommand: &str,
    extra: &[(&str, &Path)],
    job: &Job,
    on: &mut dyn FnMut(&BuildMessage),
) -> Result<String> {
    job.check()?;
    let log_dir = cmd.log.parent().unwrap_or(Path::new("."));
    for dir in [&cmd.out, log_dir] {
        fs::create_dir_all(dir).map_err(|e| internal(format!("{}: {e}", dir.display())))?;
    }
    let log = fs::File::create(&cmd.log).map_err(|e| internal(format!("{}: {e}", cmd.log.display())))?;
    let mut command = Command::new(&cmd.program);
    command.arg(subcommand).arg("--disc").arg(&cmd.disc);
    for (name, value) in extra {
        command.arg(name).arg(value);
    }
    command.arg("--out").arg(&cmd.out);
    command.args(["--jobs", &cmd.jobs.to_string(), "--protocol", &PROTOCOL.to_string()]);
    // Stdin stays open while the builder runs: should the launcher die, the builder reads
    // end-of-file and ends itself and its compilers.
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log);
    // Dropped on every way out of this function, ending whatever still runs.
    let mut tree = tree::Tree::spawn(command).map_err(|e| internal(format!("{}: {e}", cmd.program.display())))?;
    let stdout = tree.child.stdout.take().ok_or_else(|| internal("no builder output".into()))?;

    let (send, lines) = mpsc::sync_channel::<std::io::Result<String>>(64);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            // Two more than the limit, so that `parse_line` sees a line that is too long.
            let read = reader.by_ref().take(MAX_LINE as u64 + 2).read_line(&mut line);
            let line = match read {
                Ok(0) => break,
                Ok(_) => Ok(line.trim_end_matches(['\n', '\r']).to_string()),
                Err(error) => Err(error),
            };
            let failed = line.is_err();
            if send.send(line).is_err() || failed {
                break;
            }
        }
    });

    let mut error = None;
    let mut done = None;
    let mut gone = None;
    loop {
        job.check()?;
        match lines.recv_timeout(TICK) {
            Ok(line) => {
                let Some(message) = parse_line(&line.map_err(|e| protocol(e.to_string()))?)? else { continue };
                match &message {
                    BuildMessage::Hello { protocol: spoken, launch_contract, .. }
                        if (*spoken, *launch_contract) != (PROTOCOL, LAUNCH_CONTRACT) =>
                    {
                        return Err(protocol(format!("protocol {spoken}, launch contract {launch_contract}")));
                    }
                    BuildMessage::Progress { done, total, .. } => job.report(*done, *total),
                    BuildMessage::Error { code, message } => error = Some(CoreError::new(code, message.clone())),
                    BuildMessage::Done { manifest } => done = Some(manifest.clone()),
                    _ => {}
                }
                on(&message);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            // A compiler left by a builder that died holds its output open: end it.
            Err(RecvTimeoutError::Timeout) => {
                if tree.child.try_wait().map_err(|e| internal(e.to_string()))?.is_some() {
                    tree.kill();
                    // Something that left the group may hold the output open for ever.
                    if gone.get_or_insert_with(Instant::now).elapsed() >= DRAIN {
                        break;
                    }
                }
            }
        }
    }
    let status = wait(&mut tree, job)?;
    if let Some(error) = error {
        return Err(error);
    }
    if !status.success() {
        return Err(internal(format!("the builder ended with {status}; see {}", cmd.log.display())));
    }
    done.ok_or_else(|| protocol("the builder ended without 'done'"))
}

/// A car of the show: its picture's key in `art.json`, and what the disc says about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slide {
    pub key: String,
    pub name: Option<String>,
    pub fact: Option<String>,
}

/// The parts of `art.json` (`gt.art.v1`) the show reads.
#[derive(Default, Deserialize)]
struct Art {
    files: BTreeMap<String, String>,
    cars: Vec<ArtCar>,
}

#[derive(Deserialize)]
struct ArtCar {
    code: String,
    name: Option<String>,
    fact: Option<String>,
}

fn art(dir: &Path) -> Art {
    fs::read(dir.join("art.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The picture or sound `key` of the art folder `dir`.
pub fn art_file(dir: &Path, key: &str) -> Option<PathBuf> {
    inside(dir, art(dir).files.get(key)?).ok()
}

/// The cars with a picture; none without art, and the show is then text alone.
pub fn show_cars(dir: &Path) -> Vec<Slide> {
    let Art { files, cars } = art(dir);
    cars.into_iter()
        .filter_map(|car| {
            let key = format!("car.{}", car.code);
            inside(dir, files.get(&key)?).ok()?;
            Some(Slide { key, name: car.name, fact: car.fact })
        })
        .collect()
}

/// Closing stdin lets the builder end its compilers itself; then the group (the job on
/// Windows) ends whatever still runs.
impl Drop for tree::Tree {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let closed = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && closed.elapsed() < GRACE {
            thread::sleep(Duration::from_millis(10));
        }
        self.kill();
        let _ = self.child.wait();
    }
}

/// A program and all it starts, as one thing that can be ended.
#[cfg(unix)]
pub(crate) mod tree {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// A process group of its own.
    pub struct Tree {
        pub child: Child,
    }

    impl Tree {
        pub fn spawn(mut command: Command) -> io::Result<Self> {
            let child = command.process_group(0).spawn()?;
            // SAFETY: plain system call on our child's group; compilers inherit the priority.
            unsafe { libc::setpriority(libc::PRIO_PGRP, child.id(), 19) };
            Ok(Self { child })
        }

        pub fn kill(&mut self) {
            // SAFETY: plain system call; the id names the group made at spawn.
            unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
        }
    }

}

#[cfg(windows)]
pub(crate) mod tree {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread,
        THREAD_SUSPEND_RESUME,
    };

    /// A Job Object that kills its processes when the last handle to it closes, which the
    /// system does even for a launcher that crashed.
    pub struct Tree {
        pub child: Child,
        job: OwnedHandle,
    }

    impl Tree {
        pub fn spawn(mut command: Command) -> io::Result<Self> {
            // SAFETY: a new unnamed job nobody else holds; the handle is not inherited.
            let job = unsafe { owned(CreateJobObjectW(std::ptr::null(), std::ptr::null()))? };
            // SAFETY: a plain struct of numbers, passed with its own size.
            unsafe {
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                check(SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ))?;
            }
            // Suspended until it is in the job: a child it started before that would escape.
            // Its children inherit the priority and the hidden console.
            command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
            let mut child = command.spawn()?;
            // SAFETY: both handles are open and ours.
            let started = check(unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) })
                .and_then(|()| resume(child.id()));
            if let Err(error) = started {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok(Self { child, job })
        }

        pub fn kill(&mut self) {
            // SAFETY: our own open job handle.
            unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        }
    }

    fn check(result: i32) -> io::Result<()> {
        if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// # Safety
    /// `handle` is null, invalid or a handle the caller owns.
    unsafe fn owned(handle: *mut std::ffi::c_void) -> io::Result<OwnedHandle> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: valid and owned by the caller's contract.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// Start the threads of a process created suspended; std does not hand out its thread.
    fn resume(process: u32) -> io::Result<()> {
        // SAFETY: the snapshot and thread handles are owned here; `entry` carries its size.
        unsafe {
            let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))?;
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(snapshot.as_raw_handle(), &mut entry);
            while more != 0 {
                if entry.th32OwnerProcessID == process {
                    let thread = owned(OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID))?;
                    if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(());
                }
                more = Thread32Next(snapshot.as_raw_handle(), &mut entry);
            }
        }
        Err(io::Error::other("the new builder has no thread"))
    }
}
