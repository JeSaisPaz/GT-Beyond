//! What a package installed is what Play starts. Beside `<mods>/<id>/<version>/`
//! a `.sha256` file holds the package's checksum, one over the unpacked files,
//! and one over their sizes and times so that unchanged files are not reread.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gtcore::settings::write_atomic;
use gtcore::{CoreError, Manifest, Result, sha256_hex};

use workshop_client::source::E_CHECKSUM;
use crate::state::E_INSTALL_IO;

fn io_err(path: &Path, e: std::io::Error) -> CoreError {
    CoreError::new(E_INSTALL_IO, format!("{}: {e}", path.display()))
}

fn sidecar(manifest: &Manifest) -> String {
    format!("{}.sha256", manifest.root)
}

/// The SHA-256 of the package an installed mod came from; `None` for a mod
/// installed from a folder.
pub fn installed_sha(manifest: &Manifest) -> Option<String> {
    let text = fs::read_to_string(sidecar(manifest)).ok()?;
    text.split_whitespace().next().map(str::to_string)
}

/// Every file under `dir`, sorted by path.
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(|e| io_err(&folder, e))? {
            let entry = entry.map_err(|e| io_err(&folder, e))?;
            let path = entry.path();
            // A link is not followed: packages hold none.
            if entry.file_type().map_err(|e| io_err(&path, e))?.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// One checksum over `line(file)` of every file, each with its path in `dir`.
fn over_files(dir: &Path, line: impl Fn(&Path, fs::Metadata) -> Result<String>) -> Result<String> {
    let mut text = String::new();
    for path in files(dir)? {
        let meta = fs::symlink_metadata(&path).map_err(|e| io_err(&path, e))?;
        let name = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy();
        text.push_str(&format!("{name}\0{}\n", line(&path, meta)?));
    }
    Ok(sha256_hex(text.as_bytes()))
}

fn contents(dir: &Path) -> Result<String> {
    over_files(dir, |path, meta| {
        if !meta.is_file() {
            return Err(CoreError::new(E_CHECKSUM, format!("not a file: {}", path.display())));
        }
        Ok(sha256_hex(&fs::read(path).map_err(|e| io_err(path, e))?))
    })
}

fn stamp(dir: &Path) -> Result<String> {
    over_files(dir, |path, meta| {
        let time = meta.modified().map_err(|e| io_err(path, e))?;
        let time = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Ok(format!("{} {time}", meta.len()))
    })
}

/// The `.sha256` text for the files in `unpacked`, which came from the package
/// with checksum `package`.
pub(crate) fn record(unpacked: &Path, package: &str) -> Result<String> {
    Ok(format!("{package} {} {}\n", contents(unpacked)?, stamp(unpacked)?))
}

/// Refuse to run `manifest` unless it is still what the package `pinned`
/// installed. `remember` keeps the new times of unchanged files.
pub(crate) fn verify(manifest: &Manifest, pinned: &str, remember: bool) -> Result<()> {
    let changed = || {
        let message = format!(
            "mod '{}' {} was changed since this preset pinned it; turn it off, delete {}, and add it again",
            manifest.id, manifest.version, manifest.root
        );
        CoreError::new(E_CHECKSUM, message).with_mod(&manifest.id)
    };
    let text = fs::read_to_string(sidecar(manifest)).map_err(|_| changed())?;
    let [package, files_sha, files_stamp] = text.split_whitespace().collect::<Vec<_>>()[..] else {
        return Err(changed());
    };
    if package != pinned {
        return Err(changed());
    }
    let root = Path::new(&manifest.root);
    let now = stamp(root)?;
    if now == files_stamp {
        return Ok(());
    }
    if contents(root)? != files_sha {
        return Err(changed());
    }
    if remember {
        let path = PathBuf::from(sidecar(manifest));
        write_atomic(&path, format!("{package} {files_sha} {now}\n").as_bytes()).map_err(|e| io_err(&path, e))?;
    }
    Ok(())
}
