use std::fs;
use std::path::{Path, PathBuf};

use launcher::lock::lock_data_dir;
use launcher::uninstall::uninstall;

fn write(root: &Path, name: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, name).unwrap();
}

/// Every file under `root`, as paths from it.
fn files(root: &Path, dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).into_iter().flatten() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(root, &path, found);
        } else {
            found.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
        }
    }
    found.sort();
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gt-beyond-uninstall-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    root
}

#[test]
fn only_the_saves_and_what_is_not_ours_stay() {
    let root = scratch("all");
    for name in [
        "data/setup.json",
        "data/disc/PSP_GAME/USRDIR/GT.VOL",
        "data/build/gt_native",
        "data/game/controls.ini",
        "data/mods/a/mod.toml",
        "data/liveries/a.night.txt",
        "data/liveries/0a/car.gtcar",
        "data/settings.json",
        "data/settings.json.bad",
        "data/memstick/PSP/SAVEDATA/S/DATA.BIN",
        "data/memstick/PSP/GAME/x",
        "data/profiles/p/profile.json",
        "data/profiles/p/memstick/PSP/SAVEDATA/S/DATA.BIN",
        "data/profiles/p/data/mod.bin",
        "data/backups/p/S/DATA.BIN",
        "data/holiday.jpg",
        "config/GT Beyond/data-folder",
        "config/GT Beyond/data-folder.lock",
        "cache/webview/x",
    ] {
        write(&root, name);
    }
    let data = root.join("data");
    let pointer = root.join("config/GT Beyond/data-folder");
    let web = [root.join("cache/webview")];

    let running = lock_data_dir(&data.join("logs")).unwrap();
    assert!(uninstall(&data, Some(&pointer), &web).is_err(), "a running game keeps its files");
    assert!(data.join("disc").is_dir() && pointer.is_file());
    drop(running);

    uninstall(&data, Some(&pointer), &web).unwrap();
    let mut left = Vec::new();
    files(&root, &root, &mut left);
    assert_eq!(
        left,
        [
            "data/backups/p/S/DATA.BIN",
            "data/holiday.jpg",
            "data/memstick/PSP/SAVEDATA/S/DATA.BIN",
            "data/profiles/p/data/mod.bin",
            "data/profiles/p/memstick/PSP/SAVEDATA/S/DATA.BIN",
        ]
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_second_uninstall_finishes_what_an_open_log_stopped() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("again");
    let data = root.join("data");
    for name in ["setup.json", "launcher.json", "logs/held/play.log"] {
        write(&data, name);
    }
    let held = data.join("logs/held");
    fs::set_permissions(&held, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(uninstall(&data, None, &[]).is_err());
    fs::set_permissions(&held, fs::Permissions::from_mode(0o755)).unwrap();
    uninstall(&data, None, &[]).unwrap();
    assert!(!data.exists(), "nothing of ours is left");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_folder_that_is_not_gt_beyond_data_is_left_alone() {
    let root = scratch("other");
    write(&root, "build/thesis.tex");
    uninstall(&root, None, &[]).unwrap();
    assert!(root.join("build/thesis.tex").is_file());
    fs::remove_dir_all(root).unwrap();
}
