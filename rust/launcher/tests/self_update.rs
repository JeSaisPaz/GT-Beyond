//! Which program GT Beyond's own update replaces, and how.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use gtcore::Result;
use launcher::self_update::{E_UPDATE_FOLDER, E_UPDATE_SIGNATURE, E_UPDATE_SPACE, Started, check_place, replace};
use launcher::setup::SpaceProbe;

struct Free(u64);

impl SpaceProbe for Free {
    fn free(&self, _: &Path) -> Result<u64> {
        Ok(self.0)
    }
}

const OLD: &[u8] = b"\x7fELF old";
const NEW: &[u8] = b"\x7fELF new";

fn scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("gtlauncher-self-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    fs::canonicalize(folder).unwrap()
}

#[test]
fn only_a_released_appimage_that_runs_us_is_replaced() {
    let root = scratch("started");
    let (app, mount) = (root.join("GT Beyond.AppImage"), root.join("mount"));
    fs::create_dir_all(mount.join("usr/bin")).unwrap();
    fs::write(mount.join("usr/bin/gt-beyond"), "").unwrap();
    fs::write(&app, OLD).unwrap();
    let started = Started {
        released: true,
        exe: mount.join("usr/bin/gt-beyond"),
        no_update: None,
        appimage: Some(app.clone().into()),
        appdir: Some(mount.into()),
    };
    assert_eq!(started.replaceable().as_ref(), Some(&app));
    // A link is followed, so that it still leads to the program afterwards.
    let link = root.join("link");
    symlink(&app, &link).unwrap();
    assert_eq!(Started { appimage: Some(link.into()), ..started.clone() }.replaceable().as_ref(), Some(&app));

    let not = [
        ("a development build", Started { released: false, ..started.clone() }),
        ("switched off", Started { no_update: Some("1".into()), ..started.clone() }),
        ("not an AppImage", Started { appimage: None, appdir: None, ..started.clone() }),
        // An unpacked copy, started from a terminal that is itself an AppImage.
        ("somebody else's AppImage", Started { exe: app.clone(), ..started.clone() }),
        ("an AppImage that is gone", Started { appimage: Some(root.join("gone").into()), ..started.clone() }),
    ];
    for (what, started) in not {
        assert_eq!(started.replaceable(), None, "{what}");
    }
    assert!(Started { no_update: Some("".into()), ..started }.replaceable().is_some());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_new_program_takes_the_place_and_the_rights_of_the_old() {
    let root = scratch("replace");
    let app = root.join("GT Beyond.AppImage");
    fs::write(&app, OLD).unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o750)).unwrap();
    // The program that runs keeps its own file.
    let running = fs::File::open(&app).unwrap();

    assert_eq!(replace(&app, b"MZ a setup").unwrap_err().code, E_UPDATE_SIGNATURE);
    assert_eq!(fs::read(&app).unwrap(), OLD);

    check_place(&app, &Free(1 << 30)).unwrap();
    replace(&app, NEW).unwrap();
    assert_eq!(fs::read(&app).unwrap(), NEW);
    assert_eq!(fs::metadata(&app).unwrap().permissions().mode() & 0o777, 0o750);
    assert_eq!(std::io::read_to_string(running).unwrap().as_bytes(), OLD);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_full_disk_or_a_locked_folder_leaves_the_old_program() {
    let root = scratch("place");
    let app = root.join("GT Beyond.AppImage");
    fs::write(&app, OLD).unwrap();
    assert_eq!(check_place(&app, &Free(3)).unwrap_err().code, E_UPDATE_SPACE);

    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
    let error = check_place(&app, &Free(1 << 30)).unwrap_err();
    // The page shows the message: where to put the download.
    assert_eq!((error.code.as_str(), Path::new(&error.message)), (E_UPDATE_FOLDER, root.as_path()));
    assert_eq!(replace(&app, NEW).unwrap_err().code, E_UPDATE_FOLDER);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fs::read(&app).unwrap(), OLD);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}
