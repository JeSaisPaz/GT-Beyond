//! IPC orchestration: while a data-folder move holds the move lock, opening the
//! launcher state and starting the game are refused.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use launcher::lock::{E_SETUP_BUSY, lock_move};
use launcher::play::{E_PLAY_BUSY, PadCtl, WindowCtl, play};
use launcher::state::{LauncherPaths, LauncherState};

/// The config-home env vars are per-process and tests run on parallel threads:
/// one test at a time points the move lock at its own folder.
static ENV: Mutex<()> = Mutex::new(());

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gt-beyond-ipc-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// The move lock lives next to the data-folder pointer, under the config home.
fn point_config_at(root: &Path) {
    let config = root.join("config");
    // SAFETY: callers hold ENV, so no other thread of this binary touches the env meanwhile.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("APPDATA", &config);
    }
}

fn test_paths(root: &Path) -> LauncherPaths {
    let state_dir = root.join("state");
    LauncherPaths {
        mods_dir: state_dir.join("mods"),
        data_root: root.join("data"),
        standard_memstick: root.join("memstick"),
        executable: Some("gt_play".to_string()),
        game_exe: None,
        state_dir,
    }
}

struct NoPads;

impl PadCtl for NoPads {
    fn set_active(&self, _: bool) {}
}

struct NoWindow;

impl WindowCtl for NoWindow {
    fn hide(&self) {}
    fn show(&self) {}
}

#[test]
fn open_is_refused_while_a_move_is_in_progress() {
    let _serial = ENV.lock().unwrap_or_else(|p| p.into_inner());
    let root = temp_root("open");
    point_config_at(&root);
    let moved = lock_move().unwrap();
    let error = LauncherState::open(test_paths(&root), None).err().unwrap();
    assert_eq!(error.code, E_SETUP_BUSY);
    drop(moved);
    // The move being over, the same folder opens again.
    LauncherState::open(test_paths(&root), None).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn play_is_refused_while_a_move_is_in_progress() {
    let _serial = ENV.lock().unwrap_or_else(|p| p.into_inner());
    let root = temp_root("play");
    point_config_at(&root);
    // A plan from before the move started.
    let plan = {
        let mut state = LauncherState::open(test_paths(&root), None).unwrap();
        state.launch_plan().unwrap()
    };
    let moved = lock_move().unwrap();
    let error = play(&plan, &NoPads, &NoWindow).unwrap_err();
    assert_eq!(error.code, E_PLAY_BUSY);
    drop(moved);
    let _ = fs::remove_dir_all(&root);
}
