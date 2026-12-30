//! Task 7: dependencies, updates and share codes. The server, the share code and
//! every package are treated as hostile. Only 127.0.0.1 is ever contacted.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gtcore::approval::{Keys, Known, SigningKey, approval_text, known_text};
use gtcore::archive::{Limits, ZipInput, write_zip_atomic};
use gtcore::job::Job;
use gtcore::launch::{E_PROFILE_LOCKED, ProfileConfig};
use gtcore::resolver::ClashKind;
use gtcore::{CoreError, E_DEP_MISSING, E_ORDER_CYCLE, GAME_ID, Result, sha256_hex};
use launcher::share::{E_SHARE_CODE, apply_share, encode_share, plan_share};
use workshop_client::source::{
    E_CHECKSUM, E_MOD_UNAVAILABLE, E_SOURCE, E_SOURCE_OFFLINE, E_SOURCE_URL, HttpSource,
    E_SOURCE_BUSY, E_SOURCE_TIMEOUT, MAX_PACKAGE_BYTES, ModSource, PLAY_UPDATE_DEADLINE, RemoteVersion,
};
use launcher::state::{LauncherPaths, LauncherState};
use launcher::update::{E_CHANGED, UpdateCheck, add_with_dependencies, update_preset, update_preset_accepting};

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gtlauncher-update-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn paths(root: &Path) -> LauncherPaths {
    let state_dir = root.join("state");
    LauncherPaths {
        mods_dir: state_dir.join("mods"),
        data_root: root.join("data"),
        standard_memstick: root.join("memstick"),
        executable: None,
        game_exe: None,
        state_dir,
    }
}

/// A launcher with the preset "p" selected.
fn launcher(root: &Path) -> LauncherState {
    let mut state = LauncherState::open(paths(root), None).unwrap();
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    state
}

fn mod_toml(id: &str, version: &str, extra: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\nauthor = \"test\"\ngame = \"{GAME_ID}\"\napi = \"^1\"\n{extra}"
    )
}

/// A `.gtmod` as `gtmod` builds it.
fn package(root: &Path, id: &str, version: &str, extra: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let dir = root.join(format!("src/{id}-{version}"));
    fs::create_dir_all(dir.join("build/adc")).unwrap();
    fs::write(dir.join("mod.toml"), mod_toml(id, version, extra)).unwrap();
    for (name, text) in files {
        fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        fs::write(dir.join(name), text).unwrap();
        if name.ends_with(".ts") {
            let built = dir.join(gtcore::package::built_path(name));
            fs::create_dir_all(built.parent().unwrap()).unwrap();
            fs::write(built, "ADCH012\0").unwrap();
        }
    }
    let out = root.join(format!("src/{id}-{version}.gtmod"));
    gtcore::package::pack_dir(&dir, &out).unwrap();
    fs::read(out).unwrap()
}

/// A server that holds what it is given and can lie about it.
#[derive(Default)]
struct Fake {
    packages: BTreeMap<(String, String), Vec<u8>>,
    offline: Cell<bool>,
    sha_lie: Option<String>,
    size_lie: Option<u64>,
    fetched: RefCell<Vec<String>>,
    keys: Option<Keys>,
    signatures: BTreeMap<(String, String), String>,
    known: Vec<Known>,
}

impl Fake {
    fn publish(&mut self, root: &Path, id: &str, version: &str, extra: &str, files: &[(&str, &str)]) {
        let bytes = package(root, id, version, extra, files);
        self.packages.insert((id.into(), version.into()), bytes);
    }

    fn remote(&self, id: &str, version: &str) -> Option<RemoteVersion> {
        let bytes = self.packages.get(&(id.to_string(), version.to_string()))?;
        Some(RemoteVersion {
            id: id.into(),
            version: version.into(),
            sha256: self.sha_lie.clone().unwrap_or_else(|| sha256_hex(bytes)),
            size: self.size_lie.unwrap_or(bytes.len() as u64),
            signature: self.signatures.get(&(id.to_string(), version.to_string())).cloned(),
            ..Default::default()
        })
    }

    fn reach(&self) -> Result<()> {
        if self.offline.get() {
            return Err(CoreError::new(E_SOURCE_OFFLINE, "no network"));
        }
        Ok(())
    }
}

impl ModSource for Fake {
    fn latest(&self, id: &str) -> Result<Option<RemoteVersion>> {
        self.reach()?;
        let newest = self
            .packages
            .keys()
            .filter(|(i, _)| i == id)
            .max_by_key(|(_, v)| semver::Version::parse(v).unwrap());
        Ok(newest.and_then(|(_, v)| self.remote(id, v)))
    }

    fn exact(&self, id: &str, version: &str) -> Result<Option<RemoteVersion>> {
        self.reach()?;
        Ok(self.remote(id, version))
    }

    fn keys(&self) -> Option<&Keys> {
        self.keys.as_ref()
    }

    fn known(&self, _: &str) -> Result<Vec<Known>> {
        Ok(self.known.clone())
    }

    fn fetch(&self, v: &RemoteVersion, to: &Path) -> Result<()> {
        self.reach()?;
        self.fetched.borrow_mut().push(format!("{} {}", v.id, v.version));
        fs::write(to, &self.packages[&(v.id.clone(), v.version.clone())]).unwrap();
        Ok(())
    }
}

/// Every path under `dir`, relative, files and folders.
fn listing(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).into_iter().flatten() {
            let path = entry.unwrap().path();
            out.push(path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

fn preset(state: &LauncherState) -> ProfileConfig {
    state.store.load("p").unwrap()
}

fn pins(state: &LauncherState) -> Vec<(String, String)> {
    preset(state).pins.into_iter().map(|(id, pin)| (id, pin.version)).collect()
}

fn pin(id: &str, version: &str) -> (String, String) {
    (id.to_string(), version.to_string())
}

fn ids(versions: &[RemoteVersion]) -> Vec<&str> {
    versions.iter().map(|v| v.id.as_str()).collect()
}

fn save_file(memstick: &Path) -> PathBuf {
    memstick.join("PSP/SAVEDATA/UCES01245-GAMEDAT/GAME.DAT")
}

fn write_save(state: &LauncherState, data: &str) {
    let file = save_file(&state.save_root("p").unwrap());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, data).unwrap();
}

#[test]
fn a_version_the_owner_has_not_signed_is_named() {
    let root = temp_root("signed");
    let owner = SigningKey::from_hex(&"31".repeat(32)).unwrap();
    let stranger = SigningKey::from_hex(&"32".repeat(32)).unwrap();
    let mut server = Fake { keys: Some(Keys::parse(&owner.public_hex()).unwrap()), ..Fake::default() };
    // Signed by the owner, as his approval does it: the version, and the list of what it holds.
    server.publish(&root, "m", "1.0.0", "", &[("notes.txt", "first"), ("data.bin", "\0one")]);
    let first = &server.packages[&("m".to_string(), "1.0.0".to_string())];
    let package = root.join("first.gtmod");
    fs::write(&package, first).unwrap();
    let files = gtcore::scan::scan_package(&package).unwrap().needs_approval;
    let text = approval_text("m", "1.0.0", &sha256_hex(first), false);
    server.signatures.insert(("m".into(), "1.0.0".into()), owner.sign(&text));
    server.known = vec![Known { signature: owner.sign(&known_text("m", &files)), files }];
    let mut state = launcher(&root);
    assert!(!UpdateCheck::new(&state, "p").unwrap().plan_add(&server, "m").unwrap()[0].unsigned);
    add_with_dependencies(&server, &mut state, "m").unwrap();

    // Only plain text changed: the server approves it alone, and the signed list covers it.
    server.publish(&root, "m", "1.1.0", "", &[("notes.txt", "second"), ("data.bin", "\0one")]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!((report.updated, report.unsigned), (vec!["m".to_string()], vec![]), "{:?}", report.failed);

    // A new binary file nobody signed, with a stranger's signature on the version.
    server.publish(&root, "m", "1.2.0", "", &[("data.bin", "\0two")]);
    let text = approval_text("m", "1.2.0", &sha256_hex(&server.packages[&("m".to_string(), "1.2.0".to_string())]), false);
    server.signatures.insert(("m".into(), "1.2.0".into()), stranger.sign(&text));
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!((&report.updated, &report.unsigned), (&vec!["m".to_string()], &vec!["m".to_string()]), "{:?}", report.failed);

    // A share code of it says the same to a friend.
    let code = encode_share(&preset(&state), &state.library).unwrap();
    let mut friend = launcher(&temp_root("signed-friend"));
    let plan = plan_share(&code, &server, &friend.library).unwrap();
    assert_eq!(apply_share(&plan, &server, &mut friend).unwrap(), ["m"]);
}

#[test]
fn dependencies_are_installed_first() {
    let root = temp_root("abc");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "1.0.0", "depends = [\"c\"]\n", &[]);
    server.publish(&root, "c", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    write_save(&state, "before");
    let installed = add_with_dependencies(&server, &mut state, "a").unwrap();
    assert_eq!(ids(&installed), ["c", "b", "a"]);
    assert_eq!(preset(&state).order, ["c", "b", "a"]);
    assert_eq!(pins(&state), [pin("a", "1.0.0"), pin("b", "1.0.0"), pin("c", "1.0.0")]);
    assert_eq!(preset(&state).pins["a"].sha256.as_deref(), Some(installed[2].sha256.as_str()));
    // The save was backed up before the preset changed.
    let backup = save_file(&state.backup_dir("p").join("000001"));
    assert_eq!(fs::read_to_string(backup).unwrap(), "before");
    assert!(state.launch_plan().is_ok());
    // Nothing is left of the downloads.
    assert!(listing(&state.paths.mods_dir).iter().all(|path| !path.starts_with('.')));
    // Adding again downloads nothing; into Vanilla nothing can be added.
    assert!(add_with_dependencies(&server, &mut state, "a").unwrap().is_empty());
    assert_eq!(server.fetched.borrow().len(), 3);
    state.select_profile("vanilla").unwrap();
    assert_eq!(add_with_dependencies(&server, &mut state, "a").unwrap_err().code, E_PROFILE_LOCKED);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_missing_dependency_is_named_and_nothing_is_pinned() {
    let root = temp_root("missing");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "1.0.0", "depends = [\"gone\"]\n", &[]);
    let mut state = launcher(&root);
    let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
    assert_eq!(error.code, E_DEP_MISSING);
    assert!(error.message.contains("'gone'") && error.message.contains("'b'"), "{}", error.message);
    assert!(preset(&state).enabled.is_empty() && preset(&state).pins.is_empty());
    assert!(listing(&state.paths.mods_dir).is_empty(), "{:?}", listing(&state.paths.mods_dir));
    assert_eq!(add_with_dependencies(&server, &mut state, "nope").unwrap_err().code, E_MOD_UNAVAILABLE);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_dependency_cycle_is_an_error() {
    let root = temp_root("cycle");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "1.0.0", "depends = [\"a\"]\n", &[]);
    let mut state = launcher(&root);
    let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
    assert_eq!(error.code, E_ORDER_CYCLE);
    assert!(preset(&state).enabled.is_empty());
    assert!(listing(&state.paths.mods_dir).is_empty());
    let _ = fs::remove_dir_all(root);
}

const ROW: &str = r#"{"format":"gt.specdb.row.v1","table":"CAR","ops":[{"row":"7"}]}"#;
/// Another record, so that a mod changes tables before its update does so elsewhere.
const OWN_ROW: &str = r#"{"format":"gt.specdb.row.v1","table":"CAR","ops":[{"row":"3"}]}"#;

#[test]
fn an_update_that_clashes_keeps_the_old_version_and_the_game_starts() {
    let root = temp_root("clash");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[("patches/own.json", OWN_ROW)]);
    server.publish(&root, "b", "1.0.0", "", &[("patches/p.json", ROW)]);
    server.publish(&root, "c", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    for id in ["a", "b", "c"] {
        add_with_dependencies(&server, &mut state, id).unwrap();
    }
    server.publish(&root, "a", "2.0.0", "", &[("patches/own.json", OWN_ROW), ("patches/p.json", ROW)]);
    server.publish(&root, "c", "2.0.0", "", &[]);
    // A preset without pins still keeps what it runs.
    let mut unpinned = preset(&state);
    unpinned.pins.clear();
    state.store.save(&unpinned).unwrap();
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    // The update that does not clash still happens.
    assert_eq!(report.updated, ["c"]);
    assert_eq!(report.kept_old.len(), 1);
    let (id, clash) = &report.kept_old[0];
    assert_eq!((id.as_str(), clash.first.as_str(), clash.second.as_str()), ("a", "a", "b"));
    assert_eq!(clash.what, ClashKind::Row { table: "CAR".into(), record: "7".into() });
    assert!(!report.offline && report.held.is_empty() && report.failed.is_empty());
    assert_eq!(pins(&state), [pin("a", "1.0.0"), pin("b", "1.0.0"), pin("c", "2.0.0")]);
    assert!(state.launch_plan().is_ok());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updates_that_only_fit_together_are_taken_together() {
    let root = temp_root("together");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[("patches/p.json", ROW)]);
    server.publish(&root, "b", "1.0.0", "", &[("patches/own.json", OWN_ROW)]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    add_with_dependencies(&server, &mut state, "b").unwrap();
    // The record moves from one mod to the other.
    server.publish(&root, "a", "2.0.0", "", &[]);
    server.publish(&root, "b", "2.0.0", "", &[("patches/own.json", OWN_ROW), ("patches/p.json", ROW)]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!(report.updated, ["a", "b"]);
    assert!(report.kept_old.is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_update_installs_its_new_dependency_after_a_backup_and_never_downgrades() {
    let root = temp_root("update");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.1.0", "", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    write_save(&state, "before the update");

    server.publish(&root, "a", "1.2.0", "depends = [\"lib\"]\n", &[]);
    server.publish(&root, "lib", "1.0.0", "", &[]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!(report.updated, ["a"]);
    assert_eq!(pins(&state), [pin("a", "1.2.0"), pin("lib", "1.0.0")]);
    let backups = state.backup_dir("p");
    let newest = fs::read_dir(&backups).unwrap().map(|e| e.unwrap().path()).max().unwrap();
    assert_eq!(fs::read_to_string(save_file(&newest)).unwrap(), "before the update");

    // The server now offers an older version as the latest.
    server.packages.retain(|(id, v), _| !(id == "a" && v == "1.2.0"));
    let count = fs::read_dir(&backups).unwrap().count();
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty() && report.failed.is_empty());
    assert_eq!(pins(&state)[0], pin("a", "1.2.0"));
    assert_eq!(fs::read_dir(&backups).unwrap().count(), count, "no change, no backup");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn offline_changes_nothing() {
    let root = temp_root("offline");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    server.publish(&root, "a", "2.0.0", "", &[]);
    server.offline.set(true);
    let before = (preset(&state), listing(&root));

    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dead = HttpSource::new(&format!("http://127.0.0.1:{port}"), Job::default()).unwrap();
    for source in [Some(&server as &dyn ModSource), Some(&dead), None] {
        let report = update_preset(source, &mut state, "p").unwrap();
        assert!(report.offline && report.updated.is_empty());
        assert_eq!((preset(&state), listing(&root)), before);
    }
    assert_eq!(add_with_dependencies(&server, &mut state, "a2").unwrap_err().code, E_SOURCE_OFFLINE);
    assert!(state.launch_plan().is_ok());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_wrong_checksum_or_size_leaves_nothing_in_the_library() {
    let root = temp_root("checksum");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    let length = server.packages[&("a".to_string(), "1.0.0".to_string())].len() as u64;
    for (sha, size) in [
        (Some("0".repeat(64)), None),
        (Some("../../escape".to_string()), None),
        (None, Some(length - 1)),
        (None, Some(MAX_PACKAGE_BYTES + 1)),
        (None, Some(u64::MAX)),
    ] {
        server.sha_lie = sha.clone();
        server.size_lie = size;
        server.fetched.borrow_mut().clear();
        let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
        assert!(error.code == E_CHECKSUM || error.code == E_SOURCE, "{sha:?} {size:?}: {error}");
        assert!(listing(&state.paths.mods_dir).is_empty(), "{:?}", listing(&state.paths.mods_dir));
        assert!(preset(&state).enabled.is_empty());
        if size.is_some_and(|s| s > MAX_PACKAGE_BYTES) {
            assert!(server.fetched.borrow().is_empty(), "refused before downloading");
        }
    }
    let _ = fs::remove_dir_all(root);
}

fn zip_of(entries: &[(&str, &[u8])], symlink: Option<(&str, &str)>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        writer.start_file(name.to_string(), options).unwrap();
        writer.write_all(data).unwrap();
    }
    if let Some((name, target)) = symlink {
        writer.add_symlink(name.to_string(), target.to_string(), options).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn hostile_packages_write_nothing_outside_and_nothing_inside() {
    let root = temp_root("hostile");
    let mut state = launcher(&root);
    let toml = mod_toml("a", "1.0.0", "");
    let toml = toml.as_bytes();
    let zeros = vec![0u8; 8 << 20];
    let zstd_bomb = zstd::stream::encode_all(&vec![0u8; 65 << 20][..], 3).unwrap();
    let other = mod_toml("other", "1.0.0", "");
    let newer = mod_toml("a", "9.0.0", "");
    let mut tar_gz = vec![0x1f, 0x8b, 8, 0];
    tar_gz.resize(1024, 0);
    let undeclared = b"import { readText } from \"gtts:unsafe/fs\";\n";
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("traversal", zip_of(&[("mod.toml", toml), ("../../../escaped", b"x")], None), "E_PACKAGE_PATH"),
        ("absolute", zip_of(&[("mod.toml", toml), ("/tmp/escaped", b"x")], None), "E_PACKAGE_PATH"),
        ("symlink", zip_of(&[("mod.toml", toml)], Some(("link", "/etc/passwd"))), "E_PACKAGE_SYMLINK"),
        ("zip bomb", zip_of(&[("mod.toml", toml), ("big.bin", &zeros)], None), "E_PACKAGE_LIMIT"),
        ("zstd bomb", zip_of(&[("mod.toml", toml), ("big.bin.zst", &zstd_bomb)], None), "E_PACKAGE_SIZE"),
        ("another id", zip_of(&[("mod.toml", other.as_bytes())], None), E_SOURCE),
        ("another version", zip_of(&[("mod.toml", newer.as_bytes())], None), E_SOURCE),
        ("tar archive", tar_gz, "E_PACKAGE_ZIP"),
        ("undeclared use", zip_of(&[("mod.toml", toml), ("scripts/main.ts", undeclared)], None), "E_UNDECLARED_PERMISSION"),
    ];
    let outside = listing(&root);
    for (name, bytes, code) in cases {
        let mut server = Fake::default();
        server.packages.insert(("a".into(), "1.0.0".into()), bytes);
        let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
        assert_eq!(error.code, code, "{name}: {error}");
        assert_eq!(listing(&root), outside, "{name}");
    }
    assert!(!Path::new("/tmp/escaped").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn ids_and_versions_cannot_leave_the_library() {
    let root = temp_root("ids");
    let mut state = launcher(&root);
    let server = Fake::default();
    for id in ["../x", "..", "a/b", "a\\b", "c:", "a.", "con", ""] {
        let error = add_with_dependencies(&server, &mut state, id).unwrap_err();
        assert_eq!(error.code, "E_MANIFEST_FIELD", "{id:?}: {error}");
    }
    // A server that answers with another id, or a version that is a path.
    struct Liar(&'static str, &'static str);
    impl ModSource for Liar {
        fn latest(&self, _: &str) -> Result<Option<RemoteVersion>> {
            Ok(Some(RemoteVersion {
                id: self.0.into(),
                version: self.1.into(),
                sha256: "0".repeat(64),
                size: 1,
                ..Default::default()
            }))
        }
        fn exact(&self, id: &str, _: &str) -> Result<Option<RemoteVersion>> {
            self.latest(id)
        }
        fn fetch(&self, _: &RemoteVersion, _: &Path) -> Result<()> {
            panic!("downloaded something it should have refused");
        }
    }
    // Upper case would share a folder on Windows; ".sha256" a file with another version's.
    for liar in [
        Liar("other", "1.0.0"),
        Liar("a", "../1.0.0"),
        Liar("a", "1.0.0/../.."),
        Liar("a", "latest"),
        Liar("a", "1.0.0-RC1"),
        Liar("a", "1.0.0-x.sha256"),
    ] {
        let error = add_with_dependencies(&liar, &mut state, "a").unwrap_err();
        assert_eq!(error.code, E_SOURCE, "{} {}: {error}", liar.0, liar.1);
    }
    assert!(listing(&state.paths.mods_dir).is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_update_that_asks_for_more_waits_for_the_player() {
    let root = temp_root("permissions");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    assert!(state.pending_prompt.is_none());

    // Becomes unsafe and wants files.
    server.publish(&root, "a", "2.0.0", "unsafe = true\npermissions = [\"fs\"]\n", &[]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty());
    assert_eq!(report.held.len(), 1);
    assert_eq!((report.held[0].mod_id.as_str(), report.held[0].is_unsafe), ("a", true));
    assert_eq!(pins(&state), [pin("a", "1.0.0")]);
    assert_eq!(state.launch_plan().unwrap().badges.mods[0].version, "1.0.0");
    assert_eq!(state.pending_prompt.as_ref().unwrap().permissions, ["fs"]);
    state.respond_permission_prompt("a", true).unwrap();
    assert_eq!(update_preset(Some(&server), &mut state, "p").unwrap().updated, ["a"]);
    assert_eq!(server.fetched.borrow().len(), 2, "the held version is not downloaded again");

    // The approval of "fs" does not cover "net".
    server.publish(&root, "a", "3.0.0", "unsafe = true\npermissions = [\"fs\", \"net\"]\n", &[]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!(report.held[0].permissions, ["fs", "net"]);
    state.respond_permission_prompt("a", false).unwrap();
    // Refusing keeps the old approval, and is not asked again.
    assert_eq!(state.launch_plan().unwrap().badges.mods[0].version, "2.0.0");
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!((report.updated.len(), report.held.len()), (0, 1));
    assert!(state.pending_prompt.is_none());
    assert!(state.launch_plan().is_ok());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_update_that_adds_a_raw_hook_is_not_covered_by_an_earlier_yes() {
    let root = temp_root("raw-hook");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "permissions = [\"json\"]\nunsafe = false\n", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    state.respond_permission_prompt("a", true).unwrap();
    let hook = "permissions = [\"json\"]\n[[raw_hooks]]\nfunction = \"0x1000\"\nmode = \"before\"\nscript = \"scripts/main.ts\"\nexport = \"main\"\n";
    server.publish(&root, "a", "2.0.0", hook, &[("scripts/main.ts", "export function main(): void {}\n")]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty() && report.held[0].is_unsafe);
    assert_eq!(pins(&state), [pin("a", "1.0.0")]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_share_code_installs_the_same_mods_and_versions() {
    let root = temp_root("share");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "0.3.0", "", &[]);
    let mut sharer = launcher(&root.join("one"));
    add_with_dependencies(&server, &mut sharer, "a").unwrap();
    // Disabled and enabled again: still shareable.
    sharer.disable_mod("a").unwrap();
    sharer.enable_mod("a").unwrap();
    let code = encode_share(&preset(&sharer), &sharer.library).unwrap();
    assert!(code.starts_with("GTB1-"), "{code}");

    // Newer versions exist by the time it is pasted.
    server.publish(&root, "b", "0.4.0", "", &[]);
    let mut friend = launcher(&root.join("two"));
    // Typed by hand: lower case and grouped.
    let typed = format!("GTB1-{}", code[5..].to_lowercase().as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-"));
    let plan = plan_share(&typed, &server, &friend.library).unwrap();
    assert!(plan.unavailable.is_empty());
    assert_eq!(ids(&plan.install), ["b", "a"]);
    assert!(listing(&friend.paths.mods_dir).is_empty(), "planning installs nothing");
    write_save(&friend, "friend");
    apply_share(&plan, &server, &mut friend).unwrap();
    assert_eq!(pins(&friend), [pin("a", "1.0.0"), pin("b", "0.3.0")]);
    assert_eq!(preset(&friend).order, preset(&sharer).order);
    assert_eq!(fs::read_to_string(save_file(&friend.backup_dir("p").join("000001"))).unwrap(), "friend");
    assert_eq!(encode_share(&preset(&friend), &friend.library).unwrap(), code);
    assert!(friend.launch_plan().is_ok());

    // A mod installed from a folder cannot be shared.
    let dir = root.join("local");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.toml"), mod_toml("local", "1.0.0", "")).unwrap();
    friend.install_from_dir(&dir).unwrap();
    friend.enable_mod("local").unwrap();
    let error = encode_share(&preset(&friend), &friend.library).unwrap_err();
    assert_eq!(error.code, E_SHARE_CODE);
    assert!(error.message.contains("'local'"), "{}", error.message);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn unavailable_mods_are_listed_before_anything_is_written() {
    let root = temp_root("unavailable");
    let mut server = Fake::default();
    for id in ["a", "b", "c"] {
        server.publish(&root, id, "1.0.0", "", &[]);
    }
    let mut sharer = launcher(&root.join("one"));
    for id in ["a", "b", "c"] {
        add_with_dependencies(&server, &mut sharer, id).unwrap();
    }
    let code = encode_share(&preset(&sharer), &sharer.library).unwrap();
    // "b" is gone; "c" was replaced by something else under the same version.
    server.packages.remove(&("b".to_string(), "1.0.0".to_string()));
    server.publish(&root, "c", "1.0.0", "", &[("extra.txt", "changed")]);
    let mut friend = launcher(&root.join("two"));
    let before = listing(&root.join("two"));
    let plan = plan_share(&code, &server, &friend.library).unwrap();
    let unavailable: Vec<&str> = plan.unavailable.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(unavailable, ["b", "c"]);
    let error = apply_share(&plan, &server, &mut friend).unwrap_err();
    assert_eq!(error.code, E_MOD_UNAVAILABLE);
    assert!(error.message.contains("b 1.0.0") && error.message.contains("c 1.0.0"), "{}", error.message);
    assert_eq!(listing(&root.join("two")), before);
    let _ = fs::remove_dir_all(root);
}

/// A code carrying exactly `text`, built as `encode_share` builds one.
fn code_of(text: &[u8]) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let bytes = zstd::stream::encode_all(text, 3).unwrap();
    let (mut out, mut bits, mut held) = (String::from("GTB1-"), 0u32, 0u32);
    for byte in bytes {
        held = (held << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(held >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(held << (5 - bits)) as usize & 31] as char);
    }
    out
}

#[test]
fn bad_share_codes_are_refused() {
    let root = temp_root("codes");
    let server = Fake::default();
    let state = launcher(&root);
    let sha = "a".repeat(64);
    let good = code_of(format!("a 1.0.0 {sha}\n").as_bytes());
    assert!(plan_share(&good, &server, &state.library).is_ok());
    let many: String = (0..65).map(|n| format!("m{n} 1.0.0 {sha}\n")).collect();
    let cases = [
        String::new(),
        "hello".into(),
        "GTB1-".into(),
        "GTB1-!!!!".into(),
        "GTB2-0000".into(),
        good[..good.len() - 3].to_string(),
        code_of(format!("../x 1.0.0 {sha}\n").as_bytes()),
        code_of(format!("a ../1 {sha}\n").as_bytes()),
        code_of(b"a 1.0.0 beef\n"),
        code_of(format!("a 1.0.0 {sha} extra\n").as_bytes()),
        code_of(format!("a 1.0.0 {sha}\na 2.0.0 {sha}\n").as_bytes()),
        code_of(many.as_bytes()),
    ];
    for code in cases {
        let error = plan_share(&code, &server, &state.library).unwrap_err();
        assert_eq!(error.code, E_SHARE_CODE, "{:.60}: {error}", code);
    }
    // A megabyte pasted, and a small code that unpacks to a lot: both are cut
    // off by size, before anything is made of them.
    for (code, why) in [
        (format!("GTB1-{}", "0".repeat(1 << 20)), "too long"),
        (code_of(&vec![b'x'; 8 << 20]), "holds too much"),
    ] {
        let error = plan_share(&code, &server, &state.library).unwrap_err();
        assert_eq!(error.code, E_SHARE_CODE);
        assert!(error.message.contains(why), "{error}");
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_mod_installed_from_a_folder_is_never_replaced_by_the_server() {
    let root = temp_root("own-mod");
    let mut server = Fake::default();
    server.publish(&root, "mine", "9.0.0", "permissions = [\"fs\"]\nunsafe = true\n", &[]);
    let mut state = launcher(&root);
    let dir = root.join("own");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.toml"), mod_toml("mine", "1.0.0", "permissions = [\"fs\"]\nunsafe = true\n")).unwrap();
    state.install_from_dir(&dir).unwrap();
    state.respond_permission_prompt("mine", true).unwrap();
    state.enable_mod("mine").unwrap();
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty() && report.held.is_empty() && server.fetched.borrow().is_empty());
    assert_eq!(pins(&state), [pin("mine", "1.0.0")]);

    // Asked for by name, the server's is installed, and the approval of the
    // player's own mod does not carry over.
    state.disable_mod("mine").unwrap();
    add_with_dependencies(&server, &mut state, "mine").unwrap();
    assert_eq!(pins(&state), [pin("mine", "9.0.0")]);
    assert_eq!(state.launch_plan().unwrap_err().code, "E_PERMISSION_DENIED");
    let _ = fs::remove_dir_all(root);
}

/// A preset of its own, selected.
fn another(state: &mut LauncherState, id: &str) {
    state.create_preset(id, id, None).unwrap();
    state.select_profile(id).unwrap();
}

const UNSAFE: &str = "unsafe = true\npermissions = [\"fs\"]\n";

#[test]
fn every_new_build_of_an_unsafe_mod_is_asked_about() {
    let root = temp_root("unsafe");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", UNSAFE, &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    state.respond_permission_prompt("a", true).unwrap();
    assert!(state.launch_plan().is_ok());

    // The same permissions, another build.
    server.publish(&root, "a", "2.0.0", UNSAFE, &[]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty());
    assert_eq!(report.held[0].version, "2.0.0");
    assert_eq!(state.pending_prompt.as_ref().unwrap().version, "2.0.0");
    assert_eq!(report.ask.as_ref(), state.pending_prompt.as_ref(), "what the window asks about");
    state.respond_permission_prompt("a", true).unwrap();
    assert_eq!(update_preset(Some(&server), &mut state, "p").unwrap().updated, ["a"]);
    assert!(state.launch_plan().is_ok());

    // The same version with other content, after the first is gone.
    another(&mut state, "other");
    state.delete_preset("p").unwrap();
    fs::remove_dir_all(state.paths.mods_dir.join("a")).unwrap();
    server.publish(&root, "a", "2.0.0", UNSAFE, &[("extra.txt", "changed")]);
    state.refresh_mods();
    add_with_dependencies(&server, &mut state, "a").unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, "E_PERMISSION_DENIED");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_held_or_clashing_update_is_not_installed_for_other_presets() {
    let root = temp_root("held");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[("patches/own.json", OWN_ROW)]);
    server.publish(&root, "b", "1.0.0", "", &[("patches/p.json", ROW)]);
    server.publish(&root, "c", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    for id in ["a", "b", "c"] {
        add_with_dependencies(&server, &mut state, id).unwrap();
    }
    server.publish(&root, "a", "2.0.0", "", &[("patches/own.json", OWN_ROW), ("patches/p.json", ROW)]);
    server.publish(&root, "c", "2.0.0", UNSAFE, &[]);
    // A preset that does not pin "c" keeps the version it runs.
    state.create_preset("unpinned", "Unpinned", None).unwrap();
    let mut unpinned = state.store.load("unpinned").unwrap();
    unpinned.enable("c");
    state.store.save(&unpinned).unwrap();
    for _ in 0..2 {
        let report = update_preset(Some(&server), &mut state, "p").unwrap();
        assert_eq!((report.kept_old.len(), report.held.len()), (1, 1));
    }
    assert_eq!(server.fetched.borrow().len(), 5, "each rejected update is downloaded once");
    assert!(state.library.get("a", Some("2.0.0")).is_none());
    assert!(state.library.get("c", Some("2.0.0")).is_none());
    another(&mut state, "other");
    state.enable_mod("a").unwrap();
    state.enable_mod("c").unwrap();
    let pinned: Vec<String> = state.store.load("other").unwrap().pins.into_values().map(|p| p.version).collect();
    assert_eq!(pinned, ["1.0.0", "1.0.0"]);

    // Approved, the kept download is taken without fetching it again.
    state.select_profile("p").unwrap();
    update_preset(Some(&server), &mut state, "p").unwrap();
    state.respond_permission_prompt("c", true).unwrap();
    assert_eq!(update_preset(Some(&server), &mut state, "p").unwrap().updated, ["c"]);
    assert_eq!(server.fetched.borrow().len(), 5);
    state.select_profile("unpinned").unwrap();
    let profile = state.store.load("unpinned").unwrap();
    assert_eq!(state.shown_mods().unwrap().iter().find(|m| m.id == "c").unwrap().version, "1.0.0");
    assert_eq!(profile.pins["c"].version, "1.0.0");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn enabling_takes_the_newest_approved_version() {
    let root = temp_root("approved");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", UNSAFE, &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    state.respond_permission_prompt("a", true).unwrap();
    // Another preset gets a newer build that nobody approved.
    server.publish(&root, "a", "2.0.0", UNSAFE, &[]);
    another(&mut state, "second");
    add_with_dependencies(&server, &mut state, "a").unwrap();
    another(&mut state, "third");
    state.enable_mod("a").unwrap();
    assert_eq!(state.store.load("third").unwrap().pins["a"].version, "1.0.0");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_change_that_could_not_be_played_is_not_saved() {
    let root = temp_root("unplayable");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[]);
    server.publish(&root, "enemy", "1.0.0", "conflicts = [\"a\"]\n", &[]);
    server.publish(&root, "x", "1.0.0", "depends = [\"y\"]\n", &[]);
    server.publish(&root, "y", "1.0.0", "depends = [\"x\"]\n", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    let before = (preset(&state), listing(&root.join("state")));
    let error = add_with_dependencies(&server, &mut state, "enemy").unwrap_err();
    assert_eq!(error.code, "E_CONFLICT");
    assert_eq!((preset(&state), listing(&root.join("state"))), before);

    let sha = |id: &str| server.remote(id, "1.0.0").unwrap().sha256;
    let looped = code_of(format!("x 1.0.0 {}\ny 1.0.0 {}\n", sha("x"), sha("y")).as_bytes());
    let conflict = code_of(format!("a 1.0.0 {}\nenemy 1.0.0 {}\n", sha("a"), sha("enemy")).as_bytes());
    for (code, expected) in [(looped, E_ORDER_CYCLE), (conflict, "E_CONFLICT")] {
        let plan = plan_share(&code, &server, &state.library).unwrap();
        assert_eq!(apply_share(&plan, &server, &mut state).unwrap_err().code, expected);
        assert_eq!((preset(&state), listing(&root.join("state"))), before);
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn apply_takes_only_what_the_code_names() {
    let root = temp_root("apply-checks");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]);
    server.publish(&root, "b", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    // A code that leaves out a dependency.
    let alone = code_of(format!("a 1.0.0 {}\n", server.remote("a", "1.0.0").unwrap().sha256).as_bytes());
    let mut plan = plan_share(&alone, &server, &state.library).unwrap();
    assert_eq!(apply_share(&plan, &server, &mut state).unwrap_err().code, E_DEP_MISSING);
    // The server changes the package between the look and the install.
    server.publish(&root, "a", "1.0.0", "", &[("extra.txt", "other")]);
    plan.install = vec![server.remote("a", "1.0.0").unwrap()];
    assert_eq!(apply_share(&plan, &server, &mut state).unwrap_err().code, E_MOD_UNAVAILABLE);
    assert!(preset(&state).enabled.is_empty());
    assert!(listing(&state.paths.mods_dir).is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_hostile_chain_of_dependencies_is_cut_off() {
    let root = temp_root("chain");
    let mut server = Fake::default();
    for n in 0..70 {
        server.publish(&root, &format!("m{n}"), "1.0.0", &format!("depends = [\"m{}\"]\n", n + 1), &[]);
    }
    let mut state = launcher(&root);
    let error = add_with_dependencies(&server, &mut state, "m0").unwrap_err();
    assert_eq!(error.code, E_SOURCE, "{error}");
    assert!(server.fetched.borrow().len() <= 64, "{}", server.fetched.borrow().len());
    assert!(listing(&state.paths.mods_dir).is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_dependency_that_is_a_device_name_is_never_asked_for() {
    struct Watch(Fake, RefCell<Vec<String>>);
    impl ModSource for Watch {
        fn latest(&self, id: &str) -> Result<Option<RemoteVersion>> {
            self.1.borrow_mut().push(id.to_string());
            self.0.latest(id)
        }
        fn exact(&self, id: &str, version: &str) -> Result<Option<RemoteVersion>> {
            self.0.exact(id, version)
        }
        fn fetch(&self, v: &RemoteVersion, to: &Path) -> Result<()> {
            self.0.fetch(v, to)
        }
    }
    let root = temp_root("device");
    let mut server = Fake::default();
    // Our own packer refuses such a mod, so this package is made by hand.
    let toml = mod_toml("a", "1.0.0", "depends = [\"nul\"]\n");
    let entry = ZipInput { name: "mod.toml".into(), data: toml.into_bytes(), deflate: true };
    let file = root.join("a.gtmod");
    write_zip_atomic(&file, &[entry], &Limits::default()).unwrap();
    server.packages.insert(("a".into(), "1.0.0".into()), fs::read(file).unwrap());
    let server = Watch(server, RefCell::default());
    let mut state = launcher(&root);
    let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
    assert_eq!(error.code, "E_PACKAGE_MANIFEST", "{error}");
    assert_eq!(*server.1.borrow(), ["a"]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_download_never_takes_the_folder_of_a_version_that_differs_in_case() {
    let root = temp_root("case");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0-rc1", "", &[]);
    let mut state = launcher(&root);
    let dir = root.join("own");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.toml"), mod_toml("a", "1.0.0-RC1", "")).unwrap();
    state.install_from_dir(&dir).unwrap();
    let error = add_with_dependencies(&server, &mut state, "a").unwrap_err();
    assert!(error.message.contains("case"), "{error}");
    assert!(state.library.get("a", Some("1.0.0-RC1")).is_some());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn play_checks_the_files_against_the_pinned_package() {
    let root = temp_root("integrity");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[("scripts/main.ts", "export const speed = 1;\n")]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    assert!(state.launch_plan().is_ok());
    let script = state.paths.mods_dir.join("a/1.0.0/scripts/main.ts");
    // The time is set by hand: the clock that stamps files is too coarse for a test.
    let edit = |speed: u32, seconds: u64| {
        fs::write(&script, format!("export const speed = {speed};\n")).unwrap();
        let file = fs::File::options().write(true).open(&script).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)).unwrap();
    };
    edit(9, 1000);
    let error = state.launch_plan().unwrap_err();
    assert_eq!(error.code, E_CHECKSUM, "{error}");
    // Touched but unchanged is fine. The checksum file is replaced, not written over: half of one stops the preset.
    let (noted, reader) = (state.paths.mods_dir.join("a/1.0.0.sha256"), root.join("reader"));
    let old = fs::read(&noted).unwrap();
    fs::hard_link(&noted, &reader).unwrap();
    edit(1, 2000);
    assert!(state.launch_plan().is_ok());
    assert_ne!(fs::read(&noted).unwrap(), old);
    assert_eq!(fs::read(&reader).unwrap(), old);
    fs::write(state.paths.mods_dir.join("a/1.0.0/added.bin"), "x").unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, E_CHECKSUM);
    fs::remove_file(state.paths.mods_dir.join("a/1.0.0/added.bin")).unwrap();

    // Another package than the pinned one under that version.
    let mut profile = preset(&state);
    profile.pins.get_mut("a").unwrap().sha256 = Some("0".repeat(64));
    state.store.save(&profile).unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, E_CHECKSUM);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_update_that_takes_too_long_leaves_play_with_what_is_installed() {
    struct Slow;
    impl ModSource for Slow {
        fn latest(&self, _: &str) -> Result<Option<RemoteVersion>> {
            Err(CoreError::new(E_SOURCE_TIMEOUT, "too long"))
        }
        fn exact(&self, _: &str, _: &str) -> Result<Option<RemoteVersion>> {
            unreachable!()
        }
        fn fetch(&self, _: &RemoteVersion, _: &Path) -> Result<()> {
            unreachable!()
        }
    }
    let root = temp_root("slow");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    let report = update_preset(Some(&Slow), &mut state, "p").unwrap();
    assert!(report.timed_out && report.offline && report.updated.is_empty());
    assert_eq!(PLAY_UPDATE_DEADLINE, std::time::Duration::from_secs(60));
    assert!(state.launch_plan().is_ok());
    let _ = fs::remove_dir_all(root);
}

/// A server that serves `fake`, has pulled `pulled`, and fails with `code` at the packages in `stuck`.
struct Stuck {
    fake: Fake,
    pulled: Vec<(&'static str, &'static str)>,
    stuck: Vec<&'static str>,
    code: &'static str,
}

impl ModSource for Stuck {
    fn latest(&self, id: &str) -> Result<Option<RemoteVersion>> {
        Ok(self.listing(id)?.0)
    }
    fn listing(&self, id: &str) -> Result<(Option<RemoteVersion>, Vec<String>)> {
        let gone = self.pulled.iter().filter(|(i, _)| *i == id).map(|(_, v)| v.to_string()).collect();
        Ok((self.fake.latest(id)?, gone))
    }
    fn exact(&self, id: &str, version: &str) -> Result<Option<RemoteVersion>> {
        self.fake.exact(id, version)
    }
    fn fetch(&self, v: &RemoteVersion, to: &Path) -> Result<()> {
        if self.stuck.contains(&v.id.as_str()) {
            return Err(CoreError::new(self.code, "stuck"));
        }
        self.fake.fetch(v, to)
    }
}

/// The large update of one mod must not keep the others from theirs, nor a pulled one running.
#[test]
fn a_slow_update_holds_up_neither_a_pull_nor_the_other_updates() {
    let root = temp_root("pull-behind-slow");
    let mut fake = Fake::default();
    let noise: String = (0..5000u32).map(|n| format!("{:x}", n.wrapping_mul(2654435761))).collect();
    for id in ["large", "small", "bad"] {
        fake.publish(&root, id, "1.0.0", "", &[]);
    }
    let mut state = launcher(&root);
    for id in ["large", "small", "bad"] {
        add_with_dependencies(&fake, &mut state, id).unwrap();
    }
    fake.publish(&root, "large", "1.1.0", "", &[("a.txt", &noise)]);
    fake.publish(&root, "small", "1.1.0", "", &[]);
    let server = Stuck { fake, pulled: vec![("bad", "1.0.0")], stuck: vec!["large"], code: E_SOURCE_TIMEOUT };
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.timed_out && report.offline, "{report:?}");
    assert_eq!((&report.updated[..], &report.pulled[..]), (&["small".to_string()][..], &["bad".to_string()][..]));
    assert_eq!(preset(&state).enabled, ["large", "small"]);
    let _ = fs::remove_dir_all(root);
}

/// Sixty mods take more than one hour's downloads: what is there already is not fetched again.
#[test]
fn a_busy_server_costs_only_what_it_did_not_send() {
    let root = temp_root("busy");
    let mut fake = Fake::default();
    fake.publish(&root, "a", "1.0.0", "depends = [\"b\", \"c\"]\n", &[]);
    fake.publish(&root, "b", "1.0.0", "", &[]);
    fake.publish(&root, "c", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    let mut server = Stuck { fake, pulled: Vec::new(), stuck: vec!["c"], code: E_SOURCE_BUSY };
    assert_eq!(add_with_dependencies(&server, &mut state, "a").unwrap_err().code, E_SOURCE_BUSY);
    assert!(preset(&state).enabled.is_empty() && state.library.mods.is_empty());
    server.stuck.clear();
    add_with_dependencies(&server, &mut state, "a").unwrap();
    assert_eq!(*server.fake.fetched.borrow(), ["a 1.0.0", "b 1.0.0", "c 1.0.0"]);
    assert!(!state.paths.mods_dir.join(".kept/a.gtmod").exists());
    let _ = fs::remove_dir_all(root);
}

/// A server that sends `first` bytes of each download and hangs up; with `Range` the rest, and so on.
fn hangs_up(package: Vec<u8>, first: usize) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
            let len = package.len();
            if !text.contains("/download") {
                let body = serde_json::json!({"mod_data": {"id": "a"}, "versions": [
                    {"version": "1.1.0", "sha256": sha256_hex(&package), "size": len}]}).to_string();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                continue;
            }
            let from = text.lines().find_map(|l| l.strip_prefix("range: bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
            log.lock().unwrap().push(format!("{from:?}"));
            let at = from.unwrap_or(0);
            let head = match from {
                Some(_) => format!("206 Partial Content\r\nContent-Range: bytes {at}-{}/{len}", len - 1),
                None => "200 OK".to_string(),
            };
            let _ = write!(stream, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", len - at);
            let _ = stream.write_all(&package[at..len.min(at + first)]);
        }
    });
    (url, seen)
}

#[test]
fn a_download_that_broke_off_goes_on_at_the_next_start() {
    let root = temp_root("resume");
    let mut fake = Fake::default();
    fake.publish(&root, "a", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&fake, &mut state, "a").unwrap();
    let noise: String = (0..5000u32).map(|n| format!("{:x}", n.wrapping_mul(2654435761))).collect();
    let bytes = package(&root, "a", "1.1.0", "", &[("a.txt", &noise)]);
    let third = bytes.len() / 3 + 1;
    let (url, seen) = hangs_up(bytes, third);
    let mut updated = Vec::new();
    for _ in 0..3 {
        let source = HttpSource::new(&url, Job::default()).unwrap();
        updated.push(update_preset(Some(&source), &mut state, "p").unwrap().updated.len());
    }
    assert_eq!(updated, [0, 0, 1]);
    assert_eq!(*seen.lock().unwrap(), ["None".to_string(), format!("Some({third})"), format!("Some({})", 2 * third)]);
    assert_eq!(fs::read_dir(state.paths.mods_dir.join(".kept")).map_or(0, |d| d.count()), 0);
    let _ = fs::remove_dir_all(root);
}

/// Play waits for the server without holding the launcher: the player may change the preset meanwhile.
#[test]
fn nothing_is_updated_when_the_preset_changed_during_the_download() {
    let root = temp_root("changed");
    let mut fake = Fake::default();
    fake.publish(&root, "a", "1.0.0", "", &[]);
    fake.publish(&root, "b", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    for id in ["a", "b"] {
        add_with_dependencies(&fake, &mut state, id).unwrap();
    }
    fake.publish(&root, "a", "1.1.0", "", &[]);
    let server = Stuck { fake, pulled: vec![("b", "1.0.0")], stuck: Vec::new(), code: E_SOURCE_TIMEOUT };
    let found = UpdateCheck::new(&state, "p").unwrap().download(&server).unwrap();
    let mut other = preset(&state);
    other.pins.clear();
    state.store.save(&other).unwrap();
    // Another download at the same time has a folder of its own.
    let second = UpdateCheck::new(&state, "p").unwrap().download(&server).unwrap();
    let report = found.install(&mut state, &[]).unwrap();
    assert!(report.updated.is_empty() && report.failed.is_empty(), "{report:?}");
    assert_eq!(report.pulled, ["b"], "a pull holds whatever else changed");
    assert!(state.library.get("a", Some("1.1.0")).is_none());
    drop(second);
    let left = listing(&state.paths.mods_dir);
    assert!(!left.iter().any(|path| path.starts_with(".download")), "{left:?}");
    // The next start has the download already.
    assert_eq!(update_preset(Some(&server), &mut state, "p").unwrap().updated, ["a"]);
    assert_eq!(server.fake.fetched.borrow().iter().filter(|f| *f == "a 1.1.0").count(), 2);
    let _ = fs::remove_dir_all(root);
}

/// The launcher is free while the server is asked, so the player may have changed something when the answer comes.
#[test]
fn a_mod_is_not_added_to_a_preset_that_changed_during_the_download() {
    let root = temp_root("add-changed");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "", &[]);
    let mut state = launcher(&root);
    let found = || UpdateCheck::new(&state, "p").unwrap().add(&server, "a").unwrap().unwrap();
    let (late, library) = (found(), found());
    another(&mut state, "q");
    state.select_profile("q").unwrap();
    assert_eq!(late.install(&mut state).unwrap_err().code, E_CHANGED);
    state.select_profile("p").unwrap();
    let dir = root.join("local");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.toml"), mod_toml("local", "1.0.0", "")).unwrap();
    state.install_from_dir(&dir).unwrap();
    assert_eq!(library.install(&mut state).unwrap_err().code, E_CHANGED);
    assert!(state.library.get("a", None).is_none() && preset(&state).enabled.is_empty());
    // Both had it downloaded; the last one is kept.
    assert_eq!(ids(&add_with_dependencies(&server, &mut state, "a").unwrap()), ["a"]);
    assert_eq!(server.fetched.borrow().len(), 2);
    let _ = fs::remove_dir_all(root);
}

/// One bad release name must not take the good versions of a mod with it.
#[test]
fn a_version_this_launcher_cannot_take_does_not_hide_the_others() {
    let sha = "0".repeat(64);
    let body = serde_json::json!({"mod_data": {"id": "a", "name": "A mod"}, "versions": [
        {"version": "1.1.0-RC1", "sha256": sha, "size": 1},
        {"version": "1.0.0", "sha256": sha, "size": 1, "areas": ["cars"]}]});
    let (url, _) = serve(move |_| (200, Vec::new(), body.to_string().into_bytes()));
    let latest = HttpSource::new(&url, Job::default()).unwrap().latest("a").unwrap().unwrap();
    assert_eq!(latest.version, "1.0.0");
    assert_eq!((latest.name.as_str(), &latest.areas[..]), ("A mod", &["cars".to_string()][..]));
}

#[test]
fn permissions_approved_one_at_a_time_are_not_approved_together() {
    let root = temp_root("one-at-a-time");
    let mut server = Fake::default();
    server.publish(&root, "a", "1.0.0", "permissions = [\"fs\"]\n", &[]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    state.respond_permission_prompt("a", true).unwrap();
    server.publish(&root, "a", "2.0.0", "permissions = [\"net\"]\n", &[]);
    update_preset(Some(&server), &mut state, "p").unwrap();
    state.respond_permission_prompt("a", true).unwrap();
    assert_eq!(update_preset(Some(&server), &mut state, "p").unwrap().updated, ["a"]);
    server.publish(&root, "a", "3.0.0", "permissions = [\"fs\", \"net\"]\n", &[]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty() && report.held.len() == 1, "{report:?}");
    let _ = fs::remove_dir_all(root);
}

type Reply = (u16, Vec<(&'static str, String)>, Vec<u8>);

/// An HTTP server on 127.0.0.1 that answers with `reply(path)` and records paths.
fn serve(reply: impl Fn(&str) -> Reply + Send + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&request);
            let Some(path) = text.split(' ').nth(1) else { continue };
            log.lock().unwrap().push(path.to_string());
            let (status, headers, body) = reply(path);
            let mut head = format!("HTTP/1.1 {status} X\r\nConnection: close\r\n");
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            // A client that has had enough closes the connection.
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
        }
    });
    (url, seen)
}

/// The two routes of `repo-server` the launcher uses.
fn repository(packages: BTreeMap<(String, String), Vec<u8>>) -> impl Fn(&str) -> Reply {
    move |path| {
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match parts.as_slice() {
            ["mods", id] => {
                let versions: Vec<_> = packages
                    .iter()
                    .filter(|((i, _), _)| i == id)
                    .map(|((_, v), b)| serde_json::json!({"version": v, "sha256": sha256_hex(b), "size": b.len(), "created_at": 0}))
                    .collect();
                if versions.is_empty() {
                    return (404, Vec::new(), Vec::new());
                }
                let body = serde_json::json!({"mod_data": {"id": id}, "versions": versions});
                (200, Vec::new(), body.to_string().into_bytes())
            }
            ["mods", id, version, "download"] => match packages.get(&(id.to_string(), version.to_string())) {
                Some(bytes) => (200, Vec::new(), bytes.clone()),
                None => (404, Vec::new(), Vec::new()),
            },
            _ => (404, Vec::new(), Vec::new()),
        }
    }
}

#[test]
fn only_https_or_loopback_is_accepted() {
    for url in [
        "http://example.org",
        "http://127.0.0.1.example.org",
        "http://127.0.0.1@example.org",
        "http://localhost:1",
        "https://user:secret@example.org",
        "https://example.org/?key=1",
        "ftp://127.0.0.1",
        "file:///etc",
        "example.org",
        "",
    ] {
        let error = HttpSource::new(url, Job::default()).err();
        assert_eq!(error.map(|e| e.code).as_deref(), Some(E_SOURCE_URL), "{url}");
    }
    assert!(HttpSource::new("https://example.org/api/", Job::default()).is_ok());
    assert!(HttpSource::new("http://127.0.0.1:8080", Job::default()).is_ok());
}

#[test]
fn a_redirect_is_never_followed() {
    let (elsewhere, reached) = serve(|_| (200, Vec::new(), b"{}".to_vec()));
    let (url, _) = serve(move |path| (302, vec![("Location", format!("{elsewhere}{path}"))], Vec::new()));
    let source = HttpSource::new(&url, Job::default()).unwrap();
    assert_eq!(source.latest("a").unwrap_err().code, E_SOURCE);
    let v = RemoteVersion { id: "a".into(), version: "1.0.0".into(), sha256: "0".repeat(64), size: 2, ..Default::default() };
    let to = temp_root("redirect").join("a");
    assert_eq!(source.fetch(&v, &to).unwrap_err().code, E_SOURCE);
    assert!(!to.exists());
    assert!(reached.lock().unwrap().is_empty());
}

#[test]
fn a_server_that_sends_too_much_is_cut_off() {
    let root = temp_root("too-much");
    let (url, _) = serve(|path| {
        if path.ends_with("/download") {
            (200, Vec::new(), vec![0; 1 << 20])
        } else if path == "/mods/a" {
            let body = serde_json::json!({"mod_data": {"id": "a"}, "versions": [
                {"version": "1.0.0", "sha256": "0".repeat(64), "size": 10}]});
            (200, Vec::new(), body.to_string().into_bytes())
        } else {
            // A well-formed answer, only far too long.
            let mut body = br#"{"versions":[]}"#.to_vec();
            body.resize(4 << 20, b' ');
            (200, Vec::new(), body)
        }
    });
    let source = HttpSource::new(&url, Job::default()).unwrap();
    assert_eq!(source.latest("big").unwrap_err().code, E_SOURCE);
    let v = source.latest("a").unwrap().unwrap();
    let to = root.join("a.part");
    assert_eq!(source.fetch(&v, &to).unwrap_err().code, E_SOURCE);
    assert!(fs::metadata(&to).map_or(0, |m| m.len()) <= 10);
    let mut state = launcher(&root);
    assert_eq!(add_with_dependencies(&source, &mut state, "a").unwrap_err().code, E_SOURCE);
    assert!(listing(&state.paths.mods_dir).is_empty());
    // Cancelled by the player.
    let job = Job::default();
    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let source = HttpSource::new(&url, job).unwrap();
    assert_eq!(add_with_dependencies(&source, &mut state, "a").unwrap_err().code, "E_CANCELLED");
    let _ = fs::remove_dir_all(root);
}

fn gtlauncher(root: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_gtlauncher"))
        .arg("--state-dir")
        .arg(root.join("state"))
        .arg("--data-root")
        .arg(root.join("data"))
        .arg("--standard-memstick")
        .arg(root.join("memstick"))
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: std::process::Output) -> String {
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[cfg(unix)] // the game is `/bin/true`
fn the_command_line_adds_shares_applies_and_updates_before_play() {
    let root = temp_root("cli");
    let play = |root: &Path, args: &[&str]| {
        let args = [args, &["--executable", "/bin/true", "--profile", "q", "--launch"]].concat();
        assert!(ok(gtlauncher(root, &args)).contains("\"closed\""));
    };
    let mut packages = BTreeMap::new();
    packages.insert(("a".into(), "1.0.0".into()), package(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[]));
    packages.insert(("b".into(), "1.0.0".into()), package(&root, "b", "1.0.0", "", &[]));
    let (url, _) = serve(repository(packages.clone()));
    let one = root.join("one");
    let two = root.join("two");

    ok(gtlauncher(&one, &["--server", &url, "--create-preset", "p", "--profile", "p", "--add-mod", "a"]));
    let code = ok(gtlauncher(&one, &["--profile", "p", "--share"]));
    ok(gtlauncher(&two, &["--server", &url, "--create-preset", "q", "--profile", "q", "--apply", code.trim()]));
    let profile = fs::read_to_string(two.join("state/profiles/q/profile.json")).unwrap();
    assert!(profile.contains("\"a\"") && profile.contains("\"b\""), "{profile}");

    // A newer "b" is published: Play takes it first.
    packages.insert(("b".into(), "2.0.0".into()), package(&root, "b", "2.0.0", "", &[]));
    let (url, _) = serve(repository(packages));
    play(&two, &["--server", &url]);
    let pinned = fs::read_to_string(two.join("state/profiles/q/profile.json")).unwrap();
    assert!(pinned.contains("2.0.0"), "{pinned}");
    let report = ok(gtlauncher(&one, &["--server", &url, "--profile", "p", "--update"]));
    assert!(report.contains("\"updated\""), "{report}");
    // Without a server, or with a dead one, Play goes on with what is installed.
    play(&two, &["--server", ""]);
    play(&two, &["--server", "http://127.0.0.1:1"]);
    assert!(!gtlauncher(&two, &["--profile", "q", "--add-mod", "a"]).status.success(), "needs --server");
    let _ = fs::remove_dir_all(root);
}

/// A compiled script that names these symbols, as its symbol table does.
fn calls(names: &[&str]) -> String {
    let text: String = names.iter().map(|n| format!("{}{n}", char::from(n.len() as u8))).collect::<String>();
    format!("ADCH012\0{}{text}", char::from(names.len() as u8))
}

#[test]
fn what_a_mod_changes_is_known_before_it_is_installed_and_an_update_that_does_more_waits() {
    let root = temp_root("areas");
    let mut server = Fake::default();
    let adc = "build/adc/scripts/main.adc";
    let reads = calls(&["gtts:career::credits"]);
    server.publish(&root, "a", "1.0.0", "depends = [\"b\"]\n", &[(adc, &reads)]);
    server.publish(&root, "b", "1.0.0", "", &[(adc, &calls(&["gtts:physics::setPhysics"]))]);
    let mut state = launcher(&root);

    let coming = UpdateCheck::new(&state, "p").unwrap().plan_add(&server, "a").unwrap();
    let told: Vec<(&str, &[String])> = coming.iter().map(|c| (c.id.as_str(), &c.areas[..])).collect();
    assert_eq!(told, [("b", &["physics".to_string()][..]), ("a", &[][..])]);
    assert!(preset(&state).enabled.is_empty() && state.library.mods.is_empty(), "nothing is installed by asking");
    add_with_dependencies(&server, &mut state, "a").unwrap();
    assert_eq!(server.fetched.borrow().len(), 2, "what was fetched to tell is not fetched again");

    server.publish(&root, "a", "1.1.0", "depends = [\"b\"]\n", &[(adc, &calls(&["gtts:career::addCredits"]))]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert!(report.updated.is_empty() && report.failed.is_empty());
    assert_eq!((report.widened[0].id.as_str(), report.widened[0].version.as_str()), ("a", "1.1.0"));
    assert_eq!(report.widened[0].areas, ["career"]);
    assert_eq!(pins(&state), [pin("a", "1.0.0"), pin("b", "1.0.0")]);
    // A yes for another version is none for this one.
    let other = [("a".to_string(), "9.0.0".to_string())];
    assert!(update_preset_accepting(Some(&server), &mut state, "p", &other).unwrap().updated.is_empty());
    let yes = [("a".to_string(), "1.1.0".to_string())];
    assert_eq!(update_preset_accepting(Some(&server), &mut state, "p", &yes).unwrap().updated, ["a"]);
    assert_eq!(server.fetched.borrow().len(), 3);

    // One that does no more goes straight in.
    server.publish(&root, "a", "1.2.0", "depends = [\"b\"]\n", &[(adc, &calls(&["gtts:career::setCredits"]))]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!((report.updated, report.widened.len()), (vec!["a".to_string()], 0));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_update_that_waits_for_a_yes_is_not_fetched_and_checked_again_at_every_play() {
    let root = temp_root("waits");
    let mut server = Fake::default();
    let adc = "build/adc/scripts/main.adc";
    server.publish(&root, "a", "1.0.0", "", &[(adc, &calls(&["gtts:career::credits"]))]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();
    server.publish(&root, "a", "1.1.0", "", &[(adc, &calls(&["gtts:career::addCredits"]))]);
    let play = |server: &Fake, state: &mut LauncherState| {
        let found = UpdateCheck::new(state, "p").unwrap().download_for_play(server).unwrap();
        found.install(state, &[]).unwrap()
    };
    let asked = |report: &launcher::update::UpdateReport| {
        report.widened.iter().map(|w| (w.version.clone(), w.areas.clone())).collect::<Vec<_>>()
    };
    let first = play(&server, &mut state);
    assert_eq!(asked(&first), [("1.1.0".to_string(), vec!["career".to_string()])]);
    let fetched = server.fetched.borrow().len();
    // With the download gone, only one who looks at it again would fetch it.
    fs::remove_file(paths(&root).mods_dir.join(".kept/a.gtmod")).unwrap();
    assert_eq!(asked(&play(&server, &mut state)), asked(&first), "it is still asked about");
    assert_eq!(server.fetched.borrow().len(), fetched);
    // Another version is looked at, and the yes takes it.
    server.publish(&root, "a", "1.2.0", "", &[(adc, &calls(&["gtts:career::setCredits"]))]);
    assert_eq!(asked(&play(&server, &mut state))[0].0, "1.2.0");
    assert_eq!(server.fetched.borrow().len(), fetched + 1);
    let yes = [("a".to_string(), "1.2.0".to_string())];
    assert_eq!(update_preset_accepting(Some(&server), &mut state, "p", &yes).unwrap().updated, ["a"]);
    assert_eq!(pins(&state), [pin("a", "1.2.0")]);
    assert!(!paths(&root).mods_dir.join(".kept/a.waits").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_same_package_installed_under_0_2_0_raises_no_question_after_the_detection_changed() {
    let root = temp_root("areas-old");
    let mut server = Fake::default();
    let adc = "build/adc/scripts/main.adc";
    let script = calls(&["gtts:gameplay::launchDriftTrial", "physics", "playerSetup", "carId"]);
    server.publish(&root, "a", "0.2.0", "", &[(adc, &script)]);
    let mut state = launcher(&root);
    add_with_dependencies(&server, &mut state, "a").unwrap();

    server.publish(&root, "a", "0.3.0", "", &[(adc, &script)]);
    let report = update_preset(Some(&server), &mut state, "p").unwrap();
    assert_eq!(report.updated, ["a"]);
    assert!(report.widened.is_empty(), "an unchanged package must not be asked about: {:?}", report.widened);
    let _ = fs::remove_dir_all(root);
}
