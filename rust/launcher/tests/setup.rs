//! The resumable disc copy, on a synthetic image: no game data.

#[allow(dead_code)]
#[path = "../../gtcore/tests/common/iso.rs"]
mod iso;
#[path = "../../gtcore/tests/common/vol.rs"]
mod vol;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gtcore::art::Lang;
use gtcore::disc::{Content, DiscFile};
use gtcore::job::{E_CANCELLED, Job};
use gtcore::{Result, sha256_hex};
use launcher::build::{E_BUILD_MISSING, bundled_builder};
use launcher::lock::{E_SETUP_BUSY, lock_data_dir};
use launcher::setup::{
    E_SETUP_ISO_DAMAGED, E_SETUP_ISO_MISSING, E_SETUP_SPACE, SETUP_SCHEMA, SetupState, SpaceProbe, Stage, convert_art,
    copy_disc,
};

struct Free(u64);

impl SpaceProbe for Free {
    fn free(&self, _: &Path) -> Result<u64> {
        Ok(self.0)
    }
}

const PLENTY: Free = Free(100 << 30);

const PATHS: [&str; 3] = ["PARAM.SFO", "SYSDIR/EBOOT.BIN", "USRDIR/GT.VOL"];

fn contents() -> [Vec<u8>; 3] {
    [
        b"not really an SFO".to_vec(),
        (0..5000u32).map(|i| (i * 7) as u8).collect(),
        (0..3_000_000u32).map(|i| (i % 251) as u8).collect(),
    ]
}

fn files() -> Vec<DiscFile> {
    PATHS
        .iter()
        .zip(contents())
        .map(|(path, data)| DiscFile { path, size: data.len() as u64, content: Content::Exact(sha256_hex(&data).leak()) })
        .collect()
}

/// A temporary folder holding `game.iso`; the data folder is `data` in it.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gt-beyond-setup-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = PATHS.iter().map(|p| format!("PSP_GAME/{p}")).collect();
        let contents = contents();
        let entries: Vec<(&str, &[u8])> =
            paths.iter().zip(&contents).map(|(p, d)| (p.as_str(), d.as_slice())).collect();
        fs::write(dir.join("game.iso"), iso::image(&entries)).unwrap();
        Self(dir)
    }

    fn iso(&self) -> PathBuf {
        self.0.join("game.iso")
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    fn copy(&self, job: &Job) -> Result<()> {
        copy_disc(&self.iso(), &self.data(), &files(), &PLENTY, job)
    }

    fn copied(&self, path: &str) -> PathBuf {
        self.data().join("disc/PSP_GAME").join(path)
    }

    fn state(&self) -> SetupState {
        SetupState::load(&self.data()).unwrap().expect("setup.json")
    }

    fn assert_complete(&self) {
        for (path, data) in PATHS.iter().zip(contents()) {
            assert!(fs::read(self.copied(path)).unwrap() == data, "{path} differs");
            assert!(!self.copied(&format!("{path}.part")).exists(), "{path}.part left behind");
        }
        assert_eq!(self.state().stage, Stage::Art);
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn copies_every_file_and_remembers_the_stage() {
    let temp = Temp::new("copy");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    temp.copy(&Job::new(move |done, total| log.lock().unwrap().push((done, total)))).unwrap();
    temp.assert_complete();
    assert_eq!(temp.state(), SetupState { schema: SETUP_SCHEMA.into(), stage: Stage::Art, iso: Some(temp.iso()), updating: false });
    let total: u64 = contents().iter().map(|c| c.len() as u64).sum();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.last(), Some(&(total, total)));
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "progress went backwards");
}

#[test]
fn too_little_space_is_reported_before_anything_is_copied() {
    let temp = Temp::new("space");
    let error = copy_disc(&temp.iso(), &temp.data(), &files(), &Free((4 << 30) - 1), &Job::default()).unwrap_err();
    assert_eq!(error.code, E_SETUP_SPACE);
    assert!(!temp.data().join("disc").exists());
}

/// `/dev/full` takes no byte: every write into it fails like a full disk.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_fills_up_leaves_no_half_file_under_a_final_name() {
    let temp = Temp::new("full");
    let part = temp.copied("USRDIR/GT.VOL.part");
    fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/dev/full", &part).unwrap();
    assert_eq!(temp.copy(&Job::default()).unwrap_err().code, E_SETUP_SPACE);
    assert!(!temp.copied("USRDIR/GT.VOL").exists());
    assert!(!part.exists());
    assert_eq!(temp.state().stage, Stage::Copy);
    temp.copy(&Job::default()).unwrap();
    temp.assert_complete();
}

#[test]
fn resume_rehashes() {
    let temp = Temp::new("resume");
    temp.copy(&Job::default()).unwrap();
    // Cut short by a kill, and a same-size file with a wrong byte.
    fs::write(temp.copied("USRDIR/GT.VOL"), &contents()[2][..1000]).unwrap();
    let mut eboot = contents()[1].clone();
    eboot[100] ^= 1;
    fs::write(temp.copied("SYSDIR/EBOOT.BIN"), eboot).unwrap();
    // A part file a killed run left.
    fs::write(temp.copied("PARAM.SFO.part"), b"half").unwrap();
    fs::remove_file(temp.copied("PARAM.SFO")).unwrap();
    temp.copy(&Job::default()).unwrap();
    temp.assert_complete();
}

#[test]
fn cancel_keeps_what_was_copied() {
    let temp = Temp::new("cancel");
    let first = contents()[0].len() as u64;
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let job = Job::with_cancel(cancel, move |done, _| {
        if done > first {
            flag.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(temp.copy(&job).unwrap_err().code, E_CANCELLED);
    let written = fs::metadata(temp.copied("PARAM.SFO")).unwrap().modified().unwrap();
    assert!(!temp.copied("USRDIR/GT.VOL").exists());
    temp.copy(&Job::default()).unwrap();
    temp.assert_complete();
    assert_eq!(fs::metadata(temp.copied("PARAM.SFO")).unwrap().modified().unwrap(), written);
}

#[test]
fn resume_without_the_iso_asks_for_it_again() {
    let temp = Temp::new("gone");
    temp.copy(&Job::default()).unwrap();
    fs::remove_file(temp.copied("USRDIR/GT.VOL")).unwrap();
    fs::rename(temp.iso(), temp.0.join("moved.iso")).unwrap();
    assert_eq!(temp.copy(&Job::default()).unwrap_err().code, E_SETUP_ISO_MISSING);
    // The new place works, and is remembered.
    copy_disc(&temp.0.join("moved.iso"), &temp.data(), &files(), &PLENTY, &Job::default()).unwrap();
    temp.assert_complete();
    assert_eq!(temp.state().iso, Some(temp.0.join("moved.iso")));
    // Nothing left to copy: the ISO is not needed.
    copy_disc(&temp.iso(), &temp.data(), &files(), &Free(0), &Job::default()).unwrap();
}

#[test]
fn a_damaged_image_never_replaces_or_creates_a_file() {
    let temp = Temp::new("damaged");
    let mut image = fs::read(temp.iso()).unwrap();
    let at = image.len() - 3_000_000 + 77;
    image[at] ^= 1;
    fs::write(temp.iso(), image).unwrap();
    let error = temp.copy(&Job::default()).unwrap_err();
    assert_eq!(error.code, E_SETUP_ISO_DAMAGED);
    assert!(error.message.contains("GT.VOL"), "{}", error.message);
    assert!(!temp.copied("USRDIR/GT.VOL").exists());
    assert!(!temp.copied("USRDIR/GT.VOL.part").exists());
}

/// The UMD and the releases in the PlayStation Store differ in small files: whatever the image holds is copied
/// whole, once.
#[test]
fn a_file_that_differs_between_releases_is_copied_as_it_is() {
    let temp = Temp::new("any");
    let mut files = files();
    files[0] = DiscFile { path: "PARAM.SFO", size: 3, content: Content::Any };
    let copy = || copy_disc(&temp.iso(), &temp.data(), &files, &PLENTY, &Job::default()).unwrap();
    copy();
    assert_eq!(fs::read(temp.copied("PARAM.SFO")).unwrap(), contents()[0]);
    let written = fs::metadata(temp.copied("PARAM.SFO")).unwrap().modified().unwrap();
    copy();
    assert_eq!(fs::metadata(temp.copied("PARAM.SFO")).unwrap().modified().unwrap(), written);
}

#[test]
fn a_later_stage_is_kept_when_nothing_has_to_be_copied() {
    let temp = Temp::new("stage");
    temp.copy(&Job::default()).unwrap();
    SetupState { stage: Stage::Done, ..temp.state() }.save(&temp.data()).unwrap();
    temp.copy(&Job::default()).unwrap();
    assert_eq!(temp.state().stage, Stage::Done);
    // A lost file means art and build run again.
    fs::remove_file(temp.copied("PARAM.SFO")).unwrap();
    temp.copy(&Job::default()).unwrap();
    temp.assert_complete();
}

#[test]
fn non_ascii_root() {
    let temp = Temp::new("ascii");
    let root = temp.0.join("GT Beyond é 中");
    fs::create_dir(&root).unwrap();
    let iso = root.join("Gran Turismo é.iso");
    fs::rename(temp.iso(), &iso).unwrap();
    let data = root.join("data");
    copy_disc(&iso, &data, &files(), &PLENTY, &Job::default()).unwrap();
    assert!(fs::read(data.join("disc/PSP_GAME/USRDIR/GT.VOL")).unwrap() == contents()[2]);
    assert_eq!(SetupState::load(&data).unwrap().unwrap().iso, Some(iso));
}

#[test]
fn a_second_launcher_finds_the_data_folder_busy() {
    let temp = Temp::new("lock");
    let first = lock_data_dir(&temp.data()).unwrap();
    assert_eq!(lock_data_dir(&temp.data()).unwrap_err().code, E_SETUP_BUSY);
    drop(first);
    lock_data_dir(&temp.data()).unwrap();
}

#[test]
fn convert_art_unpacks_the_build_tables_and_moves_on_only_when_done() {
    let temp = Temp::new("art");
    let gtvol = vol::volume(&[
        ("specdb/table.dbt", b"rows", false),
        ("textdata/words.rt2", b"words", true),
        ("sound_gt/other.bin", b"not for the build", false),
    ]);
    let image = iso::image(&[("PSP_GAME/USRDIR/GT.VOL", &gtvol)]);
    fs::write(temp.iso(), image).unwrap();
    let content = Content::Exact(sha256_hex(&gtvol).leak());
    let files = [DiscFile { path: "USRDIR/GT.VOL", size: gtvol.len() as u64, content }];
    copy_disc(&temp.iso(), &temp.data(), &files, &PLENTY, &Job::default()).unwrap();

    let cancelled = Job::default();
    cancelled.cancel.store(true, Ordering::Relaxed);
    assert_eq!(convert_art(&temp.data(), Lang::En, &cancelled).unwrap_err().code, E_CANCELLED);
    assert_eq!(temp.state().stage, Stage::Art);

    convert_art(&temp.data(), Lang::En, &Job::default()).unwrap();
    assert_eq!(temp.state().stage, Stage::Build);
    let unpacked = temp.data().join("game/extracted/vol");
    assert_eq!(fs::read(unpacked.join("specdb/table.dbt")).unwrap(), b"rows");
    assert_eq!(fs::read(unpacked.join("textdata/words.rt2")).unwrap(), b"words");
    assert!(!unpacked.join("sound_gt").exists());
    assert!(temp.data().join("art/art.json").is_file());
}

/// Nothing called `gt-build` lies beside the test program, as in a release without a builder.
#[test]
fn a_release_without_a_builder_says_so() {
    assert_eq!(bundled_builder().unwrap_err().code, E_BUILD_MISSING);
}

/// After the build the disk may be nearly full: repairing a small file needs only its size.
#[test]
fn repairing_a_small_file_asks_only_for_its_room() {
    let temp = Temp::new("repair");
    temp.copy(&Job::default()).unwrap();
    fs::remove_file(temp.copied("SYSDIR/EBOOT.BIN")).unwrap();
    let error = copy_disc(&temp.iso(), &temp.data(), &files(), &Free(4999), &Job::default()).unwrap_err();
    assert_eq!(error.code, E_SETUP_SPACE);
    copy_disc(&temp.iso(), &temp.data(), &files(), &Free(5000), &Job::default()).unwrap();
    temp.assert_complete();
}

/// A path nothing was read from is not worth remembering.
#[test]
fn the_recorded_image_stays_when_nothing_is_copied() {
    let temp = Temp::new("recorded");
    temp.copy(&Job::default()).unwrap();
    copy_disc(&temp.0.join("other.iso"), &temp.data(), &files(), &PLENTY, &Job::default()).unwrap();
    assert_eq!(temp.state().iso, Some(temp.iso()));
}

#[test]
fn an_update_rebuilds_a_finished_setup_and_ends_it_where_it_was() {
    let root = std::env::temp_dir().join(format!("gt-beyond-update-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("build")).unwrap();
    let stage = |root: &std::path::Path| launcher::setup::SetupState::load(root).unwrap().unwrap().stage;
    std::fs::write(root.join("setup.json"), r#"{"schema":"gt.setup.v1","stage":"done","iso":null}"#).unwrap();
    for file in ["gt_native", "EBOOT.dec.BIN"] {
        std::fs::write(root.join("build").join(file), b"x").unwrap();
    }
    let manifest = format!(
        r#"{{"schema":"gt.build.v1","builder":"gt-build","version":"old","launch_contract":1,"disc_sha256":"","executable":"gt_native","elf":"EBOOT.dec.BIN","executable_sha256":"{}"}}"#,
        sha256_hex(b"x")
    );
    std::fs::write(root.join("build/build.json"), manifest).unwrap();

    launcher::setup::rebuild_after_update(&root, "old").unwrap();
    assert_eq!(stage(&root), Stage::Done, "the build of this release stands");
    launcher::setup::rebuild_after_update(&root, "new").unwrap();
    assert_eq!(stage(&root), Stage::Build);
    launcher::setup::finish_build(&root).unwrap();
    assert_eq!(stage(&root), Stage::Done, "not the save import of a first start");
    std::fs::remove_dir_all(root).unwrap();
}
