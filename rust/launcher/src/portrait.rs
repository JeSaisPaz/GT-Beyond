//! The car on Play's tray: the built game draws it from the player's own data
//! (`gt_native --car-portrait`) into `art/portraits`, once for each car. Without it the home screen
//! shows the disc's small picture, so a failure is one line in `logs/portrait.log` and nothing else.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use gtcore::art::{ListedCar, portrait_png};
use gtcore::launch::GameFiles;

use crate::build::tree::Tree;

/// The car until the player chooses another one.
pub const DEFAULT_CAR: &str = "r34_gtr_v_99";
const LIMIT: Duration = Duration::from_secs(180);

/// The car to show for the stored choice: a code the disc does not have counts as none.
pub fn shown_car<'a>(cars: &'a [ListedCar], chosen: &str) -> Option<&'a ListedCar> {
    let find = |code: &str| cars.iter().find(|car| car.code == code);
    find(chosen).or_else(|| find(DEFAULT_CAR)).or(cars.first())
}

/// Where the game's drawing of `code` is kept.
pub fn portrait_file(data: &Path, code: &str) -> PathBuf {
    data.join("art/portraits").join(format!("{code}.png"))
}

/// Removes what a launcher that died while drawing left behind, 0.1.0's too. Only while the data
/// folder is locked and nothing is drawn.
pub fn sweep(data: &Path) {
    for folder in ["art", "art/portraits"] {
        for entry in fs::read_dir(data.join(folder)).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "drawn" || e == "part") {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Has the game draw one car at a time; a newer request ends the one before.
pub struct Portraits {
    wanted: Mutex<Wanted>,
    /// Held while drawing: the cars that could not be drawn, not tried again until the next start.
    failed: Mutex<BTreeSet<String>>,
    limit: Duration,
}

#[derive(Default)]
struct Wanted {
    code: String,
    pauses: usize,
}

impl Default for Portraits {
    fn default() -> Self {
        Self::with_limit(LIMIT)
    }
}

/// Nothing is drawn while it lives.
pub struct Pause<'a>(&'a Portraits);

impl Drop for Pause<'_> {
    fn drop(&mut self) {
        lock(&self.0.wanted).pauses -= 1;
    }
}

/// A file that is gone again however the drawing ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // Windows may hold the file of a process just ended for a moment.
        for _ in 0..40 {
            match fs::remove_file(&self.0) {
                Err(e) if e.kind() != ErrorKind::NotFound => thread::sleep(Duration::from_millis(50)),
                _ => return,
            }
        }
    }
}

fn note(data: &Path, code: &str, problem: &str) {
    if let Ok(mut log) = OpenOptions::new().append(true).create(true).open(data.join("logs/portrait.log")) {
        let _ = writeln!(log, "car portrait: {code}: {problem}");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Portraits {
    /// `limit`: how long one drawing may take.
    pub fn with_limit(limit: Duration) -> Self {
        Self { wanted: Mutex::default(), failed: Mutex::default(), limit }
    }

    fn wants(&self, code: &str) -> bool {
        lock(&self.wanted).code == code
    }

    /// Draws `code` unless it is there; true when its picture is. False when it cannot be drawn, was
    /// stopped, or another car was asked for meanwhile.
    pub fn draw(&self, data: &Path, code: &str) -> bool {
        {
            let mut wanted = lock(&self.wanted);
            if wanted.pauses > 0 {
                return false;
            }
            wanted.code = code.to_string();
        }
        let mut failed = lock(&self.failed);
        let file = portrait_file(data, code);
        if code == DEFAULT_CAR && !file.is_file() {
            // GT Beyond 0.1.0 kept its only picture here.
            let _ = fs::create_dir_all(data.join("art/portraits"));
            let _ = fs::rename(data.join("art/car.portrait.png"), &file);
        }
        if file.is_file() {
            return true;
        }
        if failed.contains(code) || !self.wants(code) {
            return false;
        }
        self.run(data, code, &file).unwrap_or_else(|problem| {
            failed.insert(code.to_string());
            note(data, code, &problem);
            false
        })
    }

    /// Ends the drawing in hand and waits until its process and files are gone. The next one can start
    /// once the pause is dropped.
    pub fn pause(&self) -> Pause<'_> {
        {
            let mut wanted = lock(&self.wanted);
            wanted.pauses += 1;
            wanted.code.clear();
        }
        drop(lock(&self.failed));
        Pause(self)
    }

    /// False when there is no built game, `code` is no longer wanted, or the time ran out: a busy PC
    /// is no fault of the car, so it may be tried again.
    fn run(&self, data: &Path, code: &str, file: &Path) -> Result<bool, String> {
        let text = |e: std::io::Error| e.to_string();
        let game = GameFiles::built(data).map_err(|e| e.message)?;
        if !game.executable.is_file() || !game.elf.is_file() {
            return Ok(false);
        }
        let logs = data.join("logs");
        fs::create_dir_all(&logs).map_err(text)?;
        fs::create_dir_all(data.join("art/portraits")).map_err(text)?;
        // Before the process, so that it is gone when they are removed.
        let (drawn, part) = (Scratch(file.with_extension("drawn")), Scratch(file.with_extension("part")));
        let output = fs::File::create(logs.join("portrait.out.log")).map_err(text)?;
        let mut command = Command::new(&game.executable);
        // A launcher that is killed takes the game with it, as the job object does on Windows.
        // SAFETY: a plain system call between fork and exec. This thread outlives the game.
        #[cfg(target_os = "linux")]
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        command
            .arg("--car-portrait")
            .arg(&drawn.0)
            .args(["--car", code])
            .arg("--game")
            .arg(data.join("disc"))
            .arg("--elf")
            .arg(&game.elf)
            .arg("--log")
            .arg(logs.join("portrait.log"))
            .current_dir(&game.folder)
            .env("GT_GE_RECIP_TABLES", &game.recip_tables)
            .stdin(Stdio::null())
            .stdout(output.try_clone().map_err(text)?)
            .stderr(output);
        let mut tree = Tree::spawn(command).map_err(text)?;
        let started = Instant::now();
        let status = loop {
            if let Some(status) = tree.child.try_wait().map_err(text)? {
                break status;
            }
            let late = started.elapsed() > self.limit;
            if late || !self.wants(code) {
                tree.kill();
                if late {
                    note(data, code, &format!("not drawn within {} s", self.limit.as_secs()));
                }
                return Ok(false);
            }
            thread::sleep(Duration::from_millis(50));
        };
        if !status.success() {
            return Err(status.to_string());
        }
        let small = portrait_png(&fs::read(&drawn.0).map_err(text)?).map_err(|e| e.message)?;
        fs::write(&part.0, small).map_err(text)?;
        fs::rename(&part.0, file).map_err(text)?;
        Ok(true)
    }
}
