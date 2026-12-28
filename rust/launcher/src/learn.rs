//! The lessons' "Test in game": the game with one script, on a copy of the preset's save, and what
//! the script did, read from the game's log. The player's presets and save are not touched.
//! Also the medals, kept in `<data>/learn.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gtcore::launch::{LaunchPlan, ProfileConfig, build_launch_plan, save_dir_for};
use gtcore::saves::reset_saves;
use gtcore::settings::write_atomic;
use gtcore::{CoreError, Manifest, Result};
use serde::Serialize;

use crate::play::{PadCtl, PlayOutcome, WindowCtl, play};
use crate::state::LauncherState;

pub const E_LEARN_IO: &str = "E_LEARN_IO";
/// The unlisted preset the lessons run as, and the mod in it.
const PRESET: &str = "gtts-lesson";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LessonRun {
    /// What the script did: the game's `[gtts]` lines without the tag, and as `log ...` what the script wrote with
    /// `log()` or the error that ended it.
    pub trace: Vec<String>,
    /// Why the game did not load the script, if it did not.
    pub skipped: Option<String>,
    pub outcome: PlayOutcome,
}

fn fail(path: &Path, error: io::Error) -> CoreError {
    CoreError::new(E_LEARN_IO, format!("{}: {error}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic(path, bytes).map_err(|e| fail(path, e))
}

/// The plan of a game that runs the lesson's script alone: `source` and `adc` are what the window
/// compiled.
pub fn lesson_plan(state: &mut LauncherState, source: &str, adc: &[u8]) -> Result<LaunchPlan> {
    let absolute = |path: &Path| std::path::absolute(path).map_err(|e| fail(path, e));
    state.paths.data_root = absolute(&state.paths.data_root)?;
    state.paths.standard_memstick = absolute(&state.paths.standard_memstick)?;
    state.paths.state_dir = absolute(&state.paths.state_dir)?;
    let folder = state.paths.data_root.join("learn").join(PRESET);
    let manifest = format!(
        "id = \"{PRESET}\"\nname = \"Lesson\"\nversion = \"0.1.0\"\nauthor = \"GT Beyond\"\ngame = \"UCES01245@2.00\"\napi = \"^1\"\n"
    );
    write(&folder.join("mod.toml"), manifest.as_bytes())?;
    write(&folder.join("scripts/main.ts"), source.as_bytes())?;
    write(&folder.join("build/adc/scripts/main.adc"), adc)?;
    let manifest = Manifest::load(&folder)?;

    // A fresh copy of the save every time, so that a lesson starts from the same career.
    let preset = state.active_profile_config()?;
    let data = &state.paths.data_root;
    let save = save_dir_for(&preset.id, data, &state.paths.standard_memstick, !preset.enabled.is_empty())?;
    let copy = save_dir_for(PRESET, data, &state.paths.standard_memstick, true)?;
    let source_save = save.is_dir().then_some(save);
    reset_saves(&copy, source_save.as_deref(), &state.backup_dir(PRESET))?;

    let mut profile = ProfileConfig::new(PRESET, "Lesson");
    profile.enabled.push(PRESET.to_string());
    let paths = state.launch_paths()?;
    build_launch_plan(&profile, &[manifest], &state.settings, &paths)
}

/// Runs a lesson's plan and reads what the script did.
pub fn run_lesson(plan: &LaunchPlan, pads: &dyn PadCtl, window: &dyn WindowCtl) -> Result<LessonRun> {
    let outcome = play(plan, pads, window)?;
    let printed = PathBuf::from(&plan.log).with_extension("out.log");
    let text = fs::read(&printed).map_err(|e| fail(&printed, e))?;
    Ok(read_run(&String::from_utf8_lossy(&text), outcome))
}

fn read_run(printed: &str, outcome: PlayOutcome) -> LessonRun {
    let own = format!("[mods] {PRESET}: ");
    let script = format!("{own}scripts/main.ts skipped: ");
    let did = |line: &str| {
        if let Some(said) = line.strip_prefix("[gtts] ") {
            return Some(said.to_string());
        }
        // Not the report of the script being loaded or left out.
        let said = line.strip_prefix(&own).filter(|said| !said.starts_with("scripts/") || said.contains(" line "))?;
        Some(format!("log {said}"))
    };
    LessonRun {
        trace: printed.lines().filter_map(did).collect(),
        skipped: printed.lines().find_map(|line| line.strip_prefix(&script)).map(str::to_string),
        outcome,
    }
}

/// How well each passed lesson went: 1 bronze, 2 silver, 3 gold. A damaged file counts as none.
pub fn medals(data: &Path) -> Result<BTreeMap<String, u8>> {
    let path = data.join("learn.json");
    match fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            BTreeMap::new()
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(fail(&path, error)),
    }
}

/// Keeps the best medal of `lesson`.
pub fn award(data: &Path, lesson: &str, medal: u8) -> Result<BTreeMap<String, u8>> {
    let mut all = medals(data)?;
    let best = all.entry(lesson.to_string()).or_insert(medal);
    *best = (*best).max(medal);
    let text = serde_json::to_vec_pretty(&all).expect("medals serialize");
    write(&data.join("learn.json"), &text)?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_what_the_script_did_and_why_it_was_skipped() {
        let printed = "[mods] gtts-lesson 0.1.0\n[gtts] event menu_open GTTopRoot\n[gtts] notify hi\nnoise\n";
        let run = read_run(printed, PlayOutcome::Closed);
        assert_eq!(run.trace, ["event menu_open GTTopRoot", "notify hi"]);
        assert_eq!(run.skipped, None);
        let printed = "[mods] gtts-lesson: scripts/main.ts loaded\n[mods] gtts-lesson: kept: visits\n[mods] other: no\n\
                       [mods] gtts-lesson: scripts/main.ts line 3: calls nil. The mod is off until the next start.\n";
        assert_eq!(
            read_run(printed, PlayOutcome::Closed).trace,
            ["log kept: visits", "log scripts/main.ts line 3: calls nil. The mod is off until the next start."],
        );
        let printed = "[mods] gtts-lesson: scripts/main.ts skipped: it uses gtts:cars::x\n";
        assert_eq!(read_run(printed, PlayOutcome::Closed).skipped.as_deref(), Some("it uses gtts:cars::x"));
    }

    #[test]
    fn a_damaged_medal_file_counts_as_none_and_is_written_anew() {
        let data = std::env::temp_dir().join(format!("gtts-medals-cut-{}", std::process::id()));
        award(&data, "pay", 2).unwrap();
        fs::write(data.join("learn.json"), "{\n").unwrap();
        assert!(medals(&data).unwrap().is_empty());
        award(&data, "tiles", 1).unwrap();
        assert_eq!(medals(&data).unwrap()["tiles"], 1);
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_medal_only_gets_better() {
        let data = std::env::temp_dir().join(format!("gtts-medals-{}", std::process::id()));
        award(&data, "pay", 2).unwrap();
        assert_eq!(award(&data, "pay", 1).unwrap()["pay"], 2);
        assert_eq!(award(&data, "pay", 3).unwrap()["pay"], 3);
        assert_eq!(medals(&data).unwrap()["pay"], 3);
        fs::remove_dir_all(data).unwrap();
    }
}
