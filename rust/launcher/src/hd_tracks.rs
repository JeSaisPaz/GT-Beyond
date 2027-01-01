//! HD tracks: the one optional download with our recipes, drawings and materials, joined with the
//! player's own disc into the store the game reads (`docs/specs/2026-12-31-hd-tracks-design.md`).
//!
//! Everything lives in `<data>/hd-tracks/`: the store (`t/`, `index.tsv`) written by `gt-build
//! tracks`, the download beside it, and two small notes (`refused`, `.ready`). Removing the
//! folder removes it all; links inside it are removed, never followed.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use gtcore::job::{E_CANCELLED, Job};
use gtcore::{CoreError, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use ureq::tls::{TlsConfig, TlsProvider};

use crate::build::{BuildMessage, BuilderCommand, bundled_builder, run_tracks};
use crate::setup::{DiskSpace, check_room};

/// The folder of the store, the download and the notes, under the data folder.
pub const FOLDER: &str = "hd-tracks";
pub const E_HD_URL: &str = "E_HD_URL";
pub const E_HD_IO: &str = "E_HD_IO";
pub const E_HD_OFFLINE: &str = "E_HD_OFFLINE";
pub const E_HD_DOWNLOAD: &str = "E_HD_DOWNLOAD";
pub const E_HD_CHECKSUM: &str = "E_HD_CHECKSUM";
pub const E_HD_TOO_LARGE: &str = "E_HD_TOO_LARGE";
/// Nothing was downloaded to join.
pub const E_HD_NONE: &str = "E_HD_NONE";
/// How long a read that gets nothing is waited for, so that a cancel never waits either.
const IDLE: Duration = Duration::from_secs(30);

/// The download written into the launcher. Task 10 fills the size and checksum from the published
/// release `hd-tracks-1`; until then no download is offered (bytes 0 matches no file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin<'a> {
    pub number: u32,
    pub url: &'a str,
    /// Size of the zip, exactly.
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the zip.
    pub sha256: &'a str,
    /// Room joining the textures needs beside the download.
    pub room: u64,
}

pub static PACK: Pin<'static> = Pin {
    number: 1,
    url: "https://github.com/JeSaisPaz/GT-Beyond/releases/download/hd-tracks-1/hd-tracks-1.zip",
    bytes: 247_000_322,
    sha256: "08a1c7b2d0414a84cc0700dac71eda0a05a4cb2a18b4f404876e4322f7695445",
    room: 5_000_000_000,
};

/// What the launcher knows about the download and the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// Nothing downloaded, nothing joined, never refused.
    None,
    /// The player said "No thanks": the home card stays away, Options still offers it.
    Refused,
    /// A download that broke off; it goes on here.
    Partly { bytes: u64 },
    /// The whole download is there, checked, not joined yet.
    Downloaded,
    /// The store holds these textures.
    Ready { number: u32 },
    /// The store holds an older pack; `number` is the newer one offered.
    Newer { number: u32 },
}

fn io_error(path: &Path, e: io::Error) -> CoreError {
    let full = matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded);
    CoreError::new(if full { crate::setup::E_SETUP_SPACE } else { E_HD_IO }, format!("{}: {e}", path.display()))
}

fn done_path(data: &Path, number: u32) -> PathBuf {
    data.join(FOLDER).join(format!("download-{number}.zip"))
}

fn part_path(data: &Path, number: u32) -> PathBuf {
    data.join(FOLDER).join(format!("download-{number}.zip.part"))
}

/// The ready number written after a good join, else the store's own index (`1\t<n>`).
fn ready_number(data: &Path) -> Option<u32> {
    let folder = data.join(FOLDER);
    if let Ok(text) = fs::read_to_string(folder.join(".ready"))
        && let Ok(number) = text.trim().parse::<u32>()
    {
        return Some(number);
    }
    let index = fs::read_to_string(folder.join("index.tsv")).ok()?;
    index.lines().next()?.split('\t').nth(1)?.trim().parse().ok()
}

/// The number of the pack the store holds, if any.
pub fn installed(data: &Path) -> Option<u32> {
    ready_number(data)
}

fn refused_current(data: &Path) -> bool {
    match fs::read_to_string(data.join(FOLDER).join("refused")) {
        Ok(text) => text.trim().is_empty() || text.trim().parse::<u32>().ok() == Some(PACK.number),
        Err(_) => false,
    }
}

/// The state of the pinned download in `data`.
pub fn state(data: &Path) -> State {
    if let Some(number) = ready_number(data) {
        if number < PACK.number {
            return if refused_current(data) { State::Refused } else { State::Newer { number: PACK.number } };
        }
        return State::Ready { number };
    }
    if done_path(data, PACK.number).is_file() {
        return State::Downloaded;
    }
    let part = part_path(data, PACK.number);
    if let Ok(meta) = fs::metadata(&part)
        && meta.is_file()
    {
        return State::Partly { bytes: meta.len() };
    }
    if refused_current(data) {
        return State::Refused;
    }
    State::None
}

/// Remember "No thanks".
pub fn refuse(data: &Path) -> Result<()> {
    let folder = data.join(FOLDER);
    fs::create_dir_all(&folder).map_err(|e| io_error(&folder, e))?;
    let marker = folder.join("refused");
    fs::write(&marker, format!("{}\n", PACK.number)).map_err(|e| io_error(&marker, e))
}

/// Where GitHub sends a release asset: its own file hosts, once.
const DOWNLOAD_HOSTS: [&str; 2] = ["release-assets.githubusercontent.com", "objects.githubusercontent.com"];

/// Whether a redirect from `from` may go on to `to`: one of GitHub's file hosts, or plain HTTP to
/// 127.0.0.1 for tests. An address with a user part or a `..` path is never taken.
fn is_download_address(from: &str, to: &str) -> bool {
    let Ok(uri) = to.parse::<ureq::http::Uri>() else { return false };
    let Some(authority) = uri.authority() else { return false };
    if authority.as_str().contains('@') || uri.path().split('/').any(|part| part == "..") {
        return false;
    }
    let loopback = uri.scheme_str() == Some("http")
        && uri.host() == Some("127.0.0.1")
        && from.parse::<ureq::http::Uri>().is_ok_and(|u| u.host() == Some("127.0.0.1"));
    let github = uri.scheme_str() == Some("https") && uri.host().is_some_and(|host| DOWNLOAD_HOSTS.contains(&host));
    loopback || github
}

/// HTTPS only; plain HTTP is allowed to 127.0.0.1 alone, for tests.
fn agent_for(url: &str) -> Result<ureq::Agent> {
    let bad = || CoreError::new(E_HD_URL, format!("the HD tracks download must be an https:// address, not '{url}'"));
    let uri: ureq::http::Uri = url.parse().map_err(|_| bad())?;
    let loopback = uri.scheme_str() == Some("http") && uri.host() == Some("127.0.0.1");
    let authority = uri.authority().ok_or_else(bad)?.as_str();
    if !(loopback || uri.scheme_str() == Some("https")) || authority.contains('@') || uri.query().is_some() {
        return Err(bad());
    }
    // rustls steers new code to aws-lc; `ring` needs no CMake and the mod source uses it.
    #[allow(deprecated)]
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let mut config = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(!loopback)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(IDLE));
    if loopback {
        config = config.proxy(None);
    }
    Ok(config.build().into())
}

enum Piece {
    /// Status, and whether a 206 goes on at the byte asked for.
    Status(u16, bool),
    Data(Vec<u8>),
    End,
    Failed(String),
    /// A redirect that does not go where GitHub sends its files.
    Refused(String),
}

/// One GET to `url`, continuing at `from` when asked.
fn ask(agent: &ureq::Agent, url: &str, from: u64) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut request = agent.get(url);
    if from > 0 {
        request = request.header("range", format!("bytes={from}-"));
    }
    request.call()
}

/// Whether an error leaves the part for the next try.
fn keeps_part(error: &CoreError) -> bool {
    matches!(error.code.as_str(), E_CANCELLED | E_HD_OFFLINE)
}

fn fetch(
    agent: &ureq::Agent,
    url: &str,
    from: u64,
    file: &mut File,
    pin: &Pin,
    job: &Job,
) -> Result<()> {
    let url = url.to_string();
    let agent = agent.clone();
    let (send, receive) = mpsc::sync_channel::<Piece>(4);
    std::thread::spawn(move || {
        let mut response = match ask(&agent, &url, from) {
            Ok(response) => response,
            Err(e) => return drop(send.send(Piece::Failed(e.to_string()))),
        };
        // GitHub sends a release asset on to its file hosts, once; anywhere else is refused.
        if response.status().is_redirection() {
            let to = response.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            if !is_download_address(&url, &to) {
                return drop(send.send(Piece::Refused("the download was sent to an address not accepted".into())));
            }
            drop(response);
            response = match ask(&agent, &to, from) {
                Ok(response) => response,
                Err(e) => return drop(send.send(Piece::Failed(e.to_string()))),
            };
        }
        let status = response.status().as_u16();
        let goes_on = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|range| range.starts_with(&format!("bytes {from}-")));
        if send.send(Piece::Status(status, goes_on)).is_err() || !matches!(status, 200 | 206) {
            return;
        }
        let mut reader = response.body_mut().as_reader();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let piece = match reader.read(&mut chunk) {
                Ok(0) => Piece::End,
                Ok(n) => Piece::Data(chunk[..n].to_vec()),
                Err(e) => Piece::Failed(e.to_string()),
            };
            let last = !matches!(piece, Piece::Data(_));
            if send.send(piece).is_err() || last {
                return;
            }
        }
    });
    let mut end = from;
    let mut restart = false;
    loop {
        job.check()?;
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(Piece::Status(200, _)) => restart = true,
            Ok(Piece::Status(206, true)) if from > 0 => {}
            Ok(Piece::Status(206, _)) if from == 0 => {
                return Err(CoreError::new(E_HD_DOWNLOAD, "the server sent a range nobody asked for"));
            }
            Ok(Piece::Status(status, _)) => {
                return Err(CoreError::new(E_HD_DOWNLOAD, format!("the server answered {status}")));
            }
            Ok(Piece::Data(data)) => {
                if restart {
                    file.set_len(0).and_then(|()| file.seek(SeekFrom::Start(0))).map_err(|e| io_error(Path::new("part"), e))?;
                    end = 0;
                    restart = false;
                }
                let next = end.checked_add(data.len() as u64).unwrap_or(u64::MAX);
                if next > pin.bytes {
                    return Err(CoreError::new(
                        E_HD_TOO_LARGE,
                        format!("the download is larger than the {} bytes pinned", pin.bytes),
                    ));
                }
                file.write_all(&data).map_err(|e| io_error(Path::new("part"), e))?;
                end = next;
                job.report(end, pin.bytes);
            }
            Ok(Piece::End) => break,
            Ok(Piece::Failed(e)) => {
                job.check()?;
                return Err(CoreError::new(E_HD_OFFLINE, format!("cannot reach the download: {e}")));
            }
            Ok(Piece::Refused(why)) => return Err(CoreError::new(E_HD_DOWNLOAD, why)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                job.check()?;
                return Err(CoreError::new(E_HD_OFFLINE, "the connection ended"));
            }
        }
    }
    if end != pin.bytes {
        return Err(CoreError::new(E_HD_OFFLINE, format!("the download stopped at {end} of {} bytes", pin.bytes)));
    }
    Ok(())
}

/// The SHA-256 of `path` in lowercase hex.
fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Download `pin` into `data`, going on from a part already there and checking the checksum.
/// A changed or oversized file is refused and its part deleted; a broken connection keeps it.
pub fn download(pin: &Pin, data: &Path, job: &Job) -> Result<PathBuf> {
    let folder = data.join(FOLDER);
    fs::create_dir_all(&folder).map_err(|e| io_error(&folder, e))?;
    let agent = agent_for(pin.url)?;
    // Download and joining room together, before the first byte.
    check_room(&DiskSpace, &folder, "HD tracks", pin.bytes.saturating_add(pin.room))?;
    let done = done_path(data, pin.number);
    let part = part_path(data, pin.number);
    // A whole download already there and right is not fetched again.
    if done.is_file() {
        let right = fs::metadata(&done).is_ok_and(|meta| meta.len() == pin.bytes && pin.bytes > 0)
            && sha256_file(&done).is_ok_and(|sha| sha.eq_ignore_ascii_case(pin.sha256));
        if right {
            let _ = fs::remove_file(folder.join("refused"));
            return Ok(done);
        }
        let _ = fs::remove_file(&done);
    }
    let mut have = match fs::metadata(&part) {
        Ok(meta) if meta.is_file() => meta.len(),
        _ => 0,
    };
    if have > pin.bytes {
        fs::remove_file(&part).map_err(|e| io_error(&part, e))?;
        have = 0;
    }
    let result = (|| {
        let mut file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&part)
            .map_err(|e| io_error(&part, e))?;
        if have < pin.bytes {
            file.seek(SeekFrom::Start(have)).map_err(|e| io_error(&part, e))?;
            fetch(&agent, pin.url, have, &mut file, pin, job)?;
        }
        file.sync_all().map_err(|e| io_error(&part, e))?;
        drop(file);
        // A pinned size of 0 is an unpublished pin: nothing can match it.
        let len = fs::metadata(&part).map_err(|e| io_error(&part, e))?.len();
        if pin.bytes == 0 || len != pin.bytes {
            return Err(CoreError::new(
                E_HD_CHECKSUM,
                format!("the download is {len} bytes, not the {} bytes pinned", pin.bytes),
            ));
        }
        let sha = sha256_file(&part).map_err(|e| io_error(&part, e))?;
        if !sha.eq_ignore_ascii_case(pin.sha256) {
            return Err(CoreError::new(E_HD_CHECKSUM, "the download is another file than the one pinned"));
        }
        fs::rename(&part, &done).map_err(|e| io_error(&done, e))?;
        let _ = fs::remove_file(folder.join("refused"));
        Ok(done.clone())
    })();
    if result.as_ref().is_err_and(|e| !keeps_part(e)) {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Join the checked download with the player's disc, through the builder like a build. The download
/// is deleted once the store is ready and the number is written down.
pub fn join(data: &Path, job: &Job) -> Result<()> {
    let program = bundled_builder()?;
    join_with(&program, data, job, &mut |_| {})
}

/// [`join`] with the builder named, for tests and tools.
pub fn join_with(
    program: &Path,
    data: &Path,
    job: &Job,
    on: &mut dyn FnMut(&BuildMessage),
) -> Result<()> {
    let folder = data.join(FOLDER);
    let pack = done_path(data, PACK.number);
    if !pack.is_file() {
        return Err(CoreError::new(E_HD_NONE, "the HD tracks download is not there"));
    }
    job.check()?;
    let cmd = BuilderCommand::tracks(program, data);
    run_tracks(&cmd, &pack, job, on)?;
    let marker = folder.join(".ready");
    let aside = folder.join(".ready.part");
    fs::write(&aside, format!("{}\n", PACK.number)).map_err(|e| io_error(&aside, e))?;
    fs::rename(&aside, &marker).map_err(|e| io_error(&marker, e))?;
    let _ = fs::remove_file(&pack);
    let _ = fs::remove_file(folder.join("refused"));
    Ok(())
}

/// Delete the store, the download and the notes: the folder `hd-tracks` alone. Links inside are
/// deleted, never followed.
pub fn remove(data: &Path) -> Result<()> {
    let folder = data.join(FOLDER);
    let meta = match fs::symlink_metadata(&folder) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error(&folder, e)),
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        return fs::remove_file(&folder).map_err(|e| io_error(&folder, e));
    }
    remove_tree(&folder)
}

fn remove_tree(dir: &Path) -> Result<()> {
    let entries = fs::read_dir(dir).map_err(|e| io_error(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error(dir, e))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| io_error(&path, e))?;
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            remove_tree(&path)?;
        } else {
            fs::remove_file(&path).map_err(|e| io_error(&path, e))?;
        }
    }
    fs::remove_dir(dir).map_err(|e| io_error(dir, e))
}

/// Whether a card can show BC7: the current game cannot be asked, so it is assumed.
/// shortcut: assume BC7 until the runtime reports it (Task 7 follow-up); upgrade when a probe exists.
pub fn card_has_bc7() -> bool {
    true
}
