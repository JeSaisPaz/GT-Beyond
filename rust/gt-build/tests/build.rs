//! `gt-build build` against a small made-up source and a fake Zig: what is compiled again, what a
//! killed or failed compiler leaves behind, and that nothing outlives the launcher.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Logs the source of every unit it is asked to compile (a group as its files joined by `+`);
/// `mode` beside it makes units named `bad` fail, or two files refuse to share a unit.
const FAKE_ZIG: &str = r#"#!/bin/sh
here=$(dirname "$0")
tool=$1
[ "$tool" = version ] && { echo 0.0.0-fake; exit 0; }
while [ $# -gt 0 ]; do
  case "$1" in
    -c) src=$2; shift ;;
    -o) out=$2; shift ;;
    @*) rsp=${1#@} ;;
  esac
  shift
done
if [ "$tool" = ld.lld ]; then cp "$rsp" "$here/linked.rsp"; cp "$here/object" "$out"; exit 0; fi
names=$src
if grep -q '^#include "/' "$src"; then names=$(sed 's|.*/source/||; s|"$||' "$src" | tr '\n' '+'); names=${names%+}; fi
echo "$names" >> "$here/compiled.log"
mode=$(cat "$here/mode" 2>/dev/null)
case "$mode:$names" in
  fail:*bad*) echo "$src:3:5: error: expected ';' after expression" >&2; echo "1 error generated." >&2; exit 1 ;;
  kill:*bad*) head -c 30 "$here/object" > "$out"; kill -9 $$ ;;
  full:*bad*) echo "fatal error: error writing to -: No space left on device" >&2; exit 1 ;;
  hang:*) echo $$ >> "$here/pids"; exec sleep 60 ;;
  clash:*) case "$names" in *x1.c*x2.c*) echo "g/x2.c:1:5: error: conflicting types for 'f'" >&2; exit 1 ;; esac ;;
esac
cp "$here/object" "$out"
"#;

/// The smallest thing that passes for a whole 64-bit ELF object: a header and one section entry.
fn object() -> Vec<u8> {
    let mut elf = vec![0u8; 128];
    elf[..5].copy_from_slice(b"\x7fELF\x02");
    elf[40] = 64; // e_shoff
    elf[58] = 64; // e_shentsize
    elf[60] = 1; // e_shnum
    elf
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gt-build").join(format!("{name} é 中"));
        let _ = fs::remove_dir_all(&dir);
        let temp = Self(dir);
        temp.write("zig/zig", FAKE_ZIG);
        fs::set_permissions(temp.path("zig/zig"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(temp.path("zig/object"), object()).unwrap();
        temp.write("source/a.c", "int a;\n");
        temp.write("source/sub/bad.c", "#include \"x.h\"\n");
        temp.write("source/sub/x.h", "int x;\n");
        temp.write("source/host/linux/gt_native", "the host");
        temp.write("source/host/linux/libav.so", "a library");
        let source = json!({
            "version": "0123456789abcdef",
            "units": [[["a.c"], "plain"], [["sub/bad.c"], "plain"]],
            "flags": { "plain": ["-isystem", "{zig_lib}/include"] },
            "link": ["@{rsp}", "-o", "{out}"],
            "host": { "linux": ["host/linux/gt_native", "host/linux/libav.so"] },
        });
        temp.write("source/source.json", &source.to_string());
        temp.write("EBOOT.dec.BIN", "a decrypted executable");
        temp
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn start(&self) -> Child {
        Command::new(env!("CARGO_BIN_EXE_gt-build"))
            .args(["build", "--jobs", "2", "--protocol", "1", "--disc"])
            .arg(self.path("disc"))
            .arg("--out")
            .arg(self.path("out"))
            .arg("--source")
            .arg(self.path("source"))
            .arg("--zig")
            .arg(self.path("zig/zig"))
            .arg("--eboot")
            .arg(self.path("EBOOT.dec.BIN"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// One build to its end: the messages, and whether it succeeded.
    fn build(&self) -> (Vec<Value>, bool) {
        let mut child = self.start();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let messages = lines.map(|line| serde_json::from_str(&line.unwrap()).unwrap()).collect();
        (messages, child.wait().unwrap().success())
    }

    /// The units compiled since the last call.
    fn compiled(&self) -> Vec<String> {
        let log = self.path("zig/compiled.log");
        let text = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(log);
        let mut units: Vec<String> = text.lines().map(str::to_string).collect();
        units.sort();
        units
    }

    fn objects(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for folder in fs::read_dir(self.path("out/obj")).into_iter().flatten().flatten() {
            found.extend(fs::read_dir(folder.path()).unwrap().flatten().map(|e| e.path()));
        }
        found
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fractions(messages: &[Value]) -> Vec<f64> {
    messages.iter().filter(|m| m["type"] == "progress").map(|m| m["fraction"].as_f64().unwrap()).collect()
}

/// The code and text of the `error` line a failed build ends with.
fn error(temp: &Temp) -> (String, String) {
    let (messages, ok) = temp.build();
    assert!(!ok, "{messages:?}");
    let last = messages.last().unwrap();
    assert_eq!(last["type"], "error", "{messages:?}");
    (last["code"].as_str().unwrap().into(), last["message"].as_str().unwrap().into())
}

#[test]
fn a_second_run_compiles_nothing() {
    let temp = Temp::new("twice");
    let (messages, ok) = temp.build();
    assert!(ok, "{messages:?}");
    assert_eq!(temp.compiled(), ["a.c", "sub/bad.c"]);
    let version = format!("{}+0123456789ab", env!("CARGO_PKG_VERSION"));
    assert_eq!(messages[0], json!({"type": "hello", "protocol": 1, "builder": "gt-build", "version": version, "launch_contract": 1}));
    assert_eq!(messages.last().unwrap(), &json!({"type": "done", "manifest": "build.json"}));
    assert!(fractions(&messages).windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(fractions(&messages).last(), Some(&1.0));
    let manifest: Value = serde_json::from_slice(&fs::read(temp.path("out/build.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "gt.build.v1");
    assert_eq!(manifest["version"], version.as_str());
    assert_eq!(manifest["executable"], "game/gt_native");
    assert_eq!(manifest["elf"], "EBOOT.dec.BIN");
    assert_eq!(manifest["executable_sha256"], gtcore::sha256_hex(b"the host"));
    for file in ["out/EBOOT.dec.BIN", "out/game/gt_native", "out/game/libav.so", "out/game/gt_game.bin"] {
        assert!(temp.path(file).is_file(), "{file}");
    }

    let (messages, ok) = temp.build();
    assert!(ok);
    assert_eq!(temp.compiled(), [""; 0]);
    assert!(fractions(&messages)[0] >= 0.9, "work kept from the first run counts at once");
}

#[test]
fn a_changed_source_recompiles_itself_and_a_changed_header_everything() {
    let temp = Temp::new("changed");
    assert!(temp.build().1);
    temp.compiled();
    temp.write("source/a.c", "int b;\n");
    assert!(temp.build().1);
    assert_eq!(temp.compiled(), ["a.c"]);
    temp.write("source/sub/x.h", "long x;\n");
    assert!(temp.build().1);
    assert_eq!(temp.compiled(), ["a.c", "sub/bad.c"]);
    assert_eq!(temp.objects().len(), 2, "objects of older sources are removed");
}

/// game_image_glue.c includes race_hooks.c, which is no unit of its own: a release that changes only that one must
/// still reach the players who have objects from the release before.
#[test]
fn a_changed_included_c_file_recompiles_everything() {
    let temp = Temp::new("included");
    temp.write("source/sub/hooks.c", "int hook = 1;\n");
    assert!(temp.build().1);
    temp.compiled();
    temp.write("source/sub/hooks.c", "int hook = 2;\n");
    assert!(temp.build().1);
    assert_eq!(temp.compiled(), ["a.c", "sub/bad.c"]);
}

/// build.json names every file the game is made of with its size, for the launcher to check.
#[test]
fn the_manifest_lists_the_files_of_the_game_and_no_leftovers_stay() {
    let temp = Temp::new("files");
    temp.write("source/data/recip_tables.txt", "tables");
    temp.write("source/data/game/fonts/a.pgf", "font");
    temp.write("source/data/run/schemas/patches/a.json", "{}");
    // What an older release put there and this one no longer has.
    temp.write("out/builtin/GT.VOL/dropped.adc", "old");
    temp.write("out/run/dropped.json", "old");
    let (messages, ok) = temp.build();
    assert!(ok, "{messages:?}");
    assert!(!temp.path("out/builtin").exists());
    assert!(!temp.path("out/run/dropped.json").exists());
    let manifest: Value = serde_json::from_slice(&fs::read(temp.path("out/build.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["files"],
        json!({
            "EBOOT.dec.BIN": "a decrypted executable".len(),
            "game/fonts/a.pgf": 4,
            "game/gt_game.bin": object().len(),
            "game/gt_native": "the host".len(),
            "game/libav.so": "a library".len(),
            "recip_tables.txt": 6,
            "run/schemas/patches/a.json": 2,
        })
    );
}

#[test]
fn a_truncated_object_is_compiled_again() {
    let temp = Temp::new("cut");
    assert!(temp.build().1);
    temp.compiled();
    fs::write(&temp.objects()[0], &object()[..100]).unwrap();
    assert!(temp.build().1);
    assert_eq!(temp.compiled().len(), 1);
}

#[test]
fn a_killed_compiler_leaves_nothing_to_reuse() {
    let temp = Temp::new("killed");
    temp.write("zig/mode", "kill");
    assert_eq!(error(&temp).0, "E_BUILD_MEMORY");
    assert!(!temp.path("out/build.json").exists());
    assert!(temp.objects().iter().all(|o| fs::read(o).unwrap() == object()));
    temp.compiled();
    temp.write("zig/mode", "");
    assert!(temp.build().1);
    assert!(temp.compiled().contains(&"sub/bad.c".to_string()));
}

#[test]
fn errors_name_their_kind_and_the_first_compiler_message() {
    let temp = Temp::new("errors");
    temp.write("zig/mode", "fail");
    let (code, message) = error(&temp);
    assert_eq!(code, "E_BUILD_COMPILER");
    assert!(message.contains("sub/bad.c:3:5: error: expected ';'"), "{message}");
    temp.write("zig/mode", "full");
    assert_eq!(error(&temp).0, "E_BUILD_DISK_FULL");
    fs::remove_file(temp.path("EBOOT.dec.BIN")).unwrap();
    assert_eq!(error(&temp).0, "E_BUILD_INPUT");
    temp.write("EBOOT.dec.BIN", "back");
    fs::remove_file(temp.path("source/source.json")).unwrap();
    assert_eq!(error(&temp).0, "E_BUILD_INPUT");
}

/// Files that declare something differently cannot share a unit: the unit is halved until each
/// part compiles, and the next run goes straight to the parts.
#[test]
fn a_group_that_does_not_compile_is_halved_once() {
    let temp = Temp::new("group");
    let files = ["g/x1.c", "g/x2.c", "g/x3.c", "g/x4.c"];
    for file in files {
        temp.write(&format!("source/{file}"), "int f;\n");
    }
    let source = fs::read_to_string(temp.path("source/source.json")).unwrap();
    let mut source: Value = serde_json::from_str(&source).unwrap();
    source["units"] = json!([[files, "plain"]]);
    temp.write("source/source.json", &source.to_string());
    temp.write("zig/mode", "clash");
    let (messages, ok) = temp.build();
    assert!(ok, "{messages:?}");
    assert_eq!(temp.compiled(), ["g/x1.c", "g/x1.c+g/x2.c", "g/x1.c+g/x2.c+g/x3.c+g/x4.c", "g/x2.c", "g/x3.c+g/x4.c"]);
    assert_eq!(fs::read_to_string(temp.path("zig/linked.rsp")).unwrap().lines().count(), 3);
    let done = messages.iter().rfind(|m| m["type"] == "progress").unwrap();
    assert_eq!((&done["done"], &done["total"]), (&json!(4), &json!(4)));
    assert!(temp.build().1);
    assert_eq!(temp.compiled(), [""; 0]);
}

#[test]
fn closing_stdin_ends_the_compilers() {
    let temp = Temp::new("eof");
    temp.write("zig/mode", "hang");
    let mut child = temp.start();
    let started = Instant::now();
    let pids = loop {
        let text = fs::read_to_string(temp.path("zig/pids")).unwrap_or_default();
        if text.lines().count() == 2 {
            break text;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no compiler started");
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(child.stdin.take());
    assert!(!child.wait().unwrap().success());
    for pid in pids.lines() {
        // Gone, or a zombie waiting for init.
        let started = Instant::now();
        while fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z ")) {
            assert!(started.elapsed() < Duration::from_secs(5), "compiler {pid} still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
