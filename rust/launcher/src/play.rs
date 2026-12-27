//! Play: the game runs as a child process while the launcher's window is hidden and its pads
//! and menu music are silent (launch contract 1).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gtcore::launch::LaunchPlan;
use gtcore::{CoreError, Result};
use serde::Serialize;

use crate::lock::{E_SETUP_BUSY, lock_data_dir};

/// A game is already running from this data folder.
pub const E_PLAY_BUSY: &str = "E_PLAY_BUSY";
pub const E_PLAY_SPAWN: &str = "E_PLAY_SPAWN";
pub const E_PLAY_IO: &str = "E_PLAY_IO";

/// gt_native's exit status without a usable graphics driver (runtime/native/native_window.hpp).
const EXIT_NO_GRAPHICS: i32 = 4;
/// The player asked for a new start on the game's Mods page (runtime/mod/api/host_mods.cpp).
const EXIT_AGAIN: i32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "lowercase")]
pub enum PlayOutcome {
    /// The player closed the window or left through the game.
    Closed,
    /// The game wants to be started again, with what the player switched on its Mods page.
    Again,
    /// The game found no graphics driver that can show a picture.
    #[serde(rename = "no_graphics")]
    NoGraphics { log: PathBuf },
    /// The game ended any other way; `log` holds its log and what it printed, `mods` names the
    /// mods that were loaded: one that faults cannot be told apart from the others. `message` is
    /// the game's own last word about why it could not run.
    Crashed { status: String, message: Option<String>, log: PathBuf, mods: Vec<String> },
}

/// The launcher's controllers and menu sound.
pub trait PadCtl {
    fn set_active(&self, on: bool);
}

pub trait WindowCtl {
    fn hide(&self);
    fn show(&self);
}

/// Puts the launcher back however the game ended.
struct Away<'a> {
    pads: &'a dyn PadCtl,
    window: &'a dyn WindowCtl,
}

impl Drop for Away<'_> {
    fn drop(&mut self) {
        self.window.show();
        self.pads.set_active(true);
    }
}

/// Run the plan's game and wait for it to end. Every path in the plan must be absolute: the
/// game runs in `plan.cwd`.
pub fn play(plan: &LaunchPlan, pads: &dyn PadCtl, window: &dyn WindowCtl) -> Result<PlayOutcome> {
    let cwd = Path::new(&plan.cwd);
    let log = PathBuf::from(&plan.log);
    let logs = log.parent().unwrap_or(cwd);
    let printed = log.with_extension("out.log");
    let fail = |path: &Path, error: io::Error| CoreError::new(E_PLAY_IO, format!("{}: {error}", path.display()));
    // Held while the game runs: one game per data folder (the lock makes the folder).
    let _running = lock_data_dir(logs).map_err(|error| match error.code.as_str() {
        E_SETUP_BUSY => CoreError::new(E_PLAY_BUSY, "the game is already running"),
        _ => error,
    })?;
    fs::create_dir_all(cwd).map_err(|e| fail(cwd, e))?;
    let output = File::create(&printed).map_err(|e| fail(&printed, e))?;
    let errors = output.try_clone().map_err(|e| fail(&printed, e))?;

    window.hide();
    pads.set_active(false);
    let away = Away { pads, window };
    let mut command = Command::new(&plan.executable);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    let status = command
        .args(plan.argv.iter().skip(1))
        .current_dir(cwd)
        .envs(&plan.env)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(errors)
        .status()
        .map_err(|error| CoreError::new(E_PLAY_SPAWN, format!("{}: {error}", plan.executable)))?;
    drop(away);

    if status.success() {
        return Ok(PlayOutcome::Closed);
    }
    if status.code() == Some(EXIT_AGAIN) {
        return Ok(PlayOutcome::Again);
    }
    // The game's own log, then what it printed: one file to read or send.
    let said = fs::read(&printed).map_err(|e| fail(&printed, e))?;
    let mut all = OpenOptions::new().append(true).create(true).open(&log).map_err(|e| fail(&log, e))?;
    all.write_all(&said).map_err(|e| fail(&log, e))?;
    let message = String::from_utf8_lossy(&said).lines().rev().find_map(|l| l.strip_prefix("gt_native: ").map(str::to_string));
    if status.code() == Some(EXIT_NO_GRAPHICS) {
        return Ok(PlayOutcome::NoGraphics { log });
    }
    let mods = plan.badges.mods.iter().map(|m| m.name.clone()).collect();
    Ok(PlayOutcome::Crashed { status: status.to_string(), message, log, mods })
}
