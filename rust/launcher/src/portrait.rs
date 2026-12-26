//! The car on Play's tray: the built game draws it from the player's own data
//! (`gt_native --car-portrait`) into the art folder. Without it the home screen shows the disc's
//! small picture, so a failure is one line in `logs/portrait.log` and nothing else.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use gtcore::launch::GameFiles;
use serde_json::Value;

const KEY: &str = "car.portrait";
const FILE: &str = "car.portrait.png";
const LIMIT: Duration = Duration::from_secs(60);

/// Draws the picture unless it is there, or there is no built game to draw it.
pub fn draw_car_portrait(data: &Path) {
    if let Err(problem) = draw(data) {
        let log = data.join("logs/portrait.log");
        if let Ok(mut log) = OpenOptions::new().append(true).create(true).open(log) {
            let _ = writeln!(log, "car portrait: {problem}");
        }
    }
}

fn draw(data: &Path) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let art = data.join("art");
    let list = art.join("art.json");
    // No art yet, or the picture is listed already.
    let Ok(bytes) = fs::read(&list) else { return Ok(()) };
    let mut manifest: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if manifest["files"][KEY].is_string() && art.join(FILE).is_file() {
        return Ok(());
    }
    let game = GameFiles::built(data).map_err(|e| e.message)?;
    if !game.executable.is_file() || !game.elf.is_file() {
        return Ok(());
    }
    let logs = data.join("logs");
    fs::create_dir_all(&logs).map_err(text)?;
    let part = art.join(format!("{FILE}.part"));
    let output = fs::File::create(logs.join("portrait.out.log")).map_err(text)?;
    let mut child = Command::new(&game.executable)
        .arg("--car-portrait")
        .arg(&part)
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
        .stderr(output)
        .spawn()
        .map_err(text)?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(text)? {
            break status;
        }
        if started.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("not drawn within {} s", LIMIT.as_secs()));
        }
        thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Err(status.to_string());
    }
    fs::rename(&part, art.join(FILE)).map_err(text)?;
    manifest["files"][KEY] = FILE.into();
    let next = art.join("art.json.part");
    fs::write(&next, manifest.to_string()).map_err(text)?;
    fs::rename(&next, &list).map_err(text)
}
