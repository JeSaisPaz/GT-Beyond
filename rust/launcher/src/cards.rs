//! The graphics cards the built game can draw on, as it names them (`gt_native --list-gpus`).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Starting every driver takes a second or two.
const LIMIT: Duration = Duration::from_secs(20);

/// None when the game cannot say: a build from before the question, or no Vulkan.
pub fn graphics_cards(executable: &Path) -> Vec<String> {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    let child = command.arg("--list-gpus").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else { return Vec::new() };
    let started = Instant::now();
    let done = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if started.elapsed() < LIMIT => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let mut names = Vec::new();
    if done && let Some(mut said) = child.stdout.take() {
        // A few names: they fit into the pipe while it runs.
        let _ = said.read_to_end(&mut names);
    }
    String::from_utf8_lossy(&names).lines().map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_games_answer_and_an_old_builds_refusal() {
        let folder = std::env::temp_dir().join(format!("gt-cards-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let game = |name: &str, body: &str| {
            let path = folder.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let new = game("new", "[ \"$1\" = --list-gpus ] && printf 'NVIDIA GeForce RTX 2070\\r\\nllvmpipe\\n'");
        assert_eq!(graphics_cards(&new), ["NVIDIA GeForce RTX 2070", "llvmpipe"]);
        assert!(graphics_cards(&game("old", "echo usage; exit 2")).is_empty());
        assert!(graphics_cards(&folder.join("none")).is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }
}
