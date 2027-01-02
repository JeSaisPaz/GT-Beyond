//! `gt-fake-build`: stands in for `gt-build` (protocol 1) in the tests. What it does is read
//! from `<disc>/fake.txt`; no file means a good build. Like the real builder it must end
//! itself and its compilers when its stdin closes.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio, exit};
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    match args.first().and_then(|a| a.to_str()) {
        Some("--version") => {
            // Run through a link named `slow-build`, it hangs here, like a builder a virus
            // scanner holds.
            if std::env::args_os().next().is_some_and(|name| Path::new(&name).ends_with("slow-build")) {
                sleep_for_ever();
            }
            say("gt-fake-build 1.0.0");
        }
        Some("--compiler") => sleep_for_ever(),
        Some("tracks") => {
            let (Some(disc), Some(out)) = (value("--disc"), value("--out")) else { exit(2) };
            let (disc, out) = (Path::new(disc), Path::new(out));
            let scenario = fs::read_to_string(disc.join("fake.txt")).unwrap_or_default();
            let marker = out.join("eof");
            thread::spawn(move || {
                let _ = io::copy(&mut io::stdin(), &mut io::sink());
                let _ = fs::write(marker, "");
                end_tree();
            });
            say(r#"{"type":"hello","protocol":1,"builder":"gt-fake-build","version":"1.0.0","launch_contract":1}"#);
            say(r#"{"type":"phase","id":"join"}"#);
            if scenario == "tracks-error" {
                say(r#"{"type":"error","code":"E_TRACK_INPUT","message":"pack is broken"}"#);
                exit(1);
            }
            say(r#"{"type":"progress","fraction":0.5,"done":1,"total":2}"#);
            fs::create_dir_all(out.join("t")).unwrap();
            fs::write(out.join("t/0123456789abcdef0123456789abcdef.gtt"), b"GTHT").unwrap();
            fs::write(out.join("index.tsv"), "1\t1\nkey\tabc\tfile\n").unwrap();
            say(r#"{"type":"progress","fraction":1.0,"done":2,"total":2}"#);
            say(r#"{"type":"done","manifest":""}"#);
        }
        Some("build") => {
            let (Some(disc), Some(out)) = (value("--disc"), value("--out")) else { exit(2) };
            let (disc, out) = (Path::new(disc), Path::new(out));
            let scenario = fs::read_to_string(disc.join("fake.txt")).unwrap_or_default();
            // Stdin EOF: the launcher is gone or has let go of us. `out/eof` tells the tests
            // that we had the time to see it.
            if scenario != "deaf" {
                let marker = out.join("eof");
                thread::spawn(move || {
                    let _ = io::copy(&mut io::stdin(), &mut io::sink());
                    let _ = fs::write(marker, "");
                    end_tree();
                });
            }
            if let Err(error) = build(&scenario, out) {
                eprintln!("gt-fake-build: {error}");
                exit(1);
            }
        }
        _ => exit(2),
    }
}

/// A launcher that no longer reads is gone, the same as a closed stdin.
fn say(line: &str) {
    if writeln!(io::stdout(), "{line}").is_err() {
        end_tree();
    }
}

fn build(scenario: &str, out: &Path) -> io::Result<()> {
    eprintln!("gt-fake-build: scenario '{scenario}'");
    let protocol = if scenario == "new-protocol" { 2 } else { 1 };
    say(&format!(
        r#"{{"type":"hello","protocol":{protocol},"builder":"gt-fake-build","version":"1.0.0","launch_contract":1}}"#
    ));
    say(r#"{"type":"phase","id":"compile"}"#);
    let log_pids = |other: u32| {
        say(&format!(r#"{{"type":"log","level":"info","text":"pids {} {other}"}}"#, std::process::id()));
    };
    match scenario {
        "sleep" | "orphan" | "deaf" => {
            let compiler = compiler()?.spawn()?;
            log_pids(compiler.id());
            say(r#"{"type":"progress","fraction":0.25,"done":1,"total":4}"#);
            if scenario == "orphan" {
                exit(3); // the compiler stays behind, still holding our stdout
            }
            sleep_for_ever();
        }
        // Something outside our process group that keeps our stdout open.
        #[cfg(unix)]
        "stray" => {
            use std::os::unix::process::CommandExt;
            log_pids(compiler()?.process_group(0).spawn()?.id());
        }
        // Says it is done and leaves an earlier run's build.json as it is.
        "stale" => {
            say(r#"{"type":"done","manifest":"build.json"}"#);
            return Ok(());
        }
        "error" => {
            say(r#"{"type":"error","code":"E_BUILD_INPUT","message":"EBOOT.BIN is missing"}"#);
            exit(1);
        }
        "garbage" => say("compiling..."),
        // A status line longer than the window that shows it.
        "long-phase" => say(&format!(r#"{{"type":"phase","id":"{}"}}"#, "still building ".repeat(48))),
        _ => {}
    }
    say(r#"{"type":"progress","fraction":0.5,"done":1,"total":2}"#);
    let executable = if scenario == "escape-exe" { "../gt_native" } else { "game bin/gt_native" };
    fs::create_dir_all(out.join("game bin"))?;
    fs::write(out.join(executable), "executable")?;
    fs::write(out.join("game bin/game.elf"), "elf")?;
    fs::write(out.join("game bin/gt_game.bin"), "the game")?;
    let manifest = format!(
        r#"{{"schema":"gt.build.v1","builder":"gt-fake-build","version":"1.0.0","launch_contract":1,
"disc_sha256":"00","executable":"{executable}","elf":"game bin/game.elf","executable_sha256":"{}",
"files":{{"game bin/gt_native":10,"game bin/game.elf":3,"game bin/gt_game.bin":8}}}}"#,
        gtcore::sha256_hex(b"executable")
    );
    fs::write(out.join("build.json.part"), &manifest)?;
    fs::rename(out.join("build.json.part"), out.join("build.json"))?;
    say(r#"{"type":"progress","fraction":1.0,"done":2,"total":2}"#);
    match scenario {
        "no-done" => {}
        // A whole manifest, outside the build folder.
        "escape" => {
            fs::write(out.join("../build.json"), &manifest)?;
            say(r#"{"type":"done","manifest":"../build.json"}"#);
        }
        _ => say(r#"{"type":"done","manifest":"build.json"}"#),
    }
    Ok(())
}

/// A "compiler": a child of the builder that only ends when killed.
fn compiler() -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("--compiler").stdin(Stdio::null()).stderr(Stdio::null());
    Ok(command)
}

fn sleep_for_ever() -> ! {
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn end_tree() -> ! {
    // The launcher starts the builder as the leader of its own process group, and compilers
    // stay in it: ending the group ends them all. On Windows the launcher's Job Object does.
    #[cfg(unix)]
    // SAFETY: plain system calls; 0 is this process's own group, checked to be ours alone.
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
    }
    exit(1);
}
