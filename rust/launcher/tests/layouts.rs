//! The paint of another mod's car is laid out by this program once more, which can be ended.

#[path = "../../gtcar/tests/common/mod.rs"]
#[allow(dead_code)]
mod boxes;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use carpaint::made::{E_LIVERY_CAR, E_LIVERY_LATER, E_LIVERY_SLOW, LiveryProblem, prepare};
use carpaint::Layouts;
use gtcar::{Car, Mesh, Picture, Vertex};
use gtcore::job::Job;
use gtcore::{Manifest, resolve};

const LAUNCHER: &str = env!("CARGO_BIN_EXE_gtlauncher");

fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A folder of mods, each with one car, and the mod `mine` with a livery for each.
struct Mods(PathBuf);

impl Mods {
    fn new(name: &str, cars: &[(&str, &Car)]) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("layouts").join(name);
        let _ = fs::remove_dir_all(&root);
        let mods = Self(root);
        let depends: Vec<String> = cars.iter().map(|(id, _)| format!("\"{id}\"")).collect();
        mods.manifest("mine", &format!("depends = [{}]\n", depends.join(", ")));
        for (id, car) in cars {
            mods.manifest(id, "");
            let patch = format!(r#"{{"format":"gt.content.v1","table":"car","ops":[{{"op":"upsert","row":"{id}","fields":{{"like":"s2000_99","name":"Fox","model":"cars/fox.gtcar"}}}}]}}"#);
            put(&mods.0.join(id).join("patches/cars.json"), patch);
            mods.car(id, car);
            let livery = format!("schema = \"gt.livery.v1\"\nname = \"{id}\"\ncar = \"{id}:{id}\"\nbase = \"#1c4fa0\"\ncar_sha256 = \"{}\"\n", "0".repeat(64));
            put(&mods.0.join("mine/liveries").join(format!("{id}.toml")), livery);
        }
        mods
    }

    fn manifest(&self, id: &str, more: &str) {
        let toml = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"t\"\ngame = \"UCES01245@2.00\"\napi = \"^1.7\"\n{more}");
        put(&self.0.join(id).join("mod.toml"), toml);
    }

    fn car(&self, id: &str, car: &Car) {
        put(&self.0.join(id).join("cars/fox.gtcar"), gtcar::write(car).unwrap());
    }

    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }

    /// What a start says of the liveries, and how long it took.
    fn start(&self, layouts: &Layouts, job: &Job) -> (Vec<LiveryProblem>, Duration) {
        let ids = fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().path()).filter(|dir| dir.join("mod.toml").is_file());
        let mods: Vec<Manifest> = ids.map(|dir| Manifest::load(dir).unwrap()).collect();
        let began = Instant::now();
        (prepare(&resolve(&mods, &[], "data").unwrap(), Path::new("no game"), &self.cache(), layouts, job), began.elapsed())
    }

    fn painted(&self, id: &str) -> Option<Vec<u8>> {
        let key = fs::read_to_string(self.cache().join(format!("mine.{id}.txt"))).ok()?;
        Some(fs::read(self.cache().join(key).join("car.gtcar")).unwrap())
    }

    fn failed(&self) -> usize {
        fs::read_dir(self.cache()).map_or(0, |all| all.filter(|entry| entry.as_ref().unwrap().path().to_string_lossy().ends_with(".failed.log")).count())
    }
}

fn plain() -> Car {
    let mut car = boxes::box_car();
    car.colours.truncate(1);
    car
}

/// A car whose body is one sheet with bumps, which takes `unwrap` ten seconds and more.
fn slow(way: f32) -> Car {
    let n = 100u32;
    let mut mesh = Mesh::default();
    let mut any = 1u32;
    for i in 0..=n {
        for j in 0..=n {
            any ^= any << 13;
            any ^= any >> 17;
            any ^= any << 5;
            let (a, b) = (i as f32 / n as f32, j as f32 / n as f32);
            let height = 0.6 + way + 0.3 * (a * 3.0).sin() * (b * 3.0).sin() + 0.01 * (any % 1000) as f32 / 1000.0;
            mesh.vertices.push(Vertex { position: [a * 1.7 - 0.85, height, b * 4.0 - 2.0], uv: [a, b], ..Vertex::default() });
        }
    }
    for at in (0..n).flat_map(|i| (0..n).map(move |j| i * (n + 1) + j)) {
        mesh.indices.extend([at, at + 1, at + n + 1, at + 1, at + n + 2, at + n + 1]);
    }
    let mut car = plain();
    car.parts[0].levels = vec![vec![mesh]];
    car
}

fn short(problems: &[LiveryProblem]) -> Vec<(&str, &str)> {
    problems.iter().map(|p| (p.livery.as_deref().unwrap(), p.code.as_str())).collect()
}

#[test]
fn a_car_laid_out_by_another_program_is_the_same() {
    let mods = Mods::new("same", &[("fox", &plain())]);
    let made = [Layouts::by(LAUNCHER), Layouts::by(env!("CARGO_BIN_EXE_gt-beyond")), Layouts::here()].map(|layouts| {
        let _ = fs::remove_dir_all(mods.cache());
        assert_eq!(mods.start(&layouts, &Job::default()).0, []);
        mods.painted("fox").unwrap()
    });
    assert!(made[0] == made[2] && made[1] == made[2]);
}

#[test]
fn a_car_that_takes_too_long_is_left_out_and_not_tried_again() {
    let mods = Mods::new("slow", &[("good", &plain()), ("slow", &slow(0.0))]);
    let layouts = || Layouts::by(LAUNCHER).within(Duration::from_secs(2), Duration::from_secs(60));
    let (problems, _) = mods.start(&layouts(), &Job::default());
    assert_eq!(short(&problems), [("slow", E_LIVERY_SLOW)]);
    assert!(problems[0].message.contains("longer than 2 seconds"), "{problems:?}");
    assert!(mods.painted("good").is_some() && mods.painted("slow").is_none());

    // Said again without trying: this program is not there.
    let nothing = || Layouts::by("no such program");
    assert_eq!(mods.start(&nothing(), &Job::default()).0, problems);
    let livery = mods.0.join("mine/liveries/slow.toml");
    fs::write(&livery, fs::read_to_string(&livery).unwrap().replace("1c4fa0", "ff0000")).unwrap();
    assert_eq!(mods.start(&nothing(), &Job::default()).0, problems, "of the car, whatever is on it");

    // The mod has another model now.
    mods.car("slow", &slow(0.1));
    let tried = || matches!(&mods.start(&nothing(), &Job::default()).0[..], [one] if one.message.contains("no such program"));
    assert!(tried());
    mods.car("slow", &slow(0.0));
    // The PC may have been busy: tried again a day later.
    let ago = |hours: u64| {
        for entry in fs::read_dir(mods.cache()).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.to_string_lossy().ends_with(".failed.log")) {
            fs::File::options().write(true).open(entry).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
        }
    };
    ago(23);
    assert_eq!(mods.start(&nothing(), &Job::default()).0, problems);
    ago(25);
    assert!(tried());
}

/// Nobody can tell a model that does it from a PC without memory.
#[cfg(unix)]
#[test]
fn a_layout_that_ended_without_an_answer_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let mods = Mods::new("ended", &[("fox", &plain())]);
    let program = mods.0.join("once.sh");
    fs::write(&program, format!("#!/bin/sh\nif [ ! -e '{0}' ]; then : > '{0}'; exit 1; fi\nexec '{LAUNCHER}' \"$@\"\n", mods.0.join("ended").display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let (problems, _) = mods.start(&Layouts::by(&program), &Job::default());
    assert!(short(&problems) == [("fox", E_LIVERY_CAR)] && problems[0].message.contains("without an answer"), "{problems:?}");
    assert_eq!(mods.start(&Layouts::by(program), &Job::default()).0, []);
}

#[test]
fn stop_ends_a_layout() {
    let mods = Mods::new("stop", &[("slow", &slow(0.0))]);
    let job = Job::default();
    let cancel = Arc::clone(&job.cancel);
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        cancel.store(true, Ordering::Relaxed);
    });
    let (problems, time) = mods.start(&Layouts::by(LAUNCHER), &job);
    stop.join().unwrap();
    assert!(problems.is_empty() && time < Duration::from_secs(4), "{problems:?} {time:?}");
    assert_eq!(mods.failed(), 0, "a stop is no fault of the car");
}

#[test]
fn many_slow_cars_do_not_add_up() {
    let mods = Mods::new("many", &[("a", &slow(0.0)), ("b", &slow(0.1)), ("c", &slow(0.2)), ("d", &slow(0.3)), ("e", &slow(0.4)), ("f", &slow(0.5))]);
    let layouts = Layouts::by(LAUNCHER).within(Duration::from_secs(60), Duration::from_secs(2));
    let (problems, time) = mods.start(&layouts, &Job::default());
    assert_eq!(short(&problems), ["a", "b", "c", "d", "e", "f"].map(|id| (id, E_LIVERY_LATER)));
    assert!(time < Duration::from_secs(8), "{time:?}");
    assert_eq!(mods.failed(), 0, "the next start goes on with them");
}

/// The program may be one whose launcher was killed.
#[cfg(unix)]
#[test]
fn a_layout_ends_when_nobody_waits_for_it() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    // What the launcher sends, kept by a program between the two.
    let mods = Mods::new("alone", &[("slow", &slow(0.0))]);
    let sent = mods.0.join("sent");
    let between = mods.0.join("between.sh");
    fs::write(&between, format!("#!/bin/sh\ncat > '{}'\n", sent.display())).unwrap();
    fs::set_permissions(&between, fs::Permissions::from_mode(0o755)).unwrap();
    mods.start(&Layouts::by(between).within(Duration::from_secs(2), Duration::from_secs(60)), &Job::default());
    let mut child = Command::new(LAUNCHER).arg(carpaint::LAY_OUT).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(&fs::read(sent).unwrap()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(child.try_wait().unwrap().is_none(), "it is at work");
    drop(input);
    let end = Instant::now() + Duration::from_secs(3);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "it goes on alone");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Each takes some hundred MB.
#[cfg(unix)]
#[test]
fn large_cars_are_painted_one_after_the_other() {
    use std::os::unix::fs::PermissionsExt;
    let mut car = plain();
    car.parts[0].levels.truncate(1);
    let mut any = 1u32;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        any ^= any << 13;
        any ^= any >> 17;
        any ^= any << 5;
        any as u8
    }).take(2048 * 2048 * 4).collect();
    let large = Picture::colour(2048, 2048, &noise).unwrap();
    // On the paint, and on what is not painted.
    car.materials[0].colour_picture = Some(car.pictures.len() as u32);
    car.pictures.push(large.clone());
    for material in &mut car.materials[1..4] {
        material.colour_picture = Some(car.pictures.len() as u32);
        car.pictures.push(large.clone());
    }
    let size = gtcar::write(&car).unwrap().len();
    assert!(size > 16 << 20, "{size}");
    let mods = Mods::new("large", &[("a", &car), ("b", &car)]);
    // Says when it begins and when it ends.
    let (program, log) = (mods.0.join("says.sh"), mods.0.join("says.log"));
    fs::write(&program, format!("#!/bin/sh\necho begins >> '{0}'\nsleep 0.5\n'{LAUNCHER}' \"$@\"\necho ends >> '{0}'\n", log.display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(mods.start(&Layouts::by(program), &Job::default()).0, []);
    let said = fs::read_to_string(log).unwrap();
    assert_eq!(said, "begins\nends\n".repeat(2));
}
