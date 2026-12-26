//! The car on the home screen against a fake game (a shell script).
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use gtcore::art::ListedCar;
use launcher::portrait::{DEFAULT_CAR, Portraits, portrait_file, shown_car, sweep};

/// One at a time: a script cannot be run while another test's fork still has it open.
static ONE: Mutex<()> = Mutex::new(());

/// One solid RGBA pixel.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x64, 0x62, 0xFE,
    0x0F, 0x00, 0x01, 0x14, 0x01, 0x06, 0xD6, 0xB9, 0xA6, 0x45, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// The same pixel see-through, like a car's shadow.
const SHADOW: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x64, 0x62, 0x4E,
    0x01, 0x00, 0x00, 0x79, 0x00, 0x6B, 0x1E, 0x6D, 0x9B, 0x27, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// A data folder with a built game that notes each car it is asked for in `asked`, then runs `body` with
/// the picture to write in $2 and the car in $4.
fn data(name: &str, body: &str) -> PathBuf {
    let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join("portrait").join(format!("{name} é"));
    let _ = fs::remove_dir_all(&data);
    for folder in ["build", "game", "disc", "art"] {
        fs::create_dir_all(data.join(folder)).unwrap();
    }
    fs::write(data.join("build/EBOOT.dec.BIN"), "").unwrap();
    fs::write(data.join("one.png"), PNG).unwrap();
    let game = data.join("build/gt_native");
    fs::write(&game, format!("#!/bin/sh\ncd ..\necho \"$4\" >>asked\n{body}\n")).unwrap();
    fs::set_permissions(&game, fs::Permissions::from_mode(0o755)).unwrap();
    data
}

fn asked(data: &Path) -> Vec<String> {
    fs::read_to_string(data.join("asked")).unwrap_or_default().lines().map(str::to_string).collect()
}

fn pictures(data: &Path) -> Vec<String> {
    fs::read_dir(data.join("art/portraits")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect()
}

#[test]
fn a_pause_ends_the_drawing_and_leaves_nothing() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // Half a picture, then a child of the game that never ends.
    let data = data("pause", "echo half >\"$2\"\n[ -e quick ] || { sleep 9999 & echo $$ $! >pids; wait; }\ncp one.png \"$2\"");
    let portraits = Portraits::default();
    thread::scope(|s| {
        let drawing = s.spawn(|| portraits.draw(&data, "a_1"));
        let pids = || fs::read_to_string(data.join("pids")).unwrap_or_default();
        while !pids().ends_with('\n') {
            thread::sleep(Duration::from_millis(5));
        }
        let pause = portraits.pause();
        assert_eq!(pictures(&data), [""; 0], "no scratch file");
        // The test hangs here while one of them still runs; one the system has yet to clear away is no more.
        for pid in pids().split_whitespace() {
            let runs = || fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "));
            while runs() {
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(!drawing.join().unwrap());
        assert!(!portraits.draw(&data, "a_1"), "not while it is paused");
        assert_eq!(asked(&data), ["a_1"]);

        fs::write(data.join("quick"), "").unwrap();
        drop(pause);
        assert!(portraits.draw(&data, "a_1"), "a drawing that was stopped has not failed");
    });
    assert_eq!(pictures(&data), ["a_1.png"]);
}

#[test]
fn a_drawing_out_of_time_is_tried_again() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let data = data("late", "echo half >\"$2\"\n[ -e quick ] || exec sleep 60\ncp one.png \"$2\"");
    let portraits = Portraits::with_limit(Duration::from_millis(300));
    assert!(!portraits.draw(&data, "a_1"));
    assert_eq!(pictures(&data), [""; 0]);
    assert!(fs::read_to_string(data.join("logs/portrait.log")).unwrap().contains("a_1: not drawn within"));
    fs::write(data.join("quick"), "").unwrap();
    // More than once only on a PC too busy for a shell script.
    assert!((0..100).any(|_| portraits.draw(&data, "a_1")));
}

#[test]
fn what_a_killed_launcher_left_is_swept() {
    let data = data("sweep", "");
    fs::create_dir_all(data.join("art/portraits")).unwrap();
    for file in ["car.portrait.png.part", "portraits/a_1.drawn", "portraits/a_1.part", "portraits/b_2.png", "bg.top.png"] {
        fs::write(data.join("art").join(file), "x").unwrap();
    }
    sweep(&data);
    assert_eq!(pictures(&data), ["b_2.png"]);
    assert!(data.join("art/bg.top.png").exists());
    assert!(!data.join("art/car.portrait.png.part").exists());
}

#[test]
fn a_car_is_drawn_once() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let data = data("once", "cp one.png \"$2\"");
    let portraits = Portraits::default();
    assert!(portraits.draw(&data, "a_1"));
    assert!(portraits.draw(&data, "a_1"));
    assert!(Portraits::default().draw(&data, "a_1"), "the next start finds it");
    assert_eq!(asked(&data), ["a_1"]);
    assert!(fs::read(portrait_file(&data, "a_1")).unwrap().starts_with(b"\x89PNG"));

    // The picture 0.1.0 made of its one car is taken over.
    fs::write(data.join("art/car.portrait.png"), PNG).unwrap();
    assert!(portraits.draw(&data, DEFAULT_CAR));
    assert_eq!(asked(&data), ["a_1"]);
}

#[test]
fn of_quick_choices_the_last_one_is_drawn() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // Only the last car is quick: the others would take a minute.
    let data = data("race", "[ \"$4\" = c_3 ] || exec sleep 60\ncp one.png \"$2\"");
    let portraits = Portraits::default();
    thread::scope(|s| {
        let first = s.spawn(|| portraits.draw(&data, "a_1"));
        while asked(&data).is_empty() {
            thread::sleep(Duration::from_millis(5));
        }
        let second = s.spawn(|| portraits.draw(&data, "b_2"));
        // It ends only because the second was asked for.
        while !first.is_finished() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(portraits.draw(&data, "c_3"));
        assert!(!first.join().unwrap());
        assert!(!second.join().unwrap());
    });
    assert_eq!(pictures(&data), ["c_3.png"], "nothing half done is left");
    // Dropped for a newer choice is not failed: it is drawn when it is chosen again.
    fs::write(data.join("build/gt_native"), "#!/bin/sh\ncp ../one.png \"$2\"\n").unwrap();
    assert!(portraits.draw(&data, "a_1"));
}

#[test]
fn a_car_that_cannot_be_drawn_is_logged_and_not_tried_again() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let data = data("fails", "exit 3");
    let portraits = Portraits::default();
    assert!(!portraits.draw(&data, "a_1"));
    assert!(!portraits.draw(&data, "a_1"));
    assert_eq!(asked(&data), ["a_1"]);
    assert!(fs::read_to_string(data.join("logs/portrait.log")).unwrap().contains("a_1: exit status: 3"));
    assert!(!portrait_file(&data, "a_1").exists());
    // A picture without a car in it is no picture.
    fs::write(data.join("shadow.png"), SHADOW).unwrap();
    fs::write(data.join("build/gt_native"), "#!/bin/sh\ncp ../shadow.png \"$2\"\n").unwrap();
    assert!(!portraits.draw(&data, "b_2"));
    assert!(fs::read_to_string(data.join("logs/portrait.log")).unwrap().contains("b_2: the car is not in the picture"));
    assert_eq!(pictures(&data), [""; 0], "nothing is left of it");
    // Without a built game nothing is wrong either.
    fs::remove_file(data.join("build/gt_native")).unwrap();
    assert!(!portraits.draw(&data, "c_3"));
}

#[test]
fn an_unknown_choice_shows_the_default_car() {
    let car = |code: &str| ListedCar { code: code.into(), name: code.into(), maker: String::new() };
    let cars = [car("a_1"), car(DEFAULT_CAR), car("z_9")];
    let shown = |chosen: &str| shown_car(&cars, chosen).unwrap().code.as_str();
    assert_eq!(shown("z_9"), "z_9");
    assert_eq!(shown(""), DEFAULT_CAR);
    assert_eq!(shown("../../secret"), DEFAULT_CAR);
    assert_eq!(shown_car(&cars[..1], "gone").unwrap().code, "a_1");
    assert!(shown_car(&[], "a_1").is_none());
}
