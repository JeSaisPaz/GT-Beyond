//! The build runner against `gt-fake-build`. Above all: no compiler process survives a
//! cancel, a dead builder, a dead launcher or a dropped stdin pipe.
#![cfg(feature = "test-tools")]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtcore::job::{E_CANCELLED, Job};
use launcher::build::{
    BuildMessage, BuilderCommand, E_BUILD_INTERNAL, E_BUILD_PROTOCOL, current_build, ensure_build, eta, jobs,
    parse_line, run_build, show_cars,
};
use launcher::lock::lock_data_dir;

const FAKE: &str = env!("CARGO_BIN_EXE_gt-fake-build");
const GIB: u64 = 1 << 30;

/// A fresh data folder (with a space and non-ASCII letters) whose fake disc asks for `scenario`.
fn data(name: &str, scenario: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("build").join(format!("{name} é 中"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("disc")).unwrap();
    fs::write(dir.join("disc/fake.txt"), scenario).unwrap();
    dir
}

/// Run the fake builder on `data`; every message it sent comes back beside the result.
fn build(data: &Path) -> (gtcore::Result<launcher::build::BuildManifest>, Vec<BuildMessage>) {
    let mut seen = Vec::new();
    let result = run_build(&BuilderCommand::new(FAKE, data), &Job::default(), &mut |m| seen.push(m.clone()));
    (result, seen)
}

#[test]
fn jobs_leave_four_cores_and_two_gib_each() {
    assert_eq!(jobs(8, 64 * GIB), 4);
    assert_eq!(jobs(4, 64 * GIB), 1);
    assert_eq!(jobs(16, 8 * GIB), 4);
    assert_eq!(jobs(2, 0), 1);
}

#[test]
fn lines_are_messages_unknown_types_are_ignored_broken_ones_refused() {
    let hello = r#"{"type":"hello","protocol":1,"builder":"gt-build","version":"1.0.0","launch_contract":1,"new":true}"#;
    assert!(matches!(parse_line(hello), Ok(Some(BuildMessage::Hello { protocol: 1, .. }))));
    assert_eq!(parse_line(r#"{"type":"telemetry","x":1}"#).unwrap(), None);
    let long = format!(r#"{{"type":"log","level":"info","text":"{}"}}"#, "a".repeat(100 * 1024));
    for broken in ["{", "[1]", r#"{"fraction":1}"#, r#"{"type":"progress"}"#, long.as_str()] {
        assert_eq!(parse_line(broken).unwrap_err().code, E_BUILD_PROTOCOL, "{:.40}", broken);
    }
}

#[test]
fn time_left_is_shown_after_two_percent() {
    let minute = Duration::from_secs(60);
    assert_eq!(eta(0.01, minute), None);
    assert_eq!(eta(0.5, minute), Some(minute));
    assert_eq!(eta(f64::NAN, minute), None);
    assert_eq!(eta(1.5, minute), None);
}

/// A status line longer than the window is high: the launcher keeps it whole; showing it is the window's business.
#[test]
fn a_long_phase_is_told_whole() {
    let data = data("long-phase", "long-phase");
    let (result, seen) = build(&data);
    result.unwrap();
    let phases: Vec<&str> = seen
        .iter()
        .filter_map(|m| match m {
            BuildMessage::Phase { id } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let expected = "still building ".repeat(48);
    assert!(phases.contains(&expected.as_str()), "no word is cut off on the way: {phases:?}");
}

#[test]
fn a_good_build_reports_progress_and_returns_its_manifest() {
    let data = data("ok", "");
    let bar = Arc::new(Mutex::new(Vec::new()));
    let heard = bar.clone();
    let job = Job::new(move |done, total| heard.lock().unwrap().push((done, total)));
    let manifest = run_build(&BuilderCommand::new(FAKE, &data), &job, &mut |_| {}).unwrap();
    assert_eq!((manifest.executable.as_str(), manifest.version.as_str()), ("game bin/gt_native", "1.0.0"));
    assert_eq!(*bar.lock().unwrap(), [(1, 2), (2, 2)]);
    assert!(data.join("logs/build.log").is_file(), "the builder's stderr goes to the log");
}

#[test]
fn a_rebuild_starts_only_when_the_build_is_missing_or_old() {
    let data = data("current", "");
    let out = data.join("build");
    assert_eq!(current_build(&out, "1.0.0"), None);
    let command = BuilderCommand::new(FAKE, &data);
    let built = ensure_build(&command, &Job::default(), &mut |_| {}).unwrap();
    assert_eq!(current_build(&out, "1.0.0").as_ref(), Some(&built));
    assert_eq!(current_build(&out, "1.0.1"), None, "a newer builder rebuilds");
    let mut messages = 0;
    assert_eq!(ensure_build(&command, &Job::default(), &mut |_| messages += 1).unwrap(), built);
    assert_eq!(messages, 0, "an up-to-date build does not run the builder");
    fs::write(out.join(&built.executable), "executablf").unwrap();
    assert_eq!(current_build(&out, "1.0.0"), None, "a changed executable rebuilds");
    fs::remove_file(out.join(&built.executable)).unwrap();
    assert_eq!(current_build(&out, "1.0.0"), None, "a lost executable rebuilds");
}

/// A virus scanner takes a library, a power cut empties the game: Play would crash for ever.
#[test]
fn a_build_with_a_lost_or_cut_file_is_built_again() {
    let data = data("damaged", "");
    let out = data.join("build");
    let command = BuilderCommand::new(FAKE, &data);
    for damage in [|f: &Path| fs::remove_file(f), |f: &Path| fs::write(f, "")] {
        ensure_build(&command, &Job::default(), &mut |_| {}).unwrap();
        assert!(current_build(&out, "1.0.0").is_some());
        damage(&out.join("game bin/gt_game.bin")).unwrap();
        assert_eq!(current_build(&out, "1.0.0"), None);
    }
}

#[test]
fn a_build_json_of_another_builder_version_is_not_success() {
    let data = data("stale", "");
    let command = BuilderCommand::new(FAKE, &data);
    ensure_build(&command, &Job::default(), &mut |_| {}).unwrap();
    let manifest = data.join("build/build.json");
    let old = fs::read_to_string(&manifest).unwrap().replace(r#""version":"1.0.0""#, r#""version":"0.9.0""#);
    fs::write(&manifest, old).unwrap();
    fs::write(data.join("disc/fake.txt"), "stale").unwrap();
    let error = ensure_build(&command, &Job::default(), &mut |_| {}).unwrap_err();
    assert_eq!(error.code, E_BUILD_PROTOCOL);
}

#[test]
fn the_command_line_builds_in_the_data_folder_and_only_when_alone() {
    let data = data("cli", "");
    let gtlauncher = || {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_gtlauncher"));
        command.env("GT_BEYOND_HOME", &data).args(["--builder", FAKE, "--build"]);
        command.output().unwrap()
    };
    let held = lock_data_dir(&data).unwrap();
    let refused = gtlauncher();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("already running"));
    assert!(!data.join("build").exists());
    drop(held);
    assert!(gtlauncher().status.success());
    assert!(data.join("build/build.json").is_file());
}

#[test]
fn a_builder_that_does_not_finish_is_an_error() {
    let code = |name: &str, scenario: &str| build(&data(name, scenario)).0.unwrap_err().code;
    assert_eq!(code("no-done", "no-done"), E_BUILD_PROTOCOL);
    assert_eq!(code("error", "error"), "E_BUILD_INPUT");
    assert_eq!(code("garbage", "garbage"), E_BUILD_PROTOCOL);
    assert_eq!(code("escape", "escape"), E_BUILD_PROTOCOL, "a manifest outside the build folder");
    assert_eq!(code("escape-exe", "escape-exe"), E_BUILD_PROTOCOL, "an executable outside the build folder");
    assert_eq!(code("new-protocol", "new-protocol"), E_BUILD_PROTOCOL);
    let missing = BuilderCommand::new("no such builder", &data("missing", ""));
    assert_eq!(run_build(&missing, &Job::default(), &mut |_| {}).unwrap_err().code, E_BUILD_INTERNAL);
}

#[test]
fn the_show_has_slides_only_for_cars_with_a_picture() {
    let art = data("art", "").join("art");
    assert_eq!(show_cars(&art), []);
    fs::create_dir_all(&art).unwrap();
    fs::write(
        art.join("art.json"),
        r#"{"schema":"gt.art.v1","files":{"car.a":"car.a.png","car.c":"../c.png"},
            "cars":[{"code":"a","name":"Car A","fact":null},{"code":"b","name":"B","fact":null},{"code":"c","name":null,"fact":null}]}"#,
    )
    .unwrap();
    let slides = show_cars(&art);
    assert_eq!(slides.len(), 1);
    assert_eq!((slides[0].key.as_str(), slides[0].name.as_deref()), ("car.a", Some("Car A")));
}

#[cfg(unix)]
mod kill_tree {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// A process that exists and has not ended (a zombie has).
    fn alive(pid: u32) -> bool {
        fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| !rest.starts_with(['Z', 'X'])))
            .unwrap_or(false)
    }

    fn assert_gone(pids: &[u32]) {
        assert_eq!(pids.len(), 2, "the builder and its compiler");
        let end = Instant::now() + Duration::from_secs(2);
        while pids.iter().any(|&pid| alive(pid)) {
            assert!(Instant::now() < end, "still running after 2 s: {pids:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The `pids <builder> <compiler>` line of the fake builder.
    fn pids_in(text: &str) -> Vec<u32> {
        text.split_once("pids ")
            .map(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect())
            .unwrap_or_default()
    }

    /// Read a child's output until the pids appear.
    fn wait_for_pids(child: &mut Child) -> Vec<u32> {
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        for line in lines {
            let pids = pids_in(&line.unwrap());
            if !pids.is_empty() {
                assert!(pids.iter().all(|&pid| alive(pid)));
                return pids;
            }
        }
        panic!("no pids");
    }

    /// The builder first gets the chance to end its compilers itself; a deaf one is killed.
    #[test]
    fn cancel_closes_stdin_then_ends_the_builder_and_its_compiler() {
        for scenario in ["sleep", "deaf"] {
            let data = data(&format!("cancel-{scenario}"), scenario);
            let job = Job::default();
            let cancel = job.cancel.clone();
            let mut pids = Vec::new();
            let result = run_build(&BuilderCommand::new(FAKE, &data), &job, &mut |message| {
                if let BuildMessage::Log { text, .. } = message {
                    pids = pids_in(text);
                    assert!(pids.iter().all(|&pid| alive(pid)));
                    // SAFETY: plain system call. The group runs at the lowest priority.
                    assert!(pids.iter().all(|&pid| unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) } == 19));
                    cancel.store(true, Ordering::Relaxed);
                }
            });
            assert_eq!(result.unwrap_err().code, E_CANCELLED);
            assert_gone(&pids);
            assert_eq!(data.join("build/eof").exists(), scenario == "sleep", "{scenario}: saw stdin close");
        }
    }

    #[test]
    fn a_process_outside_the_group_holding_the_output_does_not_hang_the_run() {
        let (result, seen) = build(&data("stray", "stray"));
        let pids = seen.iter().find_map(|m| match m {
            BuildMessage::Log { text, .. } => Some(pids_in(text)),
            _ => None,
        });
        // SAFETY: plain system call; the stray is the fake's and is still waiting to be killed.
        unsafe { libc::kill(pids.unwrap()[1] as libc::pid_t, libc::SIGKILL) };
        result.unwrap();
    }

    #[test]
    fn cancel_ends_a_builder_that_hangs_on_version() {
        let data = data("version", "");
        let program = data.join("slow-build");
        std::os::unix::fs::symlink(FAKE, &program).unwrap();
        let job = Job::default();
        let cancel = job.cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            cancel.store(true, Ordering::Relaxed);
        });
        let result = ensure_build(&BuilderCommand::new(program, &data), &job, &mut |_| {});
        assert_eq!(result.unwrap_err().code, E_CANCELLED);
    }

    #[test]
    fn a_builder_that_dies_leaves_no_compiler() {
        let (result, seen) = build(&data("orphan", "orphan"));
        assert_eq!(result.unwrap_err().code, E_BUILD_INTERNAL);
        let pids = seen.iter().find_map(|m| match m {
            BuildMessage::Log { text, .. } => Some(pids_in(text)),
            _ => None,
        });
        assert_gone(&pids.unwrap());
    }

    #[test]
    fn a_dropped_stdin_pipe_ends_the_builder_and_its_compiler() {
        let data = data("eof", "sleep");
        let command = BuilderCommand::new(FAKE, &data);
        let mut child = Command::new(FAKE)
            .args(["build", "--disc"])
            .arg(&command.disc)
            .arg("--out")
            .arg(&command.out)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pids = wait_for_pids(&mut child);
        drop(child.stdin.take());
        assert_gone(&pids);
        child.wait().unwrap();
    }

    #[test]
    fn a_killed_launcher_leaves_no_builder_and_no_compiler() {
        let data = data("crash", "sleep");
        let mut launcher = Command::new(env!("CARGO_BIN_EXE_gtlauncher"))
            .arg("--data-root")
            .arg(&data)
            .args(["--builder", FAKE, "--build"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pids = wait_for_pids(&mut launcher);
        launcher.kill().unwrap(); // SIGKILL: none of the launcher's own code runs again
        launcher.wait().unwrap();
        assert_gone(&pids);
    }
}
