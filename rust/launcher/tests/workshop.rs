//! The Workshop against a stand-in mod server on this computer: sign in, publish, wait for
//! review, search, one mod's page, install with what it needs, update, and lose a pulled version.
//! The stand-in answers as `repo-server` does; only 127.0.0.1 is ever contacted.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gtcore::job::Job;
use gtcore::{GAME_ID, Manifest, sha256_hex};
use workshop_client::publish::{mine, publish, sign_in};
use workshop_client::source::{HttpSource, ModSource};
use launcher::state::{LauncherPaths, LauncherState};
use launcher::update::{add_with_dependencies, update_preset};
use serde_json::{Value, json};

const ICON: &[u8] = b"\x89PNG\r\n\x1a\nthe picture";

struct Version {
    manifest: Manifest,
    bytes: Vec<u8>,
    icon: bool,
    approved: bool,
    pulled: bool,
}

type Store = Arc<Mutex<Vec<Version>>>;
/// The PKCE challenge of the last sign-in the browser was sent to.
static CHALLENGE: Mutex<String> = Mutex::new(String::new());

fn version_json(v: &Version) -> Value {
    json!({
        "version": v.manifest.version,
        "sha256": sha256_hex(&v.bytes),
        "size": v.bytes.len(),
        "review_state": if v.approved { "approved" } else { "pending" },
        "review_reason": null,
        "pulled": v.pulled,
    })
}

/// A mod's detail, of the versions `shown`; `None` when there is none.
fn detail(store: &[Version], id: &str, shown: impl Fn(&Version) -> bool) -> Option<Value> {
    let versions: Vec<&Version> = store.iter().filter(|v| v.manifest.id == id && shown(v)).collect();
    let newest = versions.iter().rev().find(|v| !v.pulled).or(versions.last())?;
    let m = &newest.manifest;
    let mut detail = json!({
        "mod_data": {
            "id": m.id, "name": m.name, "author": m.author,
            "summary": m.description.clone().unwrap_or_default(),
            "latest_version": m.version, "permissions": m.permissions,
        },
        "versions": versions.iter().map(|v| version_json(v)).collect::<Vec<_>>(),
    });
    // Of a mod without any this server says nothing, as one from before the list.
    if !m.depends.is_empty() {
        detail["needs"] = m.depends.iter().map(|id| json!({ "id": id, "name": "The library", "author": "kaz" })).collect();
    }
    Some(detail)
}

fn answer(store: &Store, method: &str, target: &str, token: &str, body: Vec<u8>, root: &Path) -> (u16, Vec<u8>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let value = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).map(|p| p.1);
    let mut store = store.lock().unwrap();
    let json = |status: u16, body: Value| (status, serde_json::to_vec(&body).unwrap());
    let none = || json(404, json!({ "error": { "message": "not found" } }));
    let signed = token == "Bearer the-token";
    match (method, parts.as_slice()) {
        ("POST", ["auth", "exchange"]) => {
            let sent: Value = serde_json::from_slice(&body).unwrap();
            let verifier = sent["code_verifier"].as_str().unwrap_or_default();
            assert_eq!(sha256_hex(verifier.as_bytes()), *CHALLENGE.lock().unwrap());
            json(200, json!({ "token": "the-token", "user": { "login": "kaz" } }))
        }
        ("GET", ["mods"]) => {
            let q = value("q").unwrap_or_default();
            let mut ids: Vec<&str> = store.iter().filter(|v| v.approved && !v.pulled).map(|v| v.manifest.id.as_str()).collect();
            ids.sort();
            ids.dedup();
            let mods: Vec<Value> = ids
                .into_iter()
                .filter(|id| id.contains(q))
                .map(|id| detail(&store, id, |v| v.approved).unwrap()["mod_data"].clone())
                .collect();
            json(200, json!({ "total": mods.len(), "mods": mods, "page": 1, "per_page": 20 }))
        }
        ("GET", ["me", "mods"]) if signed => {
            let mut ids: Vec<&str> = store.iter().map(|v| v.manifest.id.as_str()).collect();
            ids.dedup();
            let mods: Vec<Value> = ids.into_iter().filter_map(|id| detail(&store, id, |_| true)).collect();
            json(200, json!({ "mods": mods }))
        }
        ("GET", ["mods", id]) => detail(&store, id, |v| v.approved).map_or_else(none, |d| json(200, d)),
        ("GET", ["mods", id, version, what]) => {
            let found = store.iter().find(|v| v.manifest.id == *id && v.manifest.version == *version);
            match (found.filter(|v| v.approved && !v.pulled), *what) {
                (Some(v), "download") => (200, v.bytes.clone()),
                (Some(v), "icon") if v.icon => (200, ICON.to_vec()),
                _ => none(),
            }
        }
        ("POST", ["mods"] | ["mods", _, "versions"]) if signed => {
            let package = root.join("received.gtmod");
            let unpacked = root.join("received");
            let _ = fs::remove_dir_all(&unpacked);
            fs::write(&package, &body).unwrap();
            gtcore::package::unpack_file(&package, &unpacked).unwrap();
            let manifest = Manifest::load(&unpacked).unwrap();
            let known = store.iter().any(|v| v.manifest.id == manifest.id);
            if known && parts.len() == 1 {
                return json(409, json!({ "error": { "code": "mod_exists", "message": "the mod exists" } }));
            }
            // A new version of an approved mod goes live at once.
            let approved = store.iter().any(|v| v.manifest.id == manifest.id && v.approved);
            let icon = unpacked.join("icon.png").is_file();
            store.push(Version { manifest, bytes: body, icon, approved, pulled: false });
            json(201, version_json(store.last().unwrap()))
        }
        _ => none(),
    }
}

fn serve(stream: TcpStream, store: &Store, root: &Path) {
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut words = line.split_whitespace();
    let (method, target) = (words.next().unwrap().to_string(), words.next().unwrap().to_string());
    let (mut length, mut token, mut part) = (0, String::new(), [None, None]);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let Some((name, value)) = header.trim().split_once(':') else { break };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap();
        } else if name.eq_ignore_ascii_case("authorization") {
            token = value.trim().to_string();
        } else if name.eq_ignore_ascii_case("x-upload-offset") {
            part[0] = value.trim().parse::<usize>().ok();
        } else if name.eq_ignore_ascii_case("x-upload-total") {
            part[1] = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut waiting = None;
    if let [Some(offset), Some(total)] = part {
        assert!(body.len() <= 64 << 20, "a part of {} bytes", body.len());
        let kept = root.join("parts");
        let mut whole = if offset == 0 { Vec::new() } else { fs::read(&kept).unwrap() };
        assert_eq!(whole.len(), offset);
        whole.extend_from_slice(&body);
        if whole.len() < total {
            fs::write(&kept, &whole).unwrap();
            waiting = Some((202, serde_json::to_vec(&json!({ "received": whole.len() })).unwrap()));
        }
        body = whole;
    }
    let (status, body) = waiting.unwrap_or_else(|| answer(store, &method, &target, &token, body, root));
    let mut stream = &stream;
    write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    stream.write_all(&body).unwrap();
}

fn start(root: &Path) -> (String, Store) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let store = Store::default();
    let (shared, root) = (store.clone(), root.to_path_buf());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            serve(stream.unwrap(), &shared, &root);
        }
    });
    (url, store)
}

/// What the player's browser does once GitHub is done: comes back to the launcher's port.
fn browser(address: &str, state: Option<&str>) {
    let query = address.split_once('?').unwrap().1;
    let value = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).unwrap().1;
    *CHALLENGE.lock().unwrap() = value("code_challenge").to_string();
    let back = value("redirect_uri").replace("%3A", ":").replace("%2F", "/");
    let (host, path) = back.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    let state = state.unwrap_or_else(|| value("state"));
    write!(stream, "GET /{path}?code=the-code&state={state} HTTP/1.1\r\n\r\n").unwrap();
    let _ = stream.read_to_string(&mut String::new());
}

fn make_mod(root: &Path, id: &str, version: &str, extra: &str, icon: bool) -> PathBuf {
    let dir = root.join(format!("src/{id}-{version}"));
    fs::create_dir_all(dir.join("build/adc")).unwrap();
    let toml = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\nauthor = \"kaz\"\ngame = \"{GAME_ID}\"\napi = \"^1\"\n{extra}"
    );
    fs::write(dir.join("mod.toml"), toml).unwrap();
    if icon {
        fs::write(dir.join("icon.png"), ICON).unwrap();
    }
    dir
}

#[test]
fn publish_review_browse_install_update_and_pull() {
    let root = std::env::temp_dir().join(format!("gt-beyond-workshop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let (server, store) = start(&root);

    // Another program's request to our port, without the right state, signs nobody in.
    let cancel = Job::default();
    let stop = cancel.cancel.clone();
    let mut visit = None;
    let refused = sign_in(&server, &cancel, |address| {
        let (address, stop) = (address.to_string(), stop.clone());
        // The browser is answered once the launcher waits; the player then gives up.
        visit = Some(std::thread::spawn(move || {
            browser(&address, Some("guessed"));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }));
        Ok(())
    });
    assert_eq!(refused.err().map(|e| e.code), Some(gtcore::job::E_CANCELLED.to_string()));
    visit.unwrap().join().unwrap();

    let mut visit = None;
    let signed = sign_in(&server, &Job::default(), |address| {
        let address = address.to_string();
        visit = Some(std::thread::spawn(move || browser(&address, None)));
        Ok(())
    })
    .unwrap();
    visit.unwrap().join().unwrap();
    assert_eq!(signed.login, "kaz");

    let send = |id: &str, version: &str, extra: &str, icon: bool| {
        publish(&server, &signed, &make_mod(&root, id, version, extra, icon), &Job::default())
    };
    let source = HttpSource::new(&server, Job::default()).unwrap();
    assert_eq!(send("library", "1.0.0", "", false).unwrap().review_state, "pending");
    let about = "description = \"A cup with a picture.\"\ndepends = [\"library\"]\n";
    send("cup", "1.0.0", about, true).unwrap();
    // Nobody sees it before the review; its author does.
    assert_eq!(source.search("", 1).unwrap().total, 0);
    assert!(source.detail("cup").unwrap().is_none());
    let waiting = mine(&server, &signed, &Job::default()).unwrap();
    assert_eq!(waiting.iter().map(|s| (s.id.as_str(), s.review_state.as_str())).collect::<Vec<_>>(), [
        ("library", "pending"),
        ("cup", "pending")
    ]);
    for v in store.lock().unwrap().iter_mut() {
        v.approved = true;
    }

    assert_eq!(source.search("cup", 1).unwrap().mods[0].id, "cup");
    assert_eq!(source.detail("cup").unwrap().unwrap().summary, "A cup with a picture.");
    let needs = |id: &str| source.detail(id).unwrap().unwrap().needs.map(|all| all.into_iter().map(|one| (one.id, one.name, one.author)).collect::<Vec<_>>());
    assert_eq!(needs("cup"), Some(vec![("library".into(), Some("The library".into()), Some("kaz".into()))]));
    assert_eq!(needs("library"), None);
    assert_eq!(source.icon("cup", "1.0.0").unwrap().as_deref(), Some(ICON));
    assert_eq!(source.icon("library", "1.0.0").unwrap(), None);

    let state_dir = root.join("state");
    let paths = LauncherPaths {
        mods_dir: state_dir.join("mods"),
        data_root: root.join("data"),
        standard_memstick: root.join("memstick"),
        executable: None,
        game_exe: None,
        state_dir,
    };
    let mut state = LauncherState::open(paths, None).unwrap();
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    let added = add_with_dependencies(&source, &mut state, "cup").unwrap();
    assert_eq!(added.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["library", "cup"]);

    // More than one request may carry goes in parts, to the versions of a mod that is there.
    for (version, parts) in [("2.0.0", "large"), ("2.1.0", "large")] {
        let dir = make_mod(&root, parts, version, "", false);
        let mut seed = 1u64;
        for name in ["a.bin", "b.bin"] {
            // Noise, so that the package stays as large.
            let noise: Vec<u8> = (0..33 << 17)
                .flat_map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed.to_le_bytes()
                })
                .collect();
            fs::write(dir.join(name), noise).unwrap();
        }
        publish(&server, &signed, &dir, &Job::default()).unwrap();
        let store = store.lock().unwrap();
        let sent = store.iter().find(|v| v.manifest.id == parts && v.manifest.version == version).unwrap();
        assert!(sent.bytes.len() > 64 << 20, "{}", sent.bytes.len());
    }

    // The same publisher sends a newer version; the preset gets it.
    assert_eq!(send("cup", "1.1.0", about, true).unwrap().review_state, "approved");
    let report = update_preset(Some(&source), &mut state, "p").unwrap();
    assert_eq!((report.updated, report.pulled), (vec!["cup".to_string()], Vec::new()));

    // The server takes 1.1.0 back: it is not offered again and the preset loses it.
    store.lock().unwrap().iter_mut().find(|v| v.manifest.version == "1.1.0").unwrap().pulled = true;
    assert_eq!(source.latest("cup").unwrap().unwrap().version, "1.0.0");
    assert!(source.exact("cup", "1.1.0").unwrap().is_none());
    let report = update_preset(Some(&source), &mut state, "p").unwrap();
    assert_eq!(report.pulled, ["cup"]);
    assert_eq!(state.active_profile_config().unwrap().enabled, ["library"]);

    // A mod whose dependency is pulled goes with it.
    add_with_dependencies(&source, &mut state, "cup").unwrap();
    store.lock().unwrap().iter_mut().find(|v| v.manifest.id == "library").unwrap().pulled = true;
    let report = update_preset(Some(&source), &mut state, "p").unwrap();
    assert_eq!(report.pulled, ["library", "cup"]);
    assert!(state.active_profile_config().unwrap().enabled.is_empty());
    // The installed copy of a pulled version is not switched back on as a dependency.
    let refused = add_with_dependencies(&source, &mut state, "cup").unwrap_err();
    assert_eq!(refused.code, gtcore::E_DEP_MISSING);
    assert!(state.active_profile_config().unwrap().enabled.is_empty());

    fs::remove_dir_all(root).unwrap();
}
