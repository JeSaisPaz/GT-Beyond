//! A mod with tracks on its way into the library: it is never in memory whole, nor twice on the disk.
//! `cargo test --release -p launcher --test large -- --ignored --nocapture` does the same with 3 GiB
//! (`GT_TEST_MIB` sets another size).

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gtcore::job::{E_CANCELLED, Job};
use gtcore::{GAME_ID, Result, sha256_file};
use launcher::state::{LauncherPaths, LauncherState};
use launcher::update::UpdateCheck;
use workshop_client::source::{ModSource, RemoteVersion};

#[path = "../../gttrack/tests/common/mod.rs"]
mod sample;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(layout.size(), Relaxed) + layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;
/// What is counted is all of the process: one at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Has one mod, as a file.
struct Shelf {
    version: RemoteVersion,
    package: PathBuf,
    job: Job,
    fetched: AtomicU64,
}

impl ModSource for Shelf {
    fn latest(&self, _: &str) -> Result<Option<RemoteVersion>> {
        Ok(Some(self.version.clone()))
    }
    fn exact(&self, _: &str, _: &str) -> Result<Option<RemoteVersion>> {
        self.latest("")
    }
    fn fetch(&self, _: &RemoteVersion, to: &Path) -> Result<()> {
        self.fetched.fetch_add(1, Relaxed);
        fs::hard_link(&self.package, to).unwrap();
        Ok(())
    }
    fn job(&self) -> Option<&Job> {
        Some(&self.job)
    }
}

fn install(name: &str, mib: usize) {
    let _one = ONE.lock().unwrap();
    let root = std::env::temp_dir().join(format!("gt-beyond-large-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let source = root.join("source");
    fs::create_dir_all(source.join("build/adc")).unwrap();
    let toml = format!(
        "id = \"harbour\"\nname = \"Harbour\"\nversion = \"1.0.0\"\nauthor = \"kaz\"\ngame = \"{GAME_ID}\"\napi = \"^1.8\"\nsource = \"made by hand\"\n"
    );
    fs::write(source.join("mod.toml"), toml).unwrap();
    let tracks = ["tracks/harbour.gttrack", "tracks/seaside.gttrack"];
    // Of bytes that do not compress.
    tracks.iter().for_each(|track| sample::write_large(&source.join(track), (mib as u64 / 2) << 20, u64::MAX, 1));
    let sums = tracks.map(|track| sha256_file(&source.join(track)).unwrap());
    let package = root.join("harbour.gtmod");
    let packed = gtcore::package::pack_dir(&source, &package).unwrap();
    fs::remove_dir_all(&source).unwrap();

    let version = RemoteVersion {
        id: "harbour".into(),
        version: "1.0.0".into(),
        sha256: packed.hash.trim_start_matches("sha256:").into(),
        size: packed.bytes,
        unpacked: Some((mib as u64) << 20),
        name: "Harbour".into(),
        ..Default::default()
    };
    let shelf = |job| Shelf { version: version.clone(), package: package.clone(), job, fetched: AtomicU64::new(0) };
    let mut state = LauncherState::open(LauncherPaths::new(root.join("data")), None).unwrap();
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    let mods = state.paths.mods_dir.clone();
    let left = || fs::read_dir(&mods).into_iter().flatten().flatten().map(|e| e.file_name().into_string().unwrap()).collect::<Vec<_>>();

    // Stopped while it is unpacked: nothing half made stays.
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let half = packed.bytes / 2;
    let job = Job::with_cancel(cancel, move |done, whole| stop.store(done > half && done < whole, Relaxed));
    let stopped = UpdateCheck::new(&state, "p").unwrap().add(&shelf(job), "harbour");
    assert_eq!(stopped.err().unwrap().code, E_CANCELLED);
    assert!(left().iter().all(|name| name == ".kept"), "{:?}", left());

    let live = LIVE.load(Relaxed);
    PEAK.store(live, Relaxed);
    let started = Instant::now();
    let shelf = shelf(Job::default());
    // As the window does it: first what it would change, then the installation.
    let coming = UpdateCheck::new(&state, "p").unwrap().plan_add(&shelf, "harbour").unwrap();
    assert_eq!(coming[0].areas, ["tracks"]);
    UpdateCheck::new(&state, "p").unwrap().add(&shelf, "harbour").unwrap().unwrap().install(&mut state).unwrap();
    assert_eq!(shelf.fetched.load(Relaxed), 1);
    // The same mod as a file.
    state.install_from_package(&package).unwrap();
    let peak = (PEAK.load(Relaxed) - live) >> 20;
    eprintln!("{mib} MiB looked at, installed and installed as a file: {:.1} s, {peak} MiB", started.elapsed().as_secs_f64());
    assert!(peak < 32, "{peak} MiB");
    for (track, sum) in tracks.iter().zip(sums) {
        assert_eq!(sha256_file(&mods.join("harbour/1.0.0").join(track)).unwrap(), sum);
    }
    assert!(left().iter().all(|name| name == "harbour" || name == ".kept"), "{:?}", left());
    drop(state);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_mod_with_tracks_is_installed_piece_by_piece() {
    install("small", 80);
}

#[test]
#[ignore = "15 GB on the disk and some minutes; run it in release"]
fn a_mod_of_gigabytes_is_installed_piece_by_piece() {
    install("gigabytes", std::env::var("GT_TEST_MIB").map_or(3 << 10, |text| text.parse().unwrap()));
}
