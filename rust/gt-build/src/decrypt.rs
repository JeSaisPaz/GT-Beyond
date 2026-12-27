//! The plain executable of the player's own disc copy, unpacked by [`gtcore::psp_module`].

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use gtcore::disc::{EXECUTABLE, is_the_executable};
use gtcore::psp_module::unpack_executable;
use gtcore::sha256_hex;

use crate::{CoreError, E_BUILD_DISK_FULL, E_BUILD_INPUT, E_BUILD_INTERNAL, Result};

const PLAIN_NAME: &str = "EBOOT.dec.BIN";

/// Unpacks the executable of the disc copy in `disc` (the folder holding `PSP_GAME`) into `out` and
/// answers the SHA-256 of the packed file. Nothing is written unless it holds the supported program.
pub fn unpack(disc: &Path, out: &Path) -> Result<String> {
    let file = disc.join("PSP_GAME").join(EXECUTABLE.path);
    let unreadable = |why: String| bad(format!("{}: {why}", file.display()));
    // The size first, so a wrong file is not read into memory whole.
    if fs::metadata(&file).map_err(|e| unreadable(e.to_string()))?.len() != EXECUTABLE.size {
        return Err(unreadable("not the supported disc's file".to_string()));
    }
    let bytes = fs::read(&file).map_err(|e| unreadable(e.to_string()))?;
    let elf = unpack_executable(&bytes).map_err(unreadable)?;
    if !is_the_executable(&elf) {
        return Err(unreadable("not the supported disc's program".to_string()));
    }

    fs::create_dir_all(out).map_err(|e| unwritable(out, e))?;
    let path = out.join(PLAIN_NAME);
    let part = out.join(format!("{PLAIN_NAME}.part"));
    fs::File::create(&part)
        .and_then(|mut file| file.write_all(&elf).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&part, &path))
        .map_err(|e| unwritable(&path, e))?;
    Ok(sha256_hex(&bytes))
}

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::new(E_BUILD_INPUT, message)
}

fn unwritable(path: &Path, error: std::io::Error) -> CoreError {
    let code = match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => E_BUILD_DISK_FULL,
        _ => E_BUILD_INTERNAL,
    };
    CoreError::new(code, format!("{}: {error}", path.display()))
}
