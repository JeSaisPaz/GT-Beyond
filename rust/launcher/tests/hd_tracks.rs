//! The HD tracks download, its checks, joining and removal; and the intro film file.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use gtcore::job::Job;
use launcher::hd_tracks::{self, E_HD_CHECKSUM, E_HD_DOWNLOAD, E_HD_OFFLINE, E_HD_TOO_LARGE, E_HD_URL, PACK, Pin, State};
use launcher::intro::{self, E_INTRO_FILE, Intro};

fn data(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hd_tracks").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone)]
enum Mode {
    Normal,
    /// Answers 200 with only this many bytes of the body (a clean cut).
    Truncate(usize),
    /// Ignores Range and sends the whole body with 200.
    IgnoreRange,
    /// Sends another file of the same length.
    Wrong(Vec<u8>),
    /// Sends more than pinned.
    Oversize(Vec<u8>),
    /// Sends a 302 to this address, as GitHub does to its file hosts.
    Redirect(String),
}

fn serve(body: Vec<u8>, mode: Mode) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/hd-tracks.zip", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            let mut head = [0u8; 4];
            while request.len() < 16 * 1024 {
                match stream.read(&mut byte) {
                    Ok(1) => {
                        request.push(byte[0]);
                        head.rotate_left(1);
                        head[3] = byte[0];
                        if &head == b"\r\n\r\n" {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            let text = String::from_utf8_lossy(&request).to_string();
            log.lock().unwrap().push(text.clone());
            let lower = text.to_ascii_lowercase();
            let from = lower
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
            let (status, headers, out): (&str, String, Vec<u8>) = match (&mode, from) {
                (Mode::Wrong(other), _) => ("200 OK".into(), String::new(), other.clone()),
                (Mode::Oversize(big), _) => ("200 OK".into(), String::new(), big.clone()),
                (Mode::IgnoreRange, _) => ("200 OK".into(), String::new(), body.clone()),
                (Mode::Redirect(to), _) => ("302 Found", format!("Location: {to}\r\n"), Vec::new()),
                (_, Some(at)) if at < body.len() => (
                    "206 Partial Content",
                    format!("Content-Range: bytes {at}-{}/{}\r\n", body.len() - 1, body.len()),
                    body[at..].to_vec(),
                ),
                (Mode::Truncate(n), _) => ("200 OK".into(), String::new(), body[..(*n).min(body.len())].to_vec()),
                _ => ("200 OK".into(), String::new(), body.clone()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                out.len()
            );
            let _ = stream.write_all(&out);
        }
    });
    (url, seen)
}

fn some_bytes(len: usize, salt: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(salt)).collect()
}

#[test]
fn it_goes_on_where_it_stopped() {
    let dir = data("resume");
    let body = some_bytes(4000, 3);
    let digest = gtcore::sha256_hex(&body);
    let (url, seen) = serve(body.clone(), Mode::Truncate(1500));
    let pin = Pin { number: PACK.number, url: &url, bytes: body.len() as u64, sha256: &digest, room: 0 };
    let job = Job::default();
    let stopped = hd_tracks::download(&pin, &dir, &job);
    assert_eq!(stopped.as_ref().unwrap_err().code, E_HD_OFFLINE);
    assert_eq!(hd_tracks::state(&dir), State::Partly { bytes: 1500 });
    let got = hd_tracks::download(&pin, &dir, &job).unwrap();
    assert_eq!(fs::read(&got).unwrap(), body);
    assert_eq!(hd_tracks::state(&dir), State::Downloaded);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].to_ascii_lowercase().contains("range:"));
    assert!(seen[1].to_ascii_lowercase().contains("range: bytes=1500-"), "{}", seen[1]);

    // A server that answers 200 to Range starts the file anew.
    let dir = data("restart");
    let (url, seen) = serve(body.clone(), Mode::IgnoreRange);
    let pin = Pin { url: &url, ..pin };
    let folder = dir.join(hd_tracks::FOLDER);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("download-{}.zip.part", PACK.number)), vec![0xAA; 300]).unwrap();
    let got = hd_tracks::download(&pin, &dir, &job).unwrap();
    assert_eq!(fs::read(&got).unwrap(), body);
    assert!(seen.lock().unwrap()[0].to_ascii_lowercase().contains("range: bytes=300-"));
}

#[test]
fn a_redirect_to_a_file_host_goes_on_with_the_range() {
    let dir = data("redirect");
    let body = some_bytes(4000, 7);
    let digest = gtcore::sha256_hex(&body);
    let (real, real_seen) = serve(body.clone(), Mode::Normal);
    let (front, _) = serve(body.clone(), Mode::Redirect(real.clone()));
    let folder = dir.join(hd_tracks::FOLDER);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("download-{}.zip.part", PACK.number)), &body[..300]).unwrap();
    let pin = Pin { number: PACK.number, url: &front, bytes: body.len() as u64, sha256: &digest, room: 0 };
    let got = hd_tracks::download(&pin, &dir, &Job::default()).unwrap();
    assert_eq!(fs::read(&got).unwrap(), body);
    assert_eq!(hd_tracks::state(&dir), State::Downloaded);
    let seen = real_seen.lock().unwrap();
    assert!(seen[0].to_ascii_lowercase().contains("range: bytes=300-"), "{}", seen[0]);
}

#[test]
fn a_redirect_somewhere_else_is_refused() {
    let dir = data("redirect-elsewhere");
    let body = some_bytes(900, 8);
    let digest = gtcore::sha256_hex(&body);
    let (front, _) = serve(body.clone(), Mode::Redirect("https://elsewhere.example/hd-tracks-1.zip".into()));
    let pin = Pin { number: PACK.number, url: &front, bytes: body.len() as u64, sha256: &digest, room: 0 };
    let error = hd_tracks::download(&pin, &dir, &Job::default()).unwrap_err();
    assert_eq!(error.code, E_HD_DOWNLOAD);
    let folder = dir.join(hd_tracks::FOLDER);
    assert!(!folder.join(format!("download-{}.zip.part", PACK.number)).exists());
    assert_eq!(hd_tracks::state(&dir), State::None);
}

#[test]
fn another_file_is_refused_and_deleted() {
    let dir = data("changed");
    let body = some_bytes(900, 1);
    let wrong = some_bytes(900, 9);
    let digest = gtcore::sha256_hex(&body);
    let (url, _) = serve(body.clone(), Mode::Wrong(wrong));
    let pin = Pin { number: PACK.number, url: &url, bytes: body.len() as u64, sha256: &digest, room: 0 };
    let error = hd_tracks::download(&pin, &dir, &Job::default()).unwrap_err();
    assert_eq!(error.code, E_HD_CHECKSUM);
    let folder = dir.join(hd_tracks::FOLDER);
    assert!(!folder.join(format!("download-{}.zip", PACK.number)).exists());
    assert!(!folder.join(format!("download-{}.zip.part", PACK.number)).exists());
    assert_eq!(hd_tracks::state(&dir), State::None);
}

#[test]
fn more_bytes_than_pinned_are_refused() {
    let dir = data("large");
    let body = some_bytes(500, 2);
    let digest = gtcore::sha256_hex(&body);
    let (url, _) = serve(some_bytes(500, 2), Mode::Oversize(some_bytes(1500, 4)));
    let pin = Pin { number: PACK.number, url: &url, bytes: body.len() as u64, sha256: &digest, room: 0 };
    let error = hd_tracks::download(&pin, &dir, &Job::default()).unwrap_err();
    assert_eq!(error.code, E_HD_TOO_LARGE);
    let folder = dir.join(hd_tracks::FOLDER);
    assert!(!folder.join(format!("download-{}.zip.part", PACK.number)).exists());
    assert_eq!(hd_tracks::state(&dir), State::None);
}

#[test]
fn no_room_is_said_before_the_first_byte() {
    let dir = data("room");
    let body = some_bytes(100, 5);
    let digest = gtcore::sha256_hex(&body);
    let (url, seen) = serve(body.clone(), Mode::Normal);
    let pin = Pin { number: PACK.number, url: &url, bytes: body.len() as u64, sha256: &digest, room: u64::MAX };
    let error = hd_tracks::download(&pin, &dir, &Job::default()).unwrap_err();
    assert_eq!(error.code, launcher::setup::E_NO_ROOM);
    assert!(seen.lock().unwrap().is_empty(), "no request may be made without room");
    let folder = dir.join(hd_tracks::FOLDER);
    assert!(!folder.join(format!("download-{}.zip.part", PACK.number)).exists());
}

#[test]
fn https_only() {
    let dir = data("https");
    let digest = gtcore::sha256_hex(b"x");
    for url in [
        "http://example.org/hd-tracks-1.zip",
        "ftp://example.org/hd-tracks-1.zip",
        "https://user:secret@example.org/hd-tracks-1.zip",
    ] {
        let pin = Pin { number: PACK.number, url, bytes: 1, sha256: &digest, room: 0 };
        assert_eq!(hd_tracks::download(&pin, &dir, &Job::default()).unwrap_err().code, E_HD_URL, "{url}");
    }
}

#[test]
fn remove_touches_only_its_own_folder() {
    let dir = data("remove");
    let folder = dir.join(hd_tracks::FOLDER);
    fs::create_dir_all(folder.join("t")).unwrap();
    fs::write(folder.join("t/abc.gtt"), b"GTHT").unwrap();
    fs::write(folder.join("download-1.zip"), b"zip").unwrap();
    fs::write(folder.join(".ready"), "1\n").unwrap();
    let outside = dir.join("keep");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("save.bin"), b"save").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, folder.join("link-dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("save.bin"), folder.join("link-file")).unwrap();
    }
    hd_tracks::remove(&dir).unwrap();
    assert!(!folder.exists());
    assert!(outside.join("save.bin").is_file(), "a link inside is not followed");
    // Removing again is not an error.
    hd_tracks::remove(&dir).unwrap();
}

#[test]
fn no_is_remembered() {
    let dir = data("refuse");
    assert_eq!(hd_tracks::state(&dir), State::None);
    hd_tracks::refuse(&dir).unwrap();
    assert_eq!(hd_tracks::state(&dir), State::Refused);
    assert_eq!(hd_tracks::state(&dir), State::Refused, "remembered on the disk");
    hd_tracks::remove(&dir).unwrap();
    assert_eq!(hd_tracks::state(&dir), State::None);

    // A download taken clears the refusal.
    hd_tracks::refuse(&dir).unwrap();
    let body = some_bytes(64, 6);
    let digest = gtcore::sha256_hex(&body);
    let (url, _) = serve(body.clone(), Mode::Normal);
    let pin = Pin { number: PACK.number, url: &url, bytes: body.len() as u64, sha256: &digest, room: 0 };
    hd_tracks::download(&pin, &dir, &Job::default()).unwrap();
    assert_eq!(hd_tracks::state(&dir), State::Downloaded);
}

/// A fake `gt-build tracks` in sh (protocol 1).
#[cfg(unix)]
fn fake_builder(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("gt-fake-tracks");
    fs::write(
        &path,
        r#"#!/bin/sh
sub="$1"; shift
disc=""; out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --disc) disc="$2"; shift 2;;
    --out) out="$2"; shift 2;;
    *) shift;;
  esac
done
echo '{"type":"hello","protocol":1,"builder":"gt-fake-tracks","version":"1.0.0","launch_contract":1}'
if [ -f "$disc/fake.txt" ] && grep -q tracks-error "$disc/fake.txt"; then
  echo '{"type":"error","code":"E_TRACK_INPUT","message":"pack is broken"}'
  exit 1
fi
echo '{"type":"phase","id":"join"}'
echo '{"type":"progress","fraction":1.0,"done":1,"total":1}'
mkdir -p "$out/t"
printf 'GTHT' > "$out/t/0123456789abcdef0123456789abcdef.gtt"
printf '1\t1\nkey\tabc\tfile\n' > "$out/index.tsv"
echo '{"type":"done","manifest":"index.tsv"}'
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn the_old_one_stays_until_the_new_is_ready() {
    let dir = data("newer");
    let folder = dir.join(hd_tracks::FOLDER);
    fs::create_dir_all(&folder).unwrap();
    // An older pack (0) is in use; the pin is pack 1.
    fs::write(folder.join(".ready"), "0\n").unwrap();
    fs::write(folder.join("index.tsv"), "1\t0\nold\t0123\tfile\n").unwrap();
    assert_eq!(hd_tracks::state(&dir), State::Newer { number: PACK.number });
    let download = folder.join(format!("download-{}.zip", PACK.number));
    fs::write(&download, b"the new download").unwrap();
    let program = fake_builder(&dir);
    // A failed join leaves the old results and the download as they were.
    fs::create_dir_all(dir.join("disc")).unwrap();
    fs::write(dir.join("disc/fake.txt"), "tracks-error").unwrap();
    let failed = hd_tracks::join_with(&program, &dir, &Job::default(), &mut |_| {});
    assert_eq!(failed.unwrap_err().code, "E_TRACK_INPUT");
    assert_eq!(hd_tracks::state(&dir), State::Newer { number: PACK.number });
    assert!(download.is_file());
    // The good join replaces them, writes the new number and deletes the download.
    fs::remove_file(dir.join("disc/fake.txt")).unwrap();
    hd_tracks::join_with(&program, &dir, &Job::default(), &mut |_| {}).unwrap();
    assert_eq!(hd_tracks::state(&dir), State::Ready { number: PACK.number });
    assert!(!download.exists(), "the download is deleted after joining");
}

fn mp4_box(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 92];
    bytes[0..4].copy_from_slice(&92u32.to_be_bytes());
    bytes[4..8].copy_from_slice(b"tkhd");
    bytes[84..88].copy_from_slice(&(width << 16).to_be_bytes());
    bytes[88..92].copy_from_slice(&(height << 16).to_be_bytes());
    bytes
}

#[test]
fn intro_film_must_be_a_1080p_mp4_or_mkv() {
    let dir = data("intro");
    let good = dir.join("film.mp4");
    fs::write(&good, mp4_box(1920, 1080)).unwrap();
    let small = dir.join("small.mp4");
    fs::write(&small, mp4_box(1280, 720)).unwrap();
    let mkv = dir.join("film.mkv");
    fs::write(&mkv, [0xB0, 0x82, 0x07, 0x80, 0xBA, 0x82, 0x04, 0x38]).unwrap();
    let other = dir.join("film.avi");
    fs::write(&other, b"x").unwrap();

    assert!(intro::check_file(&good).is_ok());
    // A file with no readable header is taken for its extension alone.
    assert!(intro::check_file(&mkv).is_ok());
    assert_eq!(intro::check_file(&small).unwrap_err().code, E_INTRO_FILE);
    assert_eq!(intro::check_file(&other).unwrap_err().code, E_INTRO_FILE);

    let saved = Intro::save(&dir, good.to_str().unwrap()).unwrap();
    assert_eq!(saved.file, good.to_str().unwrap());
    assert_eq!(Intro::load(&dir).file, good.to_str().unwrap());
    Intro::save(&dir, "").unwrap();
    assert_eq!(Intro::load(&dir).file, "", "empty is the disc's own film");
}

#[test]
fn the_intro_film_credits_its_channel() {
    assert_eq!(intro::CHANNEL_NAME, "TheSuperjohn501");
    assert_eq!(intro::CHANNEL_URL, "https://www.youtube.com/@thesuperjohn501");
}
