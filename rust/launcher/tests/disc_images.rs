//! Content from a disc image: the question, the conversion and every row of the design's "When something is wrong".
//! The converters are made up, the disc too: its volume holds a track of ours, which the converter hands over
//! section by section.

#[path = "../../gtcore/tests/common/disc.rs"]
mod disc;
#[path = "../../gttrack/tests/common/mod.rs"]
mod track;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use disc::Made;
use gtcore::Manifest;
use gtcore::job::Job;
use gtcore::launch::{LeftOut, WhyLeftOut};
use launcher::disc_images::{self, Answers, Prepared, Question, Runner};
use launcher::setup::SpaceProbe;

const WAV: &[u8] =
    b"RIFF\x27\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x03\0\0\0\x80\x80\x80";

struct Free(u64);

impl SpaceProbe for Free {
    fn free(&self, _: &Path) -> gtcore::Result<u64> {
        Ok(self.0)
    }
}

/// A fresh data folder with an image of the made-up disc beside it.
struct World {
    root: PathBuf,
    data: PathBuf,
    image: PathBuf,
    /// The names the converters' jobs were made for.
    ran: Cell<usize>,
}

impl World {
    fn new(name: &str) -> World {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("discs-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mut track = track::ring(&root);
        track.facts.reverse = false;
        track.lines.truncate(1);
        let mut file = Vec::new();
        gttrack::write(&track, &mut file).unwrap();
        let image = root.join("game.iso");
        std::fs::write(
            &image,
            Made {
                volume: file,
                ..Made::game()
            }
            .image(),
        )
        .unwrap();
        World {
            root,
            data,
            image,
            ran: Cell::new(0),
        }
    }

    fn part(&self) -> String {
        gtcore::disc_image::identify(&self.image).unwrap().part
    }

    /// An installed mod `id` whose converter's `convert` is `body`, knowing the discs of `parts`.
    fn mod_with(&self, id: &str, body: &str, parts: &[&str]) -> Manifest {
        let dir = self.root.join("mods").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("convert.wasm"), converter(body)).unwrap();
        let versions: String = parts
            .iter()
            .map(|part| {
                format!("[[disc.versions]]\nlabel = \"Europe, 2.00\"\nboot = \"SCES_502.94\"\npart = \"{part}\"\n")
            })
            .collect();
        std::fs::write(
            dir.join("mod.toml"),
            format!(
                "id = \"{id}\"\nname = \"{id} name\"\nversion = \"1.0.0\"\nauthor = \"a\"\ngame = \"{}\"\napi = \"^1.8\"\n\
                 [disc]\ngame = \"gtx\"\nname = \"Gran Turismo 3\"\nconverter = \"convert.wasm\"\n\
                 makes = [\"tracks\", \"pictures\", \"sounds\"]\nspace = 64\n{versions}",
                gtcore::GAME_ID
            ),
        )
        .unwrap();
        Manifest::load(&dir).unwrap()
    }

    /// A mod with the converter of the sample track.
    fn ring(&self, id: &str) -> Manifest {
        self.mod_with(id, &ring_body(), &[&self.part()])
    }

    fn picked(&self) -> Answers {
        Answers {
            picked: [("gtx".to_string(), self.image.display().to_string())].into(),
            ..Answers::default()
        }
    }

    fn prepare(&self, mods: &[Manifest], answers: &Answers, known: &[LeftOut], free: u64, cancel: bool) -> Prepared {
        let mut jobs = |_: &str| {
            self.ran.set(self.ran.get() + 1);
            let flag = Arc::new(AtomicBool::new(cancel));
            (Job::with_cancel(flag.clone(), |_, _| {}), flag)
        };
        disc_images::prepare(&self.data, mods, answers, known, &Runner::Here, &Free(free), &mut jobs).unwrap()
    }

    fn left(&self, mods: &[Manifest], answers: &Answers) -> Vec<LeftOut> {
        match self.prepare(mods, answers, &[], u64::MAX, false) {
            Prepared::Ready { left_out } => left_out,
            Prepared::Ask(question) => panic!("asked: {question:?}"),
        }
    }

    fn asked(&self, mods: &[Manifest], answers: &Answers) -> Question {
        match self.prepare(mods, answers, &[], u64::MAX, false) {
            Prepared::Ask(question) => question,
            Prepared::Ready { left_out } => panic!("not asked: {left_out:?}"),
        }
    }

    /// Every file below `converted/`, relative.
    fn converted(&self) -> Vec<String> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    walk(&entry.path(), out)
                } else {
                    out.push(entry.path())
                }
            }
        }
        let root = self.data.join(disc_images::FOLDER);
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut names: Vec<String> = files
            .iter()
            .map(|f| f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        names.sort();
        names
    }
}

/// A module of the box with `convert` as `body`. Memory: texts below 64 KiB, the track from 64 KiB, zeros at 4 MiB.
fn converter(body: &str) -> Vec<u8> {
    let wav: String = WAV.iter().map(|b| format!("\\{b:02x}")).collect();
    wat::parse_str(format!(
        r#"(module
          (import "gt" "disc_file" (func $disc_file (param i32 i32 i32) (result i32)))
          (import "gt" "disc_read" (func $disc_read (param i64 i32 i32) (result i32)))
          (import "gt" "track_open" (func $track_open (param i32 i32)))
          (import "gt" "track_section" (func $track_section (param i32 i32 i32)))
          (import "gt" "picture" (func $picture (param i32 i32 i32 i32) (result i32)))
          (import "gt" "track_close" (func $track_close))
          (import "gt" "file_open" (func $file_open (param i32 i32 i32)))
          (import "gt" "file_write" (func $file_write (param i32 i32)))
          (import "gt" "file_close" (func $file_close))
          (import "gt" "fail" (func $fail (param i32 i32)))
          (memory (export "memory") 192)
          (data (i32.const 0) "GAME.VOL")
          (data (i32.const 16) "ring")
          (data (i32.const 32) "horn.wav")
          (data (i32.const 48) "no road on it")
          (data (i32.const 200) "{wav}")
          (func (export "abi") (result i32) i32.const 1)
          (func (export "convert") (local $k i32) (local $e i32) (local $n i32) (local $r i32) {body}))"#
    ))
    .unwrap()
}

/// Hands over the track that lies on the disc, its pictures as black ones of the same sizes, and a sound.
fn ring_body() -> String {
    format!(
        r#"(drop (call $disc_file (i32.const 0) (i32.const 8) (i32.const 100)))
        (drop (call $disc_read (i64.load (i32.const 100)) (i32.const 65536) (i32.wrap_i64 (i64.load (i32.const 108)))))
        (call $track_open (i32.const 16) (i32.const 4))
        (loop $sections
          (local.set $e (i32.add (i32.const 65592) (i32.mul (local.get $k) (i32.const 56))))
          (if (i32.and (i32.ne (local.get $k) (i32.const 17)) (i32.and (i32.ne (local.get $k) (i32.const 25))
                (i64.ne (i64.load offset=16 (local.get $e)) (i64.const 0))))
            (then (call $track_section (local.get $k)
              (i32.add (i32.const 65536) (i32.wrap_i64 (i64.load offset=8 (local.get $e))))
              (i32.wrap_i64 (i64.load offset=16 (local.get $e))))))
          (local.set $k (i32.add (local.get $k) (i32.const 1)))
          (br_if $sections (i32.lt_u (local.get $k) (i32.const 27))))
        ;; The entry of PICT.
        (local.set $e (i32.add (i32.const 65592) (i32.mul (i32.const 17) (i32.const 56))))
        (local.set $n (i32.load offset=4 (local.get $e)))
        (local.set $r (i32.add (i32.const 65536) (i32.wrap_i64 (i64.load offset=8 (local.get $e)))))
        (block $done (loop $pictures
          (br_if $done (i32.eqz (local.get $n)))
          (drop (call $picture (i32.const 4194304) (i32.load offset=4 (local.get $r)) (i32.load offset=8 (local.get $r))
            (i32.load (local.get $r))))
          (local.set $r (i32.add (local.get $r) (i32.const 12)))
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br $pictures)))
        (call $track_close)
        (call $file_open (i32.const 1) (i32.const 32) (i32.const 8))
        (call $file_write (i32.const 200) (i32.const {}))
        (call $file_close)"#,
        WAV.len()
    )
}

const FAIL: &str = "(call $fail (i32.const 48) (i32.const 13))";

fn failed(code: &str, message: &str) -> WhyLeftOut {
    WhyLeftOut::Convert {
        code: code.into(),
        message: message.into(),
    }
}

#[test]
fn the_player_is_asked_once_and_a_second_start_asks_nothing() {
    let world = World::new("once");
    let mods = [world.ring("rings")];
    let question = world.asked(&mods, &Answers::default());
    assert_eq!(
        (question.game.as_str(), question.mods, question.problem),
        ("gtx", vec!["rings name".to_string()], None)
    );
    assert!(world.converted().is_empty());

    assert_eq!(world.left(&mods, &world.picked()), []);
    let made = disc_images::ready(&world.data, &mods[0]).unwrap();
    // A track the game's reader takes, marked as from a disc, and the sound, marked too.
    let track = gttrack::Reader::open(made.join("tracks/ring.gttrack")).unwrap();
    assert!(track.from_disc());
    assert!(gtcore::stamp::marked(
        &std::fs::read(made.join("sounds/horn.wav")).unwrap()
    ));
    assert!(
        world
            .converted()
            .iter()
            .all(|name| !name.contains(".part") && !name.contains(".track"))
    );
    // Nothing is in the mod's own folder.
    assert_eq!(std::fs::read_dir(&mods[0].root).unwrap().count(), 2);

    assert_eq!(world.left(&mods, &Answers::default()), []);
    assert_eq!(world.ran.get(), 1);
    assert!(disc_images::size(&world.data) > 0);

    // Image moved: the converted files are still used.
    std::fs::rename(&world.image, world.root.join("moved.iso")).unwrap();
    assert_eq!(world.left(&mods, &Answers::default()), []);

    // A new converter converts again by itself, and needs the image for it.
    std::fs::write(
        Path::new(&mods[0].root).join("convert.wasm"),
        converter(&format!("{} (nop)", ring_body())),
    )
    .unwrap();
    assert!(disc_images::ready(&world.data, &mods[0]).is_none());
    assert_eq!(
        world.asked(&mods, &Answers::default()).problem.as_deref(),
        Some("E_DISC_GONE")
    );
    std::fs::rename(world.root.join("moved.iso"), &world.image).unwrap();
    assert_eq!(world.left(&mods, &Answers::default()), []);
    assert_eq!(world.ran.get(), 2);
    // The old converter's files stay for another preset that pins that version.
    assert_eq!(
        world
            .converted()
            .iter()
            .filter(|name| name.ends_with(".gttrack"))
            .count(),
        2
    );

    disc_images::prune(&world.data, &Default::default());
    assert!(world.converted().is_empty());
}

#[test]
fn a_converted_sound_with_stray_bytes_stays_marked_and_readable() {
    let world = World::new("stray");
    let body = ring_body().replace(
        "(call $file_close)",
        "(call $file_write (i32.const 1000000) (i32.const 1)) (call $file_close)",
    );
    let mods = [world.mod_with("rings", &body, &[&world.part()])];
    assert_eq!(world.left(&mods, &world.picked()), []);
    let made = disc_images::ready(&world.data, &mods[0]).unwrap();
    let sound = std::fs::read(made.join("sounds/horn.wav")).unwrap();
    assert!(gtcore::stamp::marked(&sound), "the finished sound is marked");
    gtcore::sound::check("horn.wav", &sound).unwrap();
}

#[test]
fn an_unknown_disc_is_named_and_asked_for_again() {
    let world = World::new("unknown");
    let mods = [world.mod_with("rings", &ring_body(), &[&"0".repeat(64)])];
    let left = world.left(&mods, &world.picked());
    let why = WhyLeftOut::UnknownDisc {
        title: "Gran Turismo 3".into(),
        region: "europe".into(),
        version: "2.00".into(),
        knows: vec!["Europe, 2.00".into()],
    };
    assert_eq!(left[0].why, why);
    assert_eq!(world.ran.get(), 0);
    assert_eq!(
        world.asked(&mods, &Answers::default()).problem,
        None,
        "a wrong image is not remembered"
    );
    // What is no .iso is asked about at once.
    std::fs::write(&world.image, b"MComprHD").unwrap();
    assert_eq!(
        world.asked(&mods, &world.picked()).problem.as_deref(),
        Some("E_DISC_NOT_ISO")
    );
}

#[test]
fn an_image_a_mod_does_not_know_is_forgotten_when_the_player_tries_again() {
    let world = World::new("again");
    let rings = world.ring("rings");
    assert_eq!(world.left(std::slice::from_ref(&rings), &world.picked()), []);
    let other = world.mod_with("other", &ring_body(), &[&"0".repeat(64)]);
    let left = world.left(std::slice::from_ref(&other), &Answers::default());
    assert!(matches!(left[0].why, WhyLeftOut::UnknownDisc { .. }), "{left:?}");
    let again = Answers {
        retry: left,
        ..Answers::default()
    };
    assert_eq!(world.asked(&[other], &again).problem, None);
}

#[test]
fn a_damaged_image_is_forgotten_when_a_failed_conversion_is_retried() {
    let world = World::new("damaged-retry");
    let good = Made {
        volume: vec![7; 200_000],
        ..Made::game()
    }
    .image();
    std::fs::write(&world.image, &good).unwrap();
    let mut bad = good.clone();
    let from = good.windows(64).position(|w| w == [7; 64]).unwrap() + 140_000;
    bad[from..].fill(0);
    let bad_path = world.root.join("bad.iso");
    std::fs::write(&bad_path, &bad).unwrap();
    assert_eq!(gtcore::disc_image::identify(&bad_path).unwrap().part, world.part());
    let body = format!(
        "(drop (call $disc_file (i32.const 0) (i32.const 8) (i32.const 100))) \
         (drop (call $disc_read (i64.add (i64.load (i32.const 100)) (i64.const 199000)) (i32.const 65536) (i32.const 4))) \
         (if (i32.eqz (i32.load (i32.const 65536))) (then {FAIL}))"
    );
    let mods = [world.mod_with("rings", &body, &[&world.part()])];
    let answers = Answers {
        picked: [("gtx".to_string(), bad_path.display().to_string())].into(),
        ..Answers::default()
    };
    let left = world.left(&mods, &answers);
    assert!(matches!(&left[0].why, WhyLeftOut::Convert { .. }), "{left:?}");
    let again = Answers {
        retry: left,
        ..Answers::default()
    };
    match world.prepare(&mods, &again, &[], u64::MAX, false) {
        Prepared::Ask(question) => assert_eq!(question.problem, None, "the bad image was forgotten"),
        Prepared::Ready { left_out } => panic!("not asked: {left_out:?}"),
    }
}

#[test]
fn without_the_image_the_mods_are_left_out_and_asked_again_next_time() {
    let world = World::new("without");
    let mods = [world.ring("rings"), world.ring("more")];
    let question = world.asked(&mods, &Answers::default());
    assert_eq!(question.mods, ["rings name", "more name"], "one question for one game");
    let without = Answers {
        without: vec!["gtx".into()],
        ..Answers::default()
    };
    let left = world.left(&mods, &without);
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|l| l.why
        == WhyLeftOut::NoDisc {
            game: "Gran Turismo 3".into()
        }
        && l.why.chosen()));
    world.asked(&mods, &Answers::default());
    // With the image, each converts for itself.
    assert_eq!(world.left(&mods, &world.picked()), []);
    assert_eq!(world.ran.get(), 2);
}

#[test]
fn a_failed_converter_is_named_and_tried_again_only_when_asked_or_changed() {
    let world = World::new("fails");
    let mods = [world.mod_with("rings", FAIL, &[&world.part()]), world.ring("good")];
    let left = world.left(&mods, &world.picked());
    assert_eq!(left.len(), 1, "the other mod is converted");
    assert_eq!(
        (left[0].mod_id.as_str(), &left[0].why),
        ("rings", &failed("E_CONVERT_FAILED", "no road on it"))
    );
    assert!(!left[0].why.chosen());
    assert!(
        world
            .converted()
            .iter()
            .all(|name| !name.starts_with("rings/") || name == "rings/failed.json")
    );
    // Not tried again by itself.
    assert_eq!(world.left(&mods, &Answers::default()), left);
    assert_eq!(world.ran.get(), 2);
    let again = Answers {
        retry: left.clone(),
        ..Answers::default()
    };
    assert_eq!(world.asked(&mods, &again).problem, None, "the retry forgets the image and asks again");
    assert_eq!(world.ran.get(), 2);
    // With the image picked again, the same converter is tried once more.
    assert_eq!(world.left(&mods, &world.picked()), left);
    assert_eq!(world.ran.get(), 3);
    // A changed converter is tried.
    std::fs::write(Path::new(&mods[0].root).join("convert.wasm"), converter(&ring_body())).unwrap();
    assert_eq!(world.left(&mods, &Answers::default()), []);

    // A converter that stops, and one whose track the game would not take: nothing of them stays.
    for (id, body, code) in [
        ("stops", "(unreachable)", "E_CONVERT_CRASHED"),
        (
            "broken",
            "(call $track_open (i32.const 16) (i32.const 4)) (call $track_close)",
            "E_CONVERT_OUTPUT",
        ),
        (
            "pict",
            "(call $track_open (i32.const 16) (i32.const 4)) (call $track_section (i32.const 25) (i32.const 0) (i32.const 16))",
            "E_CONVERT_RULE",
        ),
    ] {
        let mods = [world.mod_with(id, body, &[&world.part()])];
        let left = world.left(&mods, &Answers::default());
        assert!(
            matches!(&left[0].why, WhyLeftOut::Convert { code: found, .. } if found == code),
            "{left:?}"
        );
        assert_eq!(
            world
                .converted()
                .iter()
                .filter(|name| name.starts_with(&format!("{id}/")))
                .count(),
            1
        );
    }
}

#[test]
fn two_pinned_versions_of_one_mod_do_not_convert_at_every_switch() {
    let world = World::new("two-pinned");
    let first = world.ring("rings");
    let dir = world.root.join("mods2/rings");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(Path::new(&first.root).join("mod.toml"), dir.join("mod.toml")).unwrap();
    std::fs::write(dir.join("convert.wasm"), converter(&format!("{} (nop)", ring_body()))).unwrap();
    let second = Manifest::load(&dir).unwrap();
    world.left(std::slice::from_ref(&first), &world.picked());
    assert_eq!(world.ran.get(), 1);
    world.left(std::slice::from_ref(&second), &world.picked());
    assert_eq!(world.ran.get(), 2);
    world.left(std::slice::from_ref(&first), &world.picked());
    world.left(std::slice::from_ref(&second), &world.picked());
    assert_eq!(world.ran.get(), 2, "switching back reuses the converted files");
    assert!(disc_images::ready(&world.data, &first).is_some());
    assert!(disc_images::ready(&world.data, &second).is_some());
}

#[test]
fn a_folder_that_cannot_be_made_leaves_out_that_mod_only() {
    let world = World::new("folder-fail");
    let mods = [world.ring("rings"), world.ring("good")];
    std::fs::create_dir_all(world.data.join(disc_images::FOLDER)).unwrap();
    std::fs::write(world.data.join(disc_images::FOLDER).join("rings"), "a file").unwrap();
    let Prepared::Ready { left_out } = world.prepare(&mods, &world.picked(), &[], u64::MAX, false) else {
        panic!("asked");
    };
    assert_eq!(left_out.len(), 1, "{left_out:?}");
    assert_eq!(left_out[0].mod_id, "rings");
    assert!(matches!(&left_out[0].why, WhyLeftOut::Convert { code, .. } if code == "E_CONVERT_IO"));
    assert!(disc_images::ready(&world.data, &mods[1]).is_some(), "the other mod still converts");
}

#[test]
fn a_failure_record_that_cannot_be_written_leaves_out_that_mod_only() {
    let world = World::new("failed-json");
    let manifests = [world.mod_with("rings", FAIL, &[&world.part()])];
    let part = world.data.join(disc_images::FOLDER).join("rings").join("failed.part");
    std::fs::create_dir_all(&part).unwrap();
    let Prepared::Ready { left_out } = world.prepare(&manifests, &world.picked(), &[], u64::MAX, false) else {
        panic!("asked");
    };
    assert_eq!(left_out.len(), 1, "{left_out:?}");
    assert_eq!(left_out[0].mod_id, "rings");
    assert!(matches!(&left_out[0].why, WhyLeftOut::Convert { code, .. } if code == "E_CONVERT_FAILED"));
}

#[test]
fn a_mods_change_of_space_retries_its_failed_converter() {
    let world = World::new("space-change");
    let manifest = world.mod_with("rings", FAIL, &[&world.part()]);
    let left = world.left(std::slice::from_ref(&manifest), &world.picked());
    assert_eq!(world.ran.get(), 1);
    let path = Path::new(&manifest.root).join("mod.toml");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("space = 64", "space = 900")
        .replace("1.0.0", "1.0.1");
    std::fs::write(&path, text).unwrap();
    let changed = Manifest::load(Path::new(&manifest.root)).unwrap();
    let again = world.left(&[changed], &world.picked());
    assert_eq!(world.ran.get(), 2, "the updated mod's converter runs again");
    assert_eq!(again, left);
}

#[test]
fn a_full_disk_is_said_with_both_numbers_before_anything_starts() {
    let world = World::new("full");
    let mods = [world.ring("rings")];
    let Prepared::Ready { left_out } = world.prepare(&mods, &world.picked(), &[], 5_000_000, false) else {
        panic!("asked");
    };
    // 64 MiB plus its peak while put together: 68 MB of results but 135 MB checked.
    assert_eq!(left_out[0].why, WhyLeftOut::DiskFull { need: 135, free: 5 });
    assert_eq!(world.ran.get(), 0);
    let Prepared::Ready { left_out } = world.prepare(&mods, &world.picked(), &[], 100_000_000, false) else {
        panic!("asked");
    };
    assert_eq!(left_out[0].why, WhyLeftOut::DiskFull { need: 135, free: 100 });
    assert_eq!(world.ran.get(), 0, "peak space refused before converting");
    // Known to the player, it is not looked at again in this start.
    let Prepared::Ready { left_out: told } = world.prepare(&mods, &world.picked(), &left_out, u64::MAX, false) else {
        panic!("asked");
    };
    assert_eq!(told, left_out);
}

#[test]
fn cancel_in_the_middle_leaves_nothing() {
    let world = World::new("cancel");
    let mods = [world.ring("rings")];
    let Prepared::Ready { left_out } = world.prepare(&mods, &world.picked(), &[], u64::MAX, true) else {
        panic!("asked");
    };
    assert_eq!(left_out[0].why, WhyLeftOut::ConvertCancelled);
    assert!(world.converted().is_empty(), "{:?}", world.converted());
    // And it is not held against the converter.
    assert_eq!(world.left(&mods, &Answers::default()), []);
}
