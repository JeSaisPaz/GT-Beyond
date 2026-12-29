//! The Zig of tests/build.rs, a program because Windows runs no shell script. It logs the source of every unit it is
//! asked to compile (a group as its files joined by `+`); `mode` beside it makes units named `bad` fail, or two files
//! refuse to share a unit.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::{abort, exit};
use std::time::Duration;

fn main() {
    let program = std::env::current_exe().unwrap();
    let here = program.parent().unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "version" {
        println!("0.0.0-fake");
        return;
    }
    let after = |flag: &str| args.iter().position(|arg| arg == flag).map(|at| args[at + 1].as_str());
    let out = Path::new(after("-o").unwrap());
    let object = fs::read(here.join("object")).unwrap();
    if args[0] == "ld.lld" {
        let list = args.iter().find_map(|arg| arg.strip_prefix('@')).unwrap();
        fs::copy(list, here.join("linked.rsp")).unwrap();
        fs::write(out, object).unwrap();
        return;
    }
    let source = after("-c").unwrap();
    let text = fs::read_to_string(source).unwrap();
    let group: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("#include \"")?.strip_suffix('"')?.split_once("/source/"))
        .map(|(_, file)| file)
        .collect();
    let names = if group.is_empty() { source.to_string() } else { group.join("+") };
    let log = |file: &str, line: &str| {
        let mut log = OpenOptions::new().append(true).create(true).open(here.join(file)).unwrap();
        log.write_all(format!("{line}\n").as_bytes()).unwrap();
    };
    log("compiled.log", &names);
    let fail = |message: &str| {
        eprintln!("{message}");
        exit(1)
    };
    let bad = names.contains("bad");
    match fs::read_to_string(here.join("mode")).unwrap_or_default().as_str() {
        "fail" if bad => fail(&format!("{source}:3:5: error: expected ';' after expression\n1 error generated.")),
        "full" if bad => fail("fatal error: error writing to -: No space left on device"),
        "kill" if bad => {
            fs::write(out, &object[..30]).unwrap();
            #[cfg(unix)]
            unsafe {
                libc::kill(libc::getpid(), libc::SIGKILL);
            }
            abort()
        }
        "hang" => {
            log("pids", &std::process::id().to_string());
            std::thread::sleep(Duration::from_secs(60));
        }
        "clash" if names.contains("x1.c") && names.contains("x2.c") => fail("g/x2.c:1:5: error: conflicting types for 'f'"),
        _ => {}
    }
    fs::write(out, object).unwrap();
}
