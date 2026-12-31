//! `gt-build`: the launcher's builder (protocol 1), and `unpack` on its own.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gt_build::build::{Options, PROTOCOL, Source, build, send};
use gt_build::{CoreError, E_BUILD_INPUT, E_BUILD_INTERNAL, process};
use gtcore::job::Job;
use serde_json::json;

const USAGE: &str = "usage: gt-build build --disc DIR --out DIR [--jobs N] [--protocol 1] [--source DIR] [--zig PATH] [--eboot PATH]
       gt-build tracks --disc DIR --pack ZIP --out DIR [--jobs N] [--protocol 1]
       gt-build unpack --disc DIR --out DIR
       gt-build --version [--source DIR]
build and tracks stop when their stdin closes. --source and --zig default to game-source/ and zig/ beside gt-build,
else in ../lib/GT Beyond/.";

/// The options after the command; `None` for one it does not take or a missing value.
fn options(args: &[OsString], known: &[&str]) -> Option<Vec<(String, OsString)>> {
    args.chunks(2)
        .map(|pair| {
            let [name, value] = pair else { return None };
            let name = name.to_str()?;
            known.contains(&name).then(|| (name.to_string(), value.clone()))
        })
        .collect()
}

fn run(args: &[OsString]) -> Option<Result<(), CoreError>> {
    let (command, rest) = args.split_first()?;
    let command = command.to_str()?;
    let known: &[&str] = match command {
        "build" => &["--disc", "--out", "--jobs", "--protocol", "--source", "--zig", "--eboot"],
        "tracks" => &["--disc", "--pack", "--out", "--jobs", "--protocol"],
        "unpack" => &["--disc", "--out"],
        "--version" => &["--source"],
        _ => return None,
    };
    let given = options(rest, known)?;
    let get = |name: &str| given.iter().find(|(n, _)| n == name).map(|(_, v)| PathBuf::from(v));
    // Shipped beside the builder; an AppImage keeps them in its resource folder instead.
    let shipped = |name: &str| {
        let exe = std::env::current_exe().unwrap_or_default();
        let folder = exe.parent().unwrap_or(Path::new(""));
        let beside = folder.join(name);
        if beside.exists() { beside } else { folder.join("../lib/GT Beyond").join(name) }
    };
    let source = get("--source").unwrap_or_else(|| shipped("game-source"));
    match command {
        "--version" => Some(Source::load(&source).map(|s| println!("gt-build {}", s.build_version()))),
        "unpack" => Some(gt_build::decrypt::unpack(&get("--disc")?, &get("--out")?).map(drop)),
        "tracks" => {
            let text = |name: &str| given.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.to_str());
            if text("--protocol").is_some_and(|p| p != PROTOCOL.to_string()) {
                return None;
            }
            let jobs = match text("--jobs") {
                Some(jobs) => jobs.parse().ok()?,
                None => 1,
            };
            let disc = get("--disc")?;
            let pack = get("--pack")?;
            let out = get("--out")?;
            thread::spawn(|| {
                let _ = io::copy(&mut io::stdin(), &mut io::sink());
                process::abort();
            });
            Some(tracks(&disc, &pack, &out, jobs).inspect_err(|e| {
                send(&json!({"type": "error", "code": e.code, "message": e.message}));
            }))
        }
        _ => {
            let text = |name: &str| given.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.to_str());
            if text("--protocol").is_some_and(|p| p != PROTOCOL.to_string()) {
                return None;
            }
            let jobs = match text("--jobs") {
                Some(jobs) => jobs.parse().ok()?,
                None => 1,
            };
            let zig = format!("zig/zig{}", std::env::consts::EXE_SUFFIX);
            let options = Options {
                disc: get("--disc")?,
                out: get("--out")?,
                jobs,
                source,
                zig: get("--zig").unwrap_or_else(|| shipped(&zig)),
                eboot: get("--eboot"),
            };
            // The launcher holds our stdin open; its end means the launcher is done with us.
            thread::spawn(|| {
                let _ = io::copy(&mut io::stdin(), &mut io::sink());
                process::abort();
            });
            Some(build(&options).inspect_err(|e| {
                send(&json!({"type": "error", "code": e.code, "message": e.message}));
            }))
        }
    }
}

/// `gt-build tracks`: join the download's recipes with the player's own disc into a store.
fn tracks(disc: &Path, pack_path: &Path, out: &Path, jobs: usize) -> std::result::Result<(), CoreError> {
    send(&json!({
        "type": "hello", "protocol": PROTOCOL, "builder": "gt-build",
        "version": env!("CARGO_PKG_VERSION"), "launch_contract": 1,
    }));
    let vol_path = [disc.join("PSP_GAME/USRDIR/GT.VOL"), disc.join("GT.VOL")]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| CoreError::new(E_BUILD_INPUT, format!("no GT.VOL in {}", disc.display())))?;
    send(&json!({"type": "phase", "id": "read"}));
    let pack = hdtracks::pack::Pack::from_zip(pack_path)
        .map_err(|e| CoreError::new(E_BUILD_INPUT, format!("{}: {}", pack_path.display(), e.message)))?;
    let mut vol = gtcore::art::Vol::open(&vol_path)
        .map_err(|e| CoreError::new(E_BUILD_INPUT, format!("{}: {}", vol_path.display(), e.message)))?;
    send(&json!({"type": "phase", "id": "join"}));
    let job = Job::with_cancel(Arc::new(AtomicBool::new(false)), |done, total| {
        let fraction = if total == 0 { 1.0 } else { done as f64 / total as f64 };
        send(&json!({"type": "progress", "fraction": fraction, "done": done, "total": total}));
    });
    let summary = hdtracks::store::join_all(&mut vol, &pack, out, jobs, &job).map_err(|e| {
        let code = match e.code.as_str() {
            hdtracks::store::E_BUILD_DISK_FULL => gt_build::E_BUILD_DISK_FULL,
            hdtracks::store::E_BUILD_INTERNAL => E_BUILD_INTERNAL,
            gtcore::job::E_CANCELLED => E_BUILD_INTERNAL,
            _ => E_BUILD_INTERNAL,
        };
        CoreError::new(code, e.message)
    })?;
    send(&json!({"type": "phase", "id": "finish"}));
    send(&json!({
        "type": "progress", "fraction": 1.0, "done": (summary.made + summary.kept) as u64,
        "total": (summary.made + summary.kept) as u64,
    }));
    send(&json!({"type": "done", "manifest": "index.tsv"}));
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Not for people: the launcher starts it locked in, first thing, before anything is opened.
    let helper: Option<fn(&[String]) -> i32> = match args.first().and_then(|mode| mode.to_str()) {
        Some(discbox::HELPER_MODE) => Some(discbox::helper_main),
        Some(trackprep::HELPER_MODE) => Some(trackprep::helper_main),
        _ => None,
    };
    if let Some(helper) = helper {
        let rest: Vec<String> = args[1..].iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        return ExitCode::from(helper(&rest) as u8);
    }
    match run(&args) {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
        None => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
