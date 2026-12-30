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
use carpaint::Layouts;
use carpaint::made::prepare_launch;
use gtcore::job::Job;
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

#[test]
fn a_mod_switched_off_in_the_game_is_off_when_it_starts_again() {
    let _one = one();
    let root = root("switches");
    // The first run switches the mod off and asks for a new start; the second just ends.
    let game = fake_game(
        &root,
        r#"p="$d/profiles/p"; cp "$p/mods.json" "$d/list$(ls "$d" | grep -c '^list')"
test -e "$d/list1" && exit 0
printf '{"sample-dealer-of-the-day":false,"no-such-mod":true}' >"$p/mods.wanted.json"; exit 5"#,
    );
    let mut state = open(&root, &game);
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods/samples/dealer-of-the-day");
    let id = state.install_from_dir(&sample).unwrap().mod_id;
    state.enable_mod(&id).unwrap();
    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    let on = |file: &str| {
        let list: serde_json::Value = serde_json::from_str(&fs::read_to_string(root.join(file)).unwrap()).unwrap();
        list["mods"].as_array().unwrap().iter().find(|m| m["id"] == id.as_str()).unwrap()["on"].as_bool().unwrap()
    };
    assert_eq!((on("list0"), on("list1")), (true, false));
    assert!(state.active_profile_config().unwrap().enabled.is_empty());
    assert!(!root.join("profiles/p/mods.wanted.json").exists());
}

/// Preset "p" with the sample mod on, and a game that keeps the list its Mods page would show.
fn with_a_mod(root: &Path) -> (LauncherState, String) {
    let game = fake_game(root, r#"cp "$d/profiles/p/mods.json" "$d/list""#);
    let mut state = open(root, &game);
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods/samples/dealer-of-the-day");
    let id = state.install_from_dir(&sample).unwrap().mod_id;
    state.enable_mod(&id).unwrap();
    (state, id)
}

fn shown_as_on(root: &Path, id: &str) -> bool {
    let list: serde_json::Value = serde_json::from_str(&fs::read_to_string(root.join("list")).unwrap()).unwrap();
    list["mods"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap()["on"].as_bool().unwrap()
}

#[test]
fn the_mods_page_shows_the_presets_switches_when_started_without_mods() {
    let _one = one();
    let root = root("without-mods-list");
    let (mut state, id) = with_a_mod(&root);
    let screen = Screen::new(&root);
    let plan = state.prepare_play_without_mods().unwrap();
    launcher::play::play(&plan, &screen, &screen).unwrap();
    assert!(shown_as_on(&root, &id));
}

#[test]
fn switches_of_a_game_whose_end_nobody_saw_count_at_the_next_start() {
    let _one = one();
    let root = root("switches-left");
    let (mut state, id) = with_a_mod(&root);
    // The launcher was ended while the game ran: what was switched there is still waiting.
    fs::create_dir_all(root.join("profiles/p")).unwrap();
    fs::write(root.join("profiles/p/mods.wanted.json"), format!("{{\"{id}\":false}}")).unwrap();
    let screen = Screen::new(&root);
    state.play(&screen, &screen).unwrap();
    assert!(!shown_as_on(&root, &id));
    assert!(!state.active_profile_config().unwrap().enabled.contains(&id));
    assert!(!root.join("profiles/p/mods.wanted.json").exists());
}

/// The launcher crashes during a race: the game goes on and still has the save to itself.
#[cfg(target_os = "linux")]
#[test]
fn a_game_that_outlives_its_launcher_keeps_the_save_to_itself() {
    let _one = one();
    let root = root("outlives");
    let game = fake_game(&root, r#"echo $$ >"$d/pid"; while [ ! -e "$d/stop" ]; do sleep 0.05; done; : >"$d/ended""#);
    let wait_for = |name: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while !fs::read(root.join(name)).is_ok_and(|text| name == "ended" || text.ends_with(b"\n")) {
            assert!(Instant::now() < end, "no {name}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let mut launcher = Command::new(env!("CARGO_BIN_EXE_gtlauncher"))
        .args(["--state-dir", root.join("state").to_str().unwrap(), "--data-root", root.to_str().unwrap()])
        .args(["--standard-memstick", root.join("memstick").to_str().unwrap()])
        .args(["--server", "", "--executable", game.to_str().unwrap(), "--launch"])
        .spawn()
        .unwrap();
    wait_for("pid");
    launcher.kill().unwrap();
    launcher.wait().unwrap();

    let mut again = open(&root, &game);
    let screen = Screen::new(&root);
    assert_eq!(again.play(&screen, &screen).unwrap_err().code, E_PLAY_BUSY);
    let psp = root.join("psp/UCES01245-GAMEDAT");
    fs::create_dir_all(&psp).unwrap();
    fs::write(psp.join("PARAM.SFO"), "sfo").unwrap();
    assert_eq!(again.import_saves(&root.join("psp")).unwrap_err().code, E_PLAY_BUSY);

    fs::write(root.join("stop"), "").unwrap();
    wait_for("ended");
    // The process ends a moment after its last word.
    let end = Instant::now() + Duration::from_secs(10);
    while again.import_saves(&root.join("psp")).is_err() {
        assert!(Instant::now() < end, "still busy");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_livery_that_cannot_be_painted_does_not_stop_the_game() {
    let _one = one();
    let root = root("livery");
    let (mut state, id) = with_a_mod(&root);
    let made = |plan: &LaunchPlan| plan.argv.iter().position(|a| a == "--made-dir").map(|at| plan.argv[at + 1].clone());
    assert_eq!(made(&state.launch_plan().unwrap()), None, "no mod with a livery");

    let folder = PathBuf::from(&state.launch_plan().unwrap().badges.mods.iter().find(|m| m.id == id).unwrap().path);
    fs::create_dir_all(folder.join("liveries")).unwrap();
    fs::write(folder.join("liveries/x.toml"), "schema = 1").unwrap();
    let plan = state.launch_plan().unwrap();
    assert_eq!(made(&plan), plan.made_dir);
    assert_eq!(plan.made_dir.as_deref(), Some(&*root.join("liveries").to_string_lossy()));
    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    assert!(lines(root.join("argv")).contains(&"--made-dir".to_string()));
}

#[path = "../../trackprep/tests/common/mod.rs"]
mod tracks;

#[test]
fn tracks_that_cannot_be_made_are_named_and_do_not_stop_the_game() {
    let _one = one();
    let root = root("track");
    let (mut state, id) = with_a_mod(&root);
    let flag = |plan: &LaunchPlan| plan.argv.iter().position(|a| a == "--tracks-dir").map(|at| plan.argv[at + 1].clone());
    assert_eq!(flag(&state.launch_plan().unwrap()), None, "no mod with a track");

    let folder = PathBuf::from(&state.launch_plan().unwrap().badges.mods.iter().find(|m| m.id == id).unwrap().path);
    let track = tracks::of(&tracks::roads::ring(), &root);
    let file = tracks::put(&track, folder.parent().unwrap(), folder.file_name().unwrap().to_str().unwrap(), "ring");
    fs::write(file.with_file_name("broken.gttrack"), "x").unwrap();
    let plan = state.launch_plan().unwrap();
    assert_eq!(flag(&plan), plan.tracks_dir);
    let cache = PathBuf::from(plan.tracks_dir.as_ref().unwrap());
    assert_eq!(cache, root.join("tracks"));

    // Without the builder, which makes them (`gt-build/tests/track_helper.rs`).
    let said = trackprep::prepare_launch(&plan, &root, Path::new(""), &Job::default()).unwrap();
    let said: Vec<_> = said.iter().map(|p| (p.id.as_str(), p.code.as_str())).collect();
    assert_eq!(said, [("broken", trackprep::E_TRACK_FILE), ("ring", trackprep::E_TRACK_IO)]);
    assert!(!cache.join(format!("{id}.ring.txt")).exists());

    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    assert!(lines(root.join("argv")).contains(&"--tracks-dir".to_string()));
}

#[test]
fn without_the_other_mod_the_livery_is_off() {
    let _one = one();
    let root = root("other-mod");
    let (mut state, id) = with_a_mod(&root);
    let mut install = |name: &str, more: &str, livery: &str| {
        let dir = root.join("from").join(name);
        fs::create_dir_all(dir.join("liveries")).unwrap();
        let toml = format!("id = \"{name}\"\nname = \"The {name}\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"UCES01245@2.00\"\napi = \"^1.7\"\n{more}");
        fs::write(dir.join("mod.toml"), toml).unwrap();
        if livery.is_empty() {
            fs::remove_dir(dir.join("liveries")).unwrap();
        } else {
            fs::write(dir.join("liveries/night.toml"), livery).unwrap();
        }
        state.install_from_dir(&dir).unwrap();
        state.enable_mod(name).unwrap();
    };
    install("fox-pack", "", "");
    let livery = format!("schema = \"gt.livery.v1\"\nname = \"Night\"\ncar = \"fox-pack:fox\"\nbase = \"#1c4fa0\"\ncar_sha256 = \"{}\"\n", "0".repeat(64));
    install("night", "depends = [\"fox-pack\"]\n", &livery);
    install("more", "depends = [\"night\"]\n", "");
    let running = |state: &mut LauncherState| {
        let plan = state.prepare_play().unwrap();
        let on: Vec<String> = plan.badges.mods.iter().map(|m| m.id.clone()).collect();
        (on, plan.left_out.iter().map(ToString::to_string).collect::<Vec<_>>(), plan.save_dir)
    };
    let (on, left, save) = running(&mut state);
    assert_eq!((on.len(), left), (4, vec![]));
    let left = prepare_launch(&state.prepare_play().unwrap(), &root, &Layouts::here(), &Job::default()).unwrap();
    assert!(left.len() == 1 && left[0].code == "E_LIVERY_OTHER_CAR" && left[0].message.contains("fox-pack 1.0.0 has no car fox"), "{left:?}");

    // Switched off, and then its folder is gone: said each time, and every other mod is on.
    let needs = |id: &str, other: &str| format!("The {id} needs the mod {other}, which is not on");
    state.disable_mod("fox-pack").unwrap();
    let wanted = vec![needs("night", "The fox-pack"), needs("more", "The night")];
    assert_eq!(running(&mut state), (vec![id.clone()], wanted.clone(), save.clone()));
    state.enable_mod("fox-pack").unwrap();
    assert_eq!(running(&mut state).0.len(), 4, "back as it was");
    let folder = state.paths.mods_dir.join("fox-pack");
    fs::rename(&folder, root.join("away")).unwrap();
    let (on, left, _) = running(&mut state);
    let gone = "fox-pack is not installed".to_string();
    assert_eq!((on, left), (vec![id.clone()], vec![gone, needs("night", "fox-pack"), needs("more", "The night")]));
    fs::rename(root.join("away"), &folder).unwrap();
    assert_eq!(running(&mut state).0.len(), 4);

    // Installed under another GT Beyond, whose library was older or newer.
    let toml = folder.join("1.0.0/mod.toml");
    let was = fs::read_to_string(&toml).unwrap();
    for (api, why) in [("~1.6", "was made for an older GT Beyond and needs an update"), ("^1.99", "needs a newer GT Beyond")] {
        fs::write(&toml, was.replace("^1.7", api)).unwrap();
        let (on, left, _) = running(&mut state);
        assert_eq!((on, left), (vec![id.clone()], vec![format!("The fox-pack {why}"), needs("night", "The fox-pack"), needs("more", "The night")]));
    }
    fs::write(&toml, was).unwrap();

    // With none of its mods left the preset keeps its save.
    state.disable_mod(&id).unwrap();
    state.disable_mod("fox-pack").unwrap();
    let (on, left, same) = running(&mut state);
    assert_eq!((on, left, same), (vec![], wanted, save));
}

#[test]
fn painted_cars_go_when_no_mod_has_used_them_for_long() {
    let _one = one();
    let root = root("old-cars");
    let mut state = open(&root, &fake_game(&root, "exit 0"));
    let car = |digit: &str, days: u64| {
        let folder = root.join("liveries").join(digit.repeat(64));
        fs::create_dir_all(&folder).unwrap();
        let list = fs::File::create(folder.join("files.json")).unwrap();
        list.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 24 * 3600)).unwrap();
        folder
    };
    let (old, new) = (car("a", 31), car("b", 29));
    let screen = Screen::new(&root);
    assert_eq!(state.play(&screen, &screen).unwrap(), PlayOutcome::Closed);
    assert!(!old.exists() && new.is_dir());
}

#[test]
fn a_mod_whose_disc_is_not_converted_is_off_with_what_needs_it_and_keeps_the_save() {
    let _one = one();
    let root = root("disc");
    let (mut state, id) = with_a_mod(&root);
    let part = "0".repeat(64);
    let disc = format!(
        "[disc]\ngame = \"gtx\"\nname = \"Gran Turismo 3\"\nconverter = \"c.wasm\"\nmakes = [\"tracks\"]\nspace = 1\n\
         [[disc.versions]]\nlabel = \"Europe\"\nboot = \"SCES_502.94\"\npart = \"{part}\"\n"
    );
    for (name, more) in [("rings", disc.as_str()), ("night", "depends = [\"rings\"]\n")] {
        let dir = root.join("from").join(name);
        fs::create_dir_all(&dir).unwrap();
        let toml = format!("id = \"{name}\"\nname = \"The {name}\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"UCES01245@2.00\"\napi = \"^1.8\"\n{more}");
        fs::write(dir.join("mod.toml"), toml).unwrap();
        fs::write(dir.join("c.wasm"), b"\0asm").unwrap();
        state.install_from_dir(&dir).unwrap();
        state.enable_mod(name).unwrap();
    }
    assert_eq!(state.disc_mods(&state.active_profile.clone()).unwrap().len(), 1);
    let plan = state.prepare_play().unwrap();
    let on: Vec<&str> = plan.badges.mods.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(on, [id.as_str()]);
    let left: Vec<String> = plan.left_out.iter().map(ToString::to_string).collect();
    assert_eq!(left, ["The rings needs the disc image of Gran Turismo 3", "The night needs the mod The rings, which is not on"]);
    // The reason of the conversion takes the place of "no image".
    let failed = gtcore::launch::LeftOut {
        mod_id: "rings".into(),
        name: "The rings".into(),
        why: gtcore::launch::WhyLeftOut::ConvertCancelled,
    };
    let preset = state.active_profile.clone();
    assert_eq!(state.prepare_play_after_discs(&preset, std::slice::from_ref(&failed)).unwrap().left_out[0], failed);
    // Without it the game still has the preset's save for mods.
    state.disable_mod(&id).unwrap();
    assert_eq!(state.prepare_play().unwrap().save_dir, plan.save_dir);
}
