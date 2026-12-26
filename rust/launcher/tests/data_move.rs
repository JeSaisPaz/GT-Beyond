//! Moving the data folder loses nothing, whatever stops it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gtcore::job::{E_CANCELLED, Job};
use launcher::data_move::{E_MOVE_DEST, E_MOVE_SPACE, copy_then_remove, destination, move_data};
use launcher::paths::{moved_to, set_moved_to};
use launcher::setup::SpaceProbe;

struct Free(u64);

impl SpaceProbe for Free {
    fn free(&self, _: &Path) -> gtcore::Result<u64> {
        Ok(self.0)
    }
}

const ROOMY: Free = Free(u64::MAX);

/// A scratch folder with a data folder `old` in it.
fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("gt-beyond-move-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let old = root.join("old");
    fs::create_dir_all(old.join("disc/USRDIR")).unwrap();
    fs::write(old.join("setup.json"), "{}").unwrap();
    fs::write(old.join("disc/USRDIR/GT.VOL"), vec![7u8; 4096]).unwrap();
    (fs::canonicalize(&root).unwrap(), fs::canonicalize(old).unwrap())
}

fn holds_the_data(dir: &Path) {
    assert_eq!(fs::read(dir.join("disc/USRDIR/GT.VOL")).unwrap(), vec![7u8; 4096]);
    assert!(dir.join("setup.json").is_file());
}

#[test]
fn the_destination_is_the_empty_folder_or_a_new_one_in_it() {
    let (root, old) = scratch("destination");
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("busy/GT Beyond")).unwrap();
    assert_eq!(destination(&old, &root.join("empty")).unwrap(), root.join("empty"));
    assert_eq!(destination(&old, &root.join("busy")).unwrap(), root.join("busy/GT Beyond"));
    fs::write(root.join("busy/GT Beyond/theirs.txt"), "x").unwrap();
    assert_eq!(destination(&old, &root.join("busy")).unwrap_err().code, E_MOVE_DEST);
    assert_eq!(destination(&old, &old.join("disc")).unwrap_err().code, E_MOVE_DEST);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_move_on_one_disk_carries_everything_and_repoints() {
    let (root, old) = scratch("rename");
    let new = root.join("new");
    move_data(&old, &new, &ROOMY, |to| set_moved_to(&root.join("pointer"), to), &Job::default()).unwrap();
    holds_the_data(&new);
    assert!(!old.exists());
    assert_eq!(moved_to(&root.join("pointer")), Some(new));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_copy_keeps_the_game_runnable_before_the_old_folder_goes() {
    use std::os::unix::fs::PermissionsExt;
    let (root, old) = scratch("copy");
    fs::write(old.join("gt_play"), "elf").unwrap();
    fs::set_permissions(old.join("gt_play"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("gt_play", old.join("latest")).unwrap();
    let new = root.join("new");
    copy_then_remove(&old, &new, &ROOMY, |_| Ok(()), &Job::default()).unwrap();
    holds_the_data(&new);
    assert_eq!(fs::metadata(new.join("gt_play")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::read_link(new.join("latest")).unwrap(), Path::new("gt_play"));
    assert!(!old.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_copy_that_is_stopped_leaves_the_old_folder_alone() {
    let (root, old) = scratch("stopped");
    let new = root.join("new");
    let refused = |_: &Path| Err(io::Error::other("the pointer cannot be written"));
    assert!(copy_then_remove(&old, &new, &ROOMY, refused, &Job::default()).is_err());
    holds_the_data(&old);
    assert!(!new.exists());

    let cancelled = Job::with_cancel(Arc::new(AtomicBool::new(true)), |_, _| {});
    let error = copy_then_remove(&old, &new, &ROOMY, |_| Ok(()), &cancelled).unwrap_err();
    assert_eq!(error.code, E_CANCELLED);
    holds_the_data(&old);
    assert!(!new.exists());

    let full = copy_then_remove(&old, &new, &Free(100), |_| Ok(()), &Job::default()).unwrap_err();
    assert_eq!(full.code, E_MOVE_SPACE);
    assert!(!new.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_rename_that_cannot_be_recorded_is_undone() {
    let (root, old) = scratch("undo");
    let new = root.join("new");
    let refused = |_: &Path| Err(io::Error::other("read-only home"));
    assert!(move_data(&old, &new, &ROOMY, refused, &Job::default()).is_err());
    holds_the_data(&old);
    assert!(!new.exists());
    fs::remove_dir_all(root).unwrap();
}
