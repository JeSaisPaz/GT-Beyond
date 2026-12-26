//! `unpack` on disc folders. The second test needs the game and is skipped without it.

use std::fs;
use std::path::{Path, PathBuf};

use gt_build::E_BUILD_INPUT;
use gt_build::decrypt::unpack;
use gtcore::sha256_hex;

/// An empty folder that is removed again.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gt-build-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn files_that_are_not_the_supported_disc_are_refused_and_nothing_is_written() {
    let temp = Temp::new("refuse");
    let (disc, out) = (temp.0.join("disc"), temp.0.join("out"));
    assert_eq!(unpack(&disc, &out).unwrap_err().code, E_BUILD_INPUT, "no disc folder");

    fs::create_dir_all(disc.join("PSP_GAME/SYSDIR")).unwrap();
    // The right size, the wrong content.
    let eboot = fs::File::create(disc.join("PSP_GAME/SYSDIR/EBOOT.BIN")).unwrap();
    eboot.set_len(7_058_320).unwrap();
    assert_eq!(unpack(&disc, &out).unwrap_err().code, E_BUILD_INPUT);
    assert!(!out.exists());
}

#[test]
fn the_real_disc_unpacks_to_the_known_executable() {
    let disc = std::env::var_os("GT_EXTRACTED_ISO")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted/iso"));
    if !disc.join("PSP_GAME/SYSDIR/EBOOT.BIN").exists() {
        eprintln!("skipped: no extracted disc");
        return;
    }
    let out = Temp::new("real");
    unpack(&disc, &out.0).unwrap();
    // The file this repository has always built from.
    let elf = fs::read(out.0.join("EBOOT.dec.BIN")).unwrap();
    assert_eq!(
        sha256_hex(&elf),
        "c180bce289ca61a90b0f71255656922960f17e544f2bce98acacacff6c92ad3c"
    );
    assert_eq!(fs::read_dir(&out.0).unwrap().count(), 1, "nothing else is written");
}
