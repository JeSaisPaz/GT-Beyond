//! `gt-build build` against a small made-up source and a fake Zig: what is compiled again, what a
//! killed or failed compiler leaves behind, and that nothing outlives the launcher.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "../../gtcore/tests/common/vol.rs"]
mod vol;

const EXE: &str = std::env::consts::EXE_SUFFIX;
const SYSTEM: &str = std::env::consts::OS;

/// `examples/fake_zig.rs`, which `cargo test -p gt-build` builds (`--test build` alone does not).
fn fake_zig() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_gt-build")).with_file_name("examples").join(format!("fake_zig{EXE}"))
}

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
        fs::create_dir_all(temp.path("zig")).unwrap();
        // Not a copy: a program still open for writing in another test's child cannot be started.
        fs::hard_link(fake_zig(), temp.path("zig/zig")).unwrap();
        fs::write(temp.path("zig/object"), object()).unwrap();
        temp.write("source/a.c", "int a;\n");
        temp.write("source/sub/bad.c", "#include \"x.h\"\n");
        temp.write("source/sub/x.h", "int x;\n");
        temp.write("source/host/gt_native", "the host");
        temp.write("source/host/libav.so", "a library");
        let source = json!({
            "version": "0123456789abcdef",
            "units": [[["a.c"], "plain"], [["sub/bad.c"], "plain"]],
            "flags": { "plain": ["-isystem", "{zig_lib}/include"] },
            "link": ["@{rsp}", "-o", "{out}"],
            "host": { SYSTEM: ["host/gt_native", "host/libav.so"] },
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

/// The PC settings in the game's menus: our differences to files of the player's own GT.VOL.
#[test]
fn a_difference_to_a_file_of_the_disc_is_applied() {
    const FROM: &[u8] = b"The quick brown fox jumps over the lazy dog.";
    const TO: &[u8] = b"The quick brown fox jumps over the lazy dog. Twice!";
    let temp = Temp::new("builtin");
    fs::create_dir_all(temp.path("disc/PSP_GAME/USRDIR")).unwrap();
    let volume = vol::volume(&[("menu/option.adc", FROM, true), ("other.bin", b"not asked for", false)]);
    fs::write(temp.path("disc/PSP_GAME/USRDIR/GT.VOL"), volume).unwrap();
    // As tools/pcoptions/delta.mjs writes it: copy all 44 bytes, then add 7 (gtcore/tests/delta.rs).
    let digest = |bytes: &[u8]| -> Vec<u8> {
        let hex = gtcore::sha256_hex(bytes);
        (0..32).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect()
    };
    let tail = b"\x33\0\0\0\0\0\0\0\0\x2c\0\0\0\x01\x07\0\0\0 Twice!";
    let delta = [b"GTPD\x0a\x01", &digest(FROM)[..], &digest(TO), tail].concat();
    fs::create_dir_all(temp.path("source/builtin/menu")).unwrap();
    fs::write(temp.path("source/builtin/menu/option.adc.gtpd"), &delta).unwrap();

    let (messages, ok) = temp.build();
    assert!(ok, "{messages:?}");
    assert_eq!(fs::read(temp.path("out/builtin/GT.VOL/menu/option.adc")).unwrap(), TO);
    assert!(!temp.path("out/builtin.disc").exists(), "the disc's own files do not stay");
    let manifest: Value = serde_json::from_slice(&fs::read(temp.path("out/build.json")).unwrap()).unwrap();
    assert_eq!(manifest["files"]["builtin/GT.VOL/menu/option.adc"], TO.len());

    // A volume of another release: nothing half made counts as a build.
    let other = vol::volume(&[("menu/option.adc", b"another text", false)]);
    fs::write(temp.path("disc/PSP_GAME/USRDIR/GT.VOL"), other).unwrap();
    assert!(!temp.build().1);
    assert!(!temp.path("out/build.json").exists());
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

#[cfg(target_os = "linux")] // which says that a compiler was killed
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

#[cfg(target_os = "linux")] // looks at /proc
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
