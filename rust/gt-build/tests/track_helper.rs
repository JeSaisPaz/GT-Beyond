//! The builder is also the helper the launcher makes the game's files of a mod's track in.

#[path = "../../trackprep/tests/common/mod.rs"]
mod tracks;

use gtcore::job::Job;

#[test]
fn the_builder_makes_a_track() {
    let temp = tracks::Temp::new("builder");
    let track = tracks::of(&tracks::roads::ring(), &temp.0);
    let file = gttrack::Reader::open(tracks::put(&track, &temp.0, "m", "ring")).unwrap();
    let made = trackprep::make_apart(env!("CARGO_BIN_EXE_gt-build").as_ref(), &file, &Job::default()).unwrap();
    assert!(made.len() == 1 && made[0].times.len() == 2 && made[0].times[1].pack.starts_with(b"PACL"));
}
