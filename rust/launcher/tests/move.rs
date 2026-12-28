//! Moving the player's data folder, against everything that opens it. A file of its own: the place of
//! that folder comes from the environment.

use std::env::{remove_var, set_var};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gtcore::job::Job;
use launcher::data_move::{E_MOVE_SPACE, move_player_data};
use launcher::lock::{E_SETUP_BUSY, lock_data_dir, lock_game};
use launcher::paths::{self, E_DATA_MISSING};
use launcher::play::E_PLAY_BUSY;
use launcher::setup::DiskSpace;
use launcher::state::{LauncherPaths, LauncherState};
use launcher::uninstall::uninstall;

/// A computer of its own whose data folder holds a save; the tests take turns with the environment.
fn computer(name: &str) -> (PathBuf, PathBuf, MutexGuard<'static, ()>) {
    static ONE: Mutex<()> = Mutex::new(());
    let turn = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("move").join(format!("{name} é"));
    // Cross-built, it has no drive letter.
    let root = std::path::absolute(root).unwrap();
    let _ = fs::remove_dir_all(&root);
    unsafe {
        remove_var("GT_BEYOND_HOME");
        for name in ["XDG_CONFIG_HOME", "APPDATA"] {
            set_var(name, root.join("config"));
        }
        for name in ["XDG_DATA_HOME", "LOCALAPPDATA"] {
            set_var(name, root.join("share"));
        }
    }
    let data = paths::data_dir().unwrap();
    fs::create_dir_all(data.join("memstick/PSP/SAVEDATA/UCES01245-A")).unwrap();
    fs::write(data.join("memstick/PSP/SAVEDATA/UCES01245-A/GAME.DAT"), "10 hours").unwrap();
    (root, data, turn)
}

fn open(data: &Path) -> gtcore::Result<LauncherState> {
    LauncherState::open(LauncherPaths::new(data), None)
}

fn read(data: &Path) -> gtcore::Result<LauncherState> {
    LauncherState::open_read_only(LauncherPaths::new(data), None)
}

fn move_to(data: &Path, to: &Path) -> gtcore::Result<()> {
    move_player_data(data, to, &paths::pointer().unwrap(), &DiskSpace, &Job::default())
}

/// What `gtlauncher` with `args` says when it fails.
fn refusal(args: &[&str]) -> String {
    let done = Command::new(env!("CARGO_BIN_EXE_gtlauncher")).args(args).output().unwrap();
    assert!(!done.status.success(), "{args:?} worked");
    String::from_utf8_lossy(&done.stderr).into_owned()
}

#[test]
fn a_folder_somebody_has_open_does_not_move() {
    let (root, data, _turn) = computer("open");
    let to = root.join("new");
    // A second launcher that came between, a command that only reads, any number of them.
    for open in [open, read] {
        let state = open(&data).unwrap();
        let reader = read(&data).unwrap();
        assert_eq!(move_to(&data, &to).unwrap_err().code, E_SETUP_BUSY);
        drop(state);
        assert_eq!(move_to(&data, &to).unwrap_err().code, E_SETUP_BUSY);
        drop(reader);
    }
    // The rebuild at the start, the art's, --setup and --build take only the folder's lock.
    let held = lock_data_dir(&data).unwrap();
    assert_eq!(move_to(&data, &to).unwrap_err().code, E_SETUP_BUSY);
    drop(held);
    // A game that outlived its launcher.
    let game = lock_game(&data.join("logs")).unwrap();
    assert_eq!(move_to(&data, &to).unwrap_err().code, E_PLAY_BUSY);
    drop(game);
    assert!(data.join("memstick/PSP/SAVEDATA/UCES01245-A/GAME.DAT").is_file() && !to.exists());
    move_to(&data, &to).unwrap();
    assert_eq!(fs::read_to_string(to.join("memstick/PSP/SAVEDATA/UCES01245-A/GAME.DAT")).unwrap(), "10 hours");
    assert_eq!(paths::data_dir().unwrap(), to);
    assert!(open(&to).is_ok());
}

/// 30 seconds to an old hard disk are enough for the player to click the icon a second time.
#[cfg(target_os = "linux")] // where another disk is always at hand
#[test]
fn nothing_opens_the_folder_while_it_moves() {
    let (_root, data, _turn) = computer("moving");
    fs::write(data.join("setup.json"), "{}").unwrap();
    let (at, to) = (data.to_str().unwrap().to_string(), Path::new("/dev/shm").join(format!("gt-beyond-move-{}", std::process::id())));
    let tried = std::cell::Cell::new(false);
    // The free space is asked in the middle of the move, before the first file is copied.
    struct Then<'a>(&'a dyn Fn());
    impl launcher::setup::SpaceProbe for Then<'_> {
        fn free(&self, _: &Path) -> gtcore::Result<u64> {
            (self.0)();
            Ok(0)
        }
    }
    let during = || {
        tried.set(true);
        for code in [
            open(&data).map(drop).unwrap_err().code,
            read(&data).map(drop).unwrap_err().code,
            lock_data_dir(&data).map(drop).unwrap_err().code,
            uninstall(&data, paths::pointer().as_deref(), &[]).unwrap_err().code,
            move_to(&data, &to).unwrap_err().code,
        ] {
            assert_eq!(code, E_SETUP_BUSY);
        }
        for command in [&["--setup", "no.iso"][..], &["--build"], &["--print-launch-plan", "--state-dir", &at, "--data-root", &at]] {
            assert!(refusal(command).contains("moving its data folder"), "{command:?}: {}", refusal(command));
        }
    };
    let moved = move_player_data(&data, &to, &paths::pointer().unwrap(), &Then(&during), &Job::default());
    assert!(tried.get(), "nothing was tried during the move: {moved:?}");
    assert_eq!(moved.unwrap_err().code, E_MOVE_SPACE);
    assert!(open(&data).is_ok(), "a move that failed leaves the folder usable");
}

#[test]
fn a_drive_that_is_not_there_is_said_and_no_new_folder_is_made() {
    let (root, data, _turn) = computer("drive");
    let to = root.join("usb/GT Beyond");
    fs::create_dir_all(root.join("usb")).unwrap();
    move_to(&data, &to).unwrap();
    fs::rename(root.join("usb"), root.join("pulled out")).unwrap();
    let missing = paths::data_dir().unwrap_err();
    assert_eq!((missing.code.as_str(), missing.message.as_str()), (E_DATA_MISSING, to.to_str().unwrap()));
    assert!(refusal(&["--build"]).contains(E_DATA_MISSING));
    assert!(!data.exists(), "a new, empty folder");
    // Plugged in again.
    fs::rename(root.join("pulled out"), root.join("usb")).unwrap();
    assert_eq!(paths::data_dir().unwrap(), to);
    // Or never again: the player starts anew.
    fs::rename(root.join("usb"), root.join("pulled out")).unwrap();
    paths::forget_moved().unwrap();
    assert_eq!(paths::data_dir().unwrap(), data);
    paths::forget_moved().unwrap();
}

#[test]
fn uninstalling_leaves_nothing_of_the_lock() {
    let (root, data, _turn) = computer("uninstall");
    drop(open(&data).unwrap());
    let reader = read(&data).unwrap();
    assert!(paths::pointer().unwrap().with_extension("lock").is_file());
    drop(reader);
    fs::write(data.join("launcher.json"), "{}").unwrap();
    uninstall(&data, paths::pointer().as_deref(), &[]).unwrap();
    assert_eq!(fs::read_dir(root.join("config")).unwrap().count(), 0);
    assert!(data.join("memstick/PSP/SAVEDATA/UCES01245-A/GAME.DAT").is_file());
}
