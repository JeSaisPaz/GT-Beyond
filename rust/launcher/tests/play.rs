//! Play against a fake game (a shell script), and the launch plan against the real game's
//! flag parser when `GT_NATIVE_BIN` names a built `gt_native`.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use gtcore::art::Lang;
use gtcore::launch::{GameFiles, LaunchPlan};
use gtcore::settings::{RendererMode, ScreenMode};
use launcher::play::{E_PLAY_BUSY, E_PLAY_SPAWN, PadCtl, PlayOutcome, WindowCtl, play};
use launcher::state::{LauncherPaths, LauncherState};

/// One at a time: a script cannot be run while another test's fork still has it open.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A fresh data folder with a space and non-ASCII letters.
fn root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("play").join(format!("{name} é 中"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A game that records how it was started beside itself, then runs `body`.
fn fake_game(root: &Path, body: &str) -> PathBuf {
    let path = root.join("game.sh");
    let record = r#"d=$(dirname "$0"); printf '%s\n' "$@" >"$d/argv"; pwd >"$d/cwd"; env | grep '^GT_' | sort >"$d/env"
test -e "$d/muted" && : >"$d/was_muted""#;
    fs::write(&path, format!("#!/bin/sh\n{record}\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn open(root: &Path, executable: &Path) -> LauncherState {
    let paths = LauncherPaths {
        state_dir: root.join("state"),
        mods_dir: root.join("state/mods"),
        data_root: root.to_path_buf(),
        standard_memstick: root.join("memstick"),
        executable: Some(executable.to_str().unwrap().to_string()),
        game_exe: None,
    };
    LauncherState::open(paths, None).unwrap()
}

/// The pads and the window, noting what is asked of them; `muted` exists while they are quiet.
struct Screen {
    muted: PathBuf,
    events: Mutex<Vec<&'static str>>,
}

impl Screen {
    fn new(root: &Path) -> Self {
        Self { muted: root.join("muted"), events: Mutex::default() }
    }

    fn note(&self, event: &'static str) {
        self.events.lock().unwrap().push(event);
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().unwrap().clone()
    }
}

impl PadCtl for Screen {
    fn set_active(&self, on: bool) {
        if on {
            self.note("unmute");
            let _ = fs::remove_file(&self.muted);
        } else {
            self.note("mute");
            fs::write(&self.muted, "").unwrap();
        }
    }
}

impl WindowCtl for Screen {
    fn hide(&self) {
        self.note("hide");
    }

    fn show(&self) {
        self.note("show");
    }
}

const AROUND_THE_GAME: [&str; 4] = ["hide", "mute", "show", "unmute"];

fn lines(path: PathBuf) -> Vec<String> {
    fs::read_to_string(path).unwrap().lines().map(str::to_string).collect()
}

#[test]
fn a_closed_game_brings_the_launcher_back_with_pads_muted_while_it_ran() {
    let _one = one();
    let root = root("closed");
    let game = fake_game(&root, "exit 0");
    let mut state = open(&root, &game);
    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    assert_eq!(screen.events(), AROUND_THE_GAME);
    assert!(root.join("was_muted").exists(), "pads muted while the game runs");
    let plan = state.launch_plan().unwrap();
    assert_eq!(lines(root.join("argv")), plan.argv[1..], "the arguments arrive unchanged");
    // `pwd` names the folder behind any link on the way to it.
    let cwd = PathBuf::from(&lines(root.join("cwd"))[0]);
    assert_eq!(cwd.canonicalize().unwrap(), root.join("game").canonicalize().unwrap());
    let env = lines(root.join("env")).join("\n");
    for name in ["GT_FONT_DIR=", "GT_GE_RECIP_TABLES="] {
        assert!(env.contains(&format!("{name}{}", root.to_str().unwrap())), "{env}");
    }
}

#[test]
fn a_failed_or_killed_game_is_a_crash_with_the_log() {
    let _one = one();
    for (name, body, status) in [("failed", "echo 'gt_native: boom' >&2; exit 3", "3"), ("killed", "kill -KILL $$", "SIGKILL")] {
        let root = root(name);
        let game = fake_game(&root, body);
        let screen = Screen::new(&root);
        let outcome = open(&root, &game).play(&screen, &screen).unwrap();
        let PlayOutcome::Crashed { status: said, message, log, .. } = outcome else { panic!("{name}: {outcome:?}") };
        assert!(said.contains(status), "{said}");
        assert_eq!(message.as_deref(), (name == "failed").then_some("boom"), "the game's own reason");
        assert_eq!(log, root.join("logs/play.log"));
        assert!(log.is_file());
        if name == "failed" {
            assert!(fs::read_to_string(log).unwrap().contains("boom"), "what the game printed is in the log");
        }
        assert_eq!(screen.events(), AROUND_THE_GAME);
    }
}

#[test]
fn a_game_without_a_graphics_driver_is_told_apart_from_a_crash() {
    let _one = one();
    let root = root("no-graphics");
    let game = fake_game(&root, "echo 'gt_native: no working graphics driver was found' >&2; exit 4");
    let screen = Screen::new(&root);
    let outcome = open(&root, &game).play(&screen, &screen).unwrap();
    let log = root.join("logs/play.log");
    assert!(fs::read_to_string(&log).unwrap().contains("graphics driver"), "what the game printed is in the log");
    assert_eq!(outcome, PlayOutcome::NoGraphics { log });
    assert_eq!(screen.events(), AROUND_THE_GAME);
}

#[test]
fn the_window_comes_back_when_the_game_cannot_start() {
    let _one = one();
    let root = root("no-game");
    let screen = Screen::new(&root);
    let error = open(&root, &root.join("not built/gt_native")).play(&screen, &screen).unwrap_err();
    assert_eq!(error.code, E_PLAY_SPAWN);
    assert_eq!(screen.events(), AROUND_THE_GAME);
}

#[test]
fn a_second_play_is_refused_while_one_runs() {
    let _one = one();
    let root = root("busy");
    let game = fake_game(&root, r#"while [ ! -e "$d/stop" ]; do sleep 0.05; done"#);
    let mut state = open(&root, &game);
    state.paths.data_root = root.clone();
    let plan: LaunchPlan = state.launch_plan().unwrap();
    let screen = Screen::new(&root);
    thread::scope(|scope| {
        let first = scope.spawn(|| play(&plan, &screen, &screen));
        let end = Instant::now() + Duration::from_secs(10);
        while !root.join("env").exists() {
            assert!(Instant::now() < end, "the game did not start");
            thread::sleep(Duration::from_millis(10));
        }
        let other = Screen::new(&root);
        assert_eq!(play(&plan, &other, &other).unwrap_err().code, E_PLAY_BUSY);
        assert_eq!(other.events(), [""; 0], "a refused play touches nothing");
        fs::write(root.join("stop"), "").unwrap();
        assert_eq!(first.join().unwrap().unwrap(), PlayOutcome::Closed);
    });
}

#[test]
fn what_the_game_wrote_to_the_settings_is_what_the_launcher_reads_afterwards() {
    let _one = one();
    let root = root("settings");
    let written = r#"{"schema":"gt.settings.v3","renderer":"gpu","resolution":1440,"enhancements":false,"ram_mb":32,"controls":"controls.ini","build_target":"recompiled","screen_mode":"fullscreen","language":"fr"}"#;
    let game = fake_game(&root, &format!(r#"printf '%s' '{written}' >"$d/state/settings.json""#));
    let mut state = open(&root, &game);
    let screen = Screen::new(&root);
    state.play(&screen, &screen).unwrap();
    assert_eq!(
        (state.settings.resolution, state.settings.screen_mode, state.settings.language),
        (1440, ScreenMode::Fullscreen, Lang::Fr)
    );
}

#[test]
fn settings_the_launcher_cannot_read_do_not_turn_a_race_into_a_failure() {
    let _one = one();
    let root = root("odd-settings");
    let game = fake_game(&root, r#"echo '{"schema":"gt.settings.v9"}' >"$d/state/settings.json""#);
    let mut state = open(&root, &game);
    let before = state.settings.clone();
    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    assert_eq!(state.settings, before);
}

#[test]
fn a_development_game_uses_the_checkout_around_it_and_a_built_one_build_json() {
    let root = root("files");
    let checkout = root.join("GT Beyond");
    fs::create_dir_all(checkout.join("build")).unwrap();
    fs::create_dir_all(checkout.join("work/psp-fonts")).unwrap();
    fs::write(checkout.join("build/EBOOT.dec.BIN"), "elf").unwrap();
    let exe = checkout.join("work/lanes/x/gt_native");
    let files = GameFiles::development(&exe).unwrap();
    assert_eq!(files.executable, exe);
    assert_eq!(files.elf, checkout.join("build/EBOOT.dec.BIN"));
    assert_eq!(files.fonts, checkout.join("work/psp-fonts"));
    assert_eq!(files.recip_tables, checkout.join("work/hw/ge/recip_tables.txt"));
    assert_eq!(files.folder, checkout, "a development game finds schemas/patches in its checkout");
    assert!(GameFiles::development(&root.join("elsewhere/gt_native")).is_err());

    let data = root.join("data");
    fs::create_dir_all(data.join("build")).unwrap();
    assert_eq!(GameFiles::built(&data).unwrap().executable, data.join("build/gt_native"));
    fs::write(data.join("build/build.json"), r#"{"executable":"bin/game","elf":"bin/game.elf"}"#).unwrap();
    let built = GameFiles::built(&data).unwrap();
    assert_eq!((built.executable, built.elf), (data.join("build/bin/game"), data.join("build/bin/game.elf")));
    fs::write(data.join("build/build.json"), r#"{"executable":"../game","elf":"game.elf"}"#).unwrap();
    assert!(GameFiles::built(&data).is_err(), "outside the build folder");
}

/// `gt_native <the plan's arguments> --help` ends 0 only if it knows every one of them.
#[test]
fn the_real_game_accepts_the_launch_plan() {
    let Some(binary) = std::env::var_os("GT_NATIVE_BIN").map(PathBuf::from) else {
        eprintln!("skipped: set GT_NATIVE_BIN to a built gt_native");
        return;
    };
    let _one = one();
    let root = root("parser");
    let mut state = open(&root, &binary);
    state.create_preset("samples", "Samples", None).unwrap();
    state.select_profile("samples").unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods/samples/car-price-spec");
    state.install_from_dir(&sample).unwrap();
    state.enable_mod("car-price-spec").unwrap();
    state.settings.renderer = RendererMode::Gpu;
    state.settings.resolution = 1080;
    state.settings.screen_mode = ScreenMode::Fullscreen;
    state.settings.language = Lang::Es;
    let plan = state.launch_plan().unwrap();
    assert!(plan.argv.iter().any(|a| a == "--mods-enabled") && plan.argv.iter().any(|a| a == "--settings"));
    let exit_with = |extra: &[&str]| {
        let status = Command::new(&binary).args(&plan.argv[1..]).args(extra).arg("--help").output().unwrap().status;
        status.code()
    };
    assert_eq!(exit_with(&[]), Some(0), "{:?}", plan.argv);
    assert_eq!(exit_with(&["--rendering", "exact"]), Some(2), "the check can fail");
}
