//! Moving the data folder. Nothing of the old folder is removed before the new one holds it all
//! and the launcher has been told where it is; a move that fails or is cancelled leaves the old
//! folder as it was. "Holds" means on the disk, not in the system's memory: a power cut or a pulled
//! drive right after the move must not cost the only copy.

use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use gtcore::job::Job;
use gtcore::{CoreError, Result};

use crate::lock;
use crate::paths;
use crate::setup::SpaceProbe;

pub const E_MOVE_DEST: &str = "E_MOVE_DEST";
pub const E_MOVE_SPACE: &str = "E_MOVE_SPACE";
pub const E_MOVE_IO: &str = "E_MOVE_IO";

#[cfg(test)]
thread_local!(static SYNCED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) });

/// Forces `file`, which is `path`, to the disk.
pub(crate) fn sync_file(file: &File, path: &Path) -> io::Result<()> {
    file.sync_all()?;
    #[cfg(test)]
    SYNCED.with_borrow_mut(|all| all.push(path.to_path_buf()));
    let _ = path;
    Ok(())
}

/// Forces the names in `dir` to the disk. Windows has no such call for a folder.
pub(crate) fn sync_folder(dir: &Path) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    match sync_file(&File::open(dir)?, dir) {
        // Some network and foreign file systems do not know it for folders either.
        Err(e) if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported) => Ok(()),
        done => done,
    }
}

fn io_error(path: &Path, error: io::Error) -> CoreError {
    CoreError::new(E_MOVE_IO, format!("{}: {error}", path.display()))
}

fn is_empty_dir(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// Where the data goes when the player picks the folder `chosen`: into it when it is empty,
/// else into a `GT Beyond` folder in it, which must be empty or new. Neither may lie in the other.
pub fn destination(from: &Path, chosen: &Path) -> Result<PathBuf> {
    let refuse = |why: &str| Err(CoreError::new(E_MOVE_DEST, format!("{}: {why}", chosen.display())));
    let within = |dir: PathBuf| if is_empty_dir(chosen) { dir } else { dir.join("GT Beyond") };
    let real = within(fs::canonicalize(chosen).map_err(|e| io_error(chosen, e))?);
    let from = fs::canonicalize(from).map_err(|e| io_error(from, e))?;
    // The canonical path only compares: on Windows it is a \\?\ path, which the game and the compiler cannot use.
    let to = within(std::path::absolute(chosen).map_err(|e| io_error(chosen, e))?);
    if real.starts_with(&from) || from.starts_with(&real) {
        return refuse("the data folder cannot move into itself");
    }
    if to.exists() && !is_empty_dir(&to) {
        return refuse("there are files there already");
    }
    Ok(to)
}

/// Moves the player's data folder `from` to `to` (from [`destination`]) and writes the new place into
/// `pointer`. Refused while a launcher, a command or a game has the folder open; nothing can open it
/// before the move is done. The caller has closed its own.
pub fn move_player_data(from: &Path, to: &Path, pointer: &Path, space: &dyn SpaceProbe, job: &Job) -> Result<()> {
    let _alone = lock::alone(pointer)?;
    // Not kept: Windows does not rename a folder with an open file in it. No game can start any more.
    drop(lock::lock_game(&from.join("logs"))?);
    move_data(from, to, space, |to| paths::set_moved_to(pointer, to), job)
}

/// Moves `from` to `to` (from [`destination`]) and then calls `repoint`. On the same disk the
/// folder is renamed; otherwise it is copied, checked, repointed and only then removed.
pub fn move_data(
    from: &Path,
    to: &Path,
    space: &dyn SpaceProbe,
    repoint: impl Fn(&Path) -> io::Result<()>,
    job: &Job,
) -> Result<()> {
    job.check()?;
    // An empty folder in the way would stop the rename on Windows.
    if is_empty_dir(to) {
        fs::remove_dir(to).map_err(|e| io_error(to, e))?;
    }
    match fs::rename(from, to) {
        Ok(()) => sync_folder(to.parent().unwrap_or(to)).and_then(|()| repoint(to)).map_err(|error| match fs::rename(to, from) {
            Ok(()) => io_error(to, error),
            Err(back) => io_error(to, io::Error::other(format!("{error}; the data is there now ({back})"))),
        }),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(from, to, space, repoint, job),
        Err(error) => Err(io_error(to, error)),
    }
}

/// The move across disks. `job` counts bytes.
pub fn copy_then_remove(
    from: &Path,
    to: &Path,
    space: &dyn SpaceProbe,
    repoint: impl Fn(&Path) -> io::Result<()>,
    job: &Job,
) -> Result<()> {
    let total = size(from)?;
    let parent = to.parent().unwrap_or(to);
    let free = space.free(parent)?;
    if free < total {
        return Err(CoreError::new(
            E_MOVE_SPACE,
            format!("{}: {} MB free, {} MB needed", parent.display(), free >> 20, total >> 20),
        ));
    }
    // `to` is new (checked by `destination`), so what a failed copy leaves is all ours.
    fs::create_dir(to).map_err(|e| io_error(to, e))?;
    let mut done = 0;
    let copied = copy_tree(from, to, &mut done, total, job)
        .and_then(|()| sync_folder(parent).map_err(|e| io_error(parent, e)))
        .and_then(|()| job.check())
        .and_then(|()| repoint(to).map_err(|e| io_error(to, e)));
    if let Err(error) = copied {
        if let Err(left) = fs::remove_dir_all(to) {
            eprintln!("move: {}: {left}", to.display());
        }
        return Err(error);
    }
    // The launcher uses the new folder from now on: what cannot be removed only takes room.
    if let Err(error) = fs::remove_dir_all(from) {
        eprintln!("move: the old folder {} is left: {error}", from.display());
    }
    Ok(())
}

/// Bytes of the files under `dir`, links not followed.
fn size(dir: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(dir).map_err(|e| io_error(dir, e))? {
        let entry = entry.map_err(|e| io_error(dir, e))?;
        let meta = entry.metadata().map_err(|e| io_error(&entry.path(), e))?;
        total += if meta.is_dir() { size(&entry.path())? } else { meta.len() };
    }
    Ok(total)
}

fn copy_tree(from: &Path, to: &Path, done: &mut u64, total: u64, job: &Job) -> Result<()> {
    for entry in fs::read_dir(from).map_err(|e| io_error(from, e))? {
        job.check()?;
        let entry = entry.map_err(|e| io_error(from, e))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| io_error(&source, e))?;
        if kind.is_dir() {
            fs::create_dir(&target).map_err(|e| io_error(&target, e))?;
            copy_tree(&source, &target, done, total, job)?;
        } else if kind.is_symlink() {
            copy_link(&source, &target).map_err(|e| io_error(&target, e))?;
        } else {
            let meta = entry.metadata().map_err(|e| io_error(&source, e))?;
            let length = copy_file(&source, &meta, &target).map_err(|e| io_error(&target, e))?;
            if length != meta.len() {
                return Err(io_error(&target, io::Error::other("the copy is short")));
            }
            *done += length;
            job.report(*done, total);
        }
    }
    sync_folder(to).map_err(|e| io_error(to, e))
}

/// Copies one file through to the disk, with its permissions, so that the built game stays runnable.
fn copy_file(source: &Path, meta: &fs::Metadata, target: &Path) -> io::Result<u64> {
    let mut out = File::create(target)?;
    let length = io::copy(&mut BufReader::with_capacity(1 << 20, File::open(source)?), &mut out)?;
    // Only a convenience: mods whose times changed are read again before the next game.
    let _ = meta.modified().and_then(|time| out.set_modified(time));
    sync_file(&out, target)?;
    fs::set_permissions(target, meta.permissions())?;
    Ok(length)
}

#[cfg(unix)]
fn copy_link(source: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(source)?, target)
}

#[cfg(windows)]
fn copy_link(source: &Path, target: &Path) -> io::Result<()> {
    let link = fs::read_link(source)?;
    if fs::metadata(source).is_ok_and(|m| m.is_dir()) {
        std::os::windows::fs::symlink_dir(link, target)
    } else {
        std::os::windows::fs::symlink_file(link, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A power cut or a pulled drive after the move: whatever the old folder held is on the disk before it goes.
    #[test]
    fn everything_is_on_the_disk_before_the_old_folder_goes() {
        let root = std::env::temp_dir().join(format!("gt-beyond-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (old, new, pointer) = (root.join("old"), root.join("new"), root.join("config/data-folder"));
        fs::create_dir_all(old.join("memstick/PSP")).unwrap();
        fs::write(old.join("memstick/PSP/GAME.DAT"), "10 hours").unwrap();
        fs::write(old.join("setup.json"), "{}").unwrap();
        let everything = ["", "setup.json", "memstick", "memstick/PSP", "memstick/PSP/GAME.DAT"].map(|p| new.join(p));
        let synced = |path: &Path| SYNCED.with_borrow(|all| all.iter().any(|p| p.components().eq(path.components())));
        let repoint = |to: &Path| {
            for path in &everything {
                assert!(synced(path) || (cfg!(windows) && path.is_dir()), "{} is not on the disk", path.display());
            }
            paths::set_moved_to(&pointer, to)
        };
        copy_then_remove(&old, &new, &crate::setup::DiskSpace, repoint, &Job::default()).unwrap();
        assert!(synced(&pointer.with_extension("part")));
        assert!(!old.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
