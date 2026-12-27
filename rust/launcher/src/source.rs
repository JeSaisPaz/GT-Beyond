//! Where mods come from. A source is not trusted: what it answers is checked by
//! the caller (`update`), and `HttpSource` bounds what it reads.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use gtcore::job::Job;
use gtcore::{CoreError, Result};
use serde::Deserialize;
use ureq::tls::{TlsConfig, TlsProvider};

/// The server could not be reached.
pub const E_SOURCE_OFFLINE: &str = "E_SOURCE_OFFLINE";
/// The server answered something that is not accepted.
pub const E_SOURCE: &str = "E_SOURCE";
pub const E_SOURCE_URL: &str = "E_SOURCE_URL";
pub const E_CHECKSUM: &str = "E_CHECKSUM";
pub const E_MOD_UNAVAILABLE: &str = "E_MOD_UNAVAILABLE";
pub const E_NO_SERVER: &str = "E_NO_SERVER";
pub const E_SOURCE_TIMEOUT: &str = "E_SOURCE_TIMEOUT";
/// How long the update before Play may take in all. Downloads the player asks
/// for have no such limit; they can be cancelled.
pub const PLAY_UPDATE_DEADLINE: Duration = Duration::from_secs(60);

/// Largest package downloaded: the largest mod.
pub const MAX_PACKAGE_BYTES: u64 = gtcore::archive::MAX_MOD_BYTES;
/// How long the server may take over an upload it has received, scanning it.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);
/// Largest description of a mod and its versions.
const MAX_METADATA_BYTES: u64 = 1024 * 1024;
/// A read that gets nothing for this long is given up, so cancelling never
/// waits longer either.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RemoteVersion {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub size: u64,
}

/// The largest picture of a mod that is shown.
pub const MAX_ICON_BYTES: u64 = 1024 * 1024;

/// A mod as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct RemoteMod {
    pub id: String,
    pub name: String,
    pub author: String,
    #[serde(default)]
    pub summary: String,
    pub latest_version: String,
    #[serde(rename = "unsafe", default)]
    pub is_unsafe: bool,
    #[serde(default)]
    pub enhancement: bool,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// What the mod changes, from the server's scan; `None` from a server older than the list.
    #[serde(default)]
    pub areas: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct SearchPage {
    pub mods: Vec<RemoteMod>,
    pub page: u32,
    pub per_page: u32,
    pub total: u64,
}

pub trait ModSource {
    /// The newest version of mod `id`, or `None` when there is no such mod.
    fn latest(&self, id: &str) -> Result<Option<RemoteVersion>>;
    fn exact(&self, id: &str, version: &str) -> Result<Option<RemoteVersion>>;
    /// The newest version of mod `id`, and the versions the server has pulled: players lose
    /// those at their next start.
    fn listing(&self, id: &str) -> Result<(Option<RemoteVersion>, Vec<String>)> {
        Ok((self.latest(id)?, Vec::new()))
    }
    /// Write the package of `v` to `to`.
    fn fetch(&self, v: &RemoteVersion, to: &Path) -> Result<()>;
}

/// Stands in while no mod server is set: what is installed can still be used.
pub struct NoServer;

impl NoServer {
    fn refuse<T>() -> Result<T> {
        Err(CoreError::new(E_NO_SERVER, "no mod server is set"))
    }
}

impl ModSource for NoServer {
    fn latest(&self, _: &str) -> Result<Option<RemoteVersion>> {
        Self::refuse()
    }
    fn exact(&self, _: &str, _: &str) -> Result<Option<RemoteVersion>> {
        Self::refuse()
    }
    fn fetch(&self, _: &RemoteVersion, _: &Path) -> Result<()> {
        Self::refuse()
    }
}

#[derive(Deserialize)]
struct ModDetail {
    versions: Vec<VersionInfo>,
}

#[derive(Deserialize)]
struct VersionInfo {
    version: String,
    sha256: String,
    size: u64,
    /// Taken back by the server: not offered, and switched off where it is installed.
    #[serde(default)]
    pulled: bool,
}

/// The `repo-server` HTTP API. HTTPS only, except to 127.0.0.1; redirects are
/// not followed.
pub struct HttpSource {
    base: String,
    agent: ureq::Agent,
    /// Cancels downloads and hears their progress.
    job: Job,
    deadline: Option<Instant>,
}

/// What the thread of a request sends back.
enum Piece {
    Status(u16),
    Data(Vec<u8>),
    End,
    Failed(String),
}

fn offline(e: impl std::fmt::Display) -> CoreError {
    CoreError::new(E_SOURCE_OFFLINE, format!("cannot reach the mod server: {e}"))
}

fn refused(message: impl Into<String>) -> CoreError {
    CoreError::new(E_SOURCE, message)
}

fn understood<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| refused(format!("the mod server's answer is not understood: {e}")))
}

/// `text` as one part of a URL.
pub fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

impl HttpSource {
    pub fn new(url: &str, job: Job) -> Result<Self> {
        Self::with_idle(url, job, IDLE_TIMEOUT)
    }

    fn with_idle(url: &str, job: Job, idle: Duration) -> Result<Self> {
        let bad = || {
            CoreError::new(E_SOURCE_URL, format!("the mod server must be an https:// address, not '{url}'"))
        };
        let uri: ureq::http::Uri = url.parse().map_err(|_| bad())?;
        let loopback = uri.scheme_str() == Some("http") && uri.host() == Some("127.0.0.1");
        let authority = uri.authority().ok_or_else(bad)?.as_str();
        // No user or password in the address: credentials are never stored.
        if !(loopback || uri.scheme_str() == Some("https")) || authority.contains('@') || uri.query().is_some() {
            return Err(bad());
        }
        // rustls steers new code to aws-lc; `ring` needs no CMake and `repo-server` uses it.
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
            .timeout_per_read(Some(idle));
        if loopback {
            config = config.proxy(None);
        }
        let agent = config.build().into();
        Ok(Self { base: url.trim_end_matches('/').to_string(), agent, job, deadline: None })
    }

    /// Give up everything asked of this source `within` from now.
    pub fn deadline(mut self, within: Duration) -> Self {
        self.deadline = Some(Instant::now() + within);
        self
    }

    fn check(&self) -> Result<()> {
        self.job.check()?;
        if self.deadline.is_some_and(|at| Instant::now() >= at) {
            return Err(CoreError::new(E_SOURCE_TIMEOUT, "the mod server took too long"));
        }
        Ok(())
    }

    /// `GET <base>/<path>`, each piece of a `200` body handed to `sink`; false
    /// for `404`. The request runs on a thread of its own, so that a cancel and
    /// the deadline never wait for the server.
    fn get(&self, path: &str, mut sink: impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        self.check()?;
        let request = self.agent.get(format!("{}/{path}", self.base));
        let (send, receive) = mpsc::sync_channel(4);
        std::thread::spawn(move || {
            let mut response = match request.call() {
                Ok(response) => response,
                Err(e) => return drop(send.send(Piece::Failed(e.to_string()))),
            };
            let status = response.status().as_u16();
            if send.send(Piece::Status(status)).is_err() || status != 200 {
                return;
            }
            let mut reader = response.body_mut().as_reader();
            let mut chunk = vec![0; 64 * 1024];
            loop {
                let piece = match reader.read(&mut chunk) {
                    Ok(0) => Piece::End,
                    Ok(n) => Piece::Data(chunk[..n].to_vec()),
                    Err(e) => Piece::Failed(e.to_string()),
                };
                let last = !matches!(piece, Piece::Data(_));
                // Nobody listening any more: stop reading.
                if send.send(piece).is_err() || last {
                    return;
                }
            }
        });
        loop {
            self.check()?;
            match receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Piece::Status(200)) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Piece::Status(404)) => return Ok(false),
                Ok(Piece::Status(status)) => return Err(refused(format!("the mod server answered {status}"))),
                Ok(Piece::Data(data)) => sink(&data)?,
                Ok(Piece::End) => return Ok(true),
                Ok(Piece::Failed(e)) => {
                    self.check()?;
                    return Err(offline(e));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(offline("the connection ended")),
            }
        }
    }

    /// The whole body of `GET <base>/<path>`, at most `max` bytes; `None` for `404`.
    fn body(&self, path: &str, max: u64) -> Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        let found = self.get(path, |piece| {
            if bytes.len() as u64 + piece.len() as u64 > max {
                return Err(refused("the mod server's answer is too large"));
            }
            bytes.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(found.then_some(bytes))
    }

    /// The listed mods matching `query` ("" for all), a page at a time from 1.
    pub fn search(&self, query: &str, page: u32) -> Result<SearchPage> {
        let path = format!("mods?q={}&page={page}", percent_encode(query));
        let bytes = self.body(&path, MAX_METADATA_BYTES)?.ok_or_else(|| refused("the mod server has no list"))?;
        understood(&bytes)
    }

    /// One mod, or `None` when the server does not list it.
    pub fn detail(&self, id: &str) -> Result<Option<RemoteMod>> {
        #[derive(Deserialize)]
        struct Detail {
            mod_data: RemoteMod,
        }
        let Some(bytes) = self.body(&format!("mods/{}", percent_encode(id)), MAX_METADATA_BYTES)? else {
            return Ok(None);
        };
        Ok(Some(understood::<Detail>(&bytes)?.mod_data))
    }

    /// The picture of a mod's version, if it has one.
    pub fn icon(&self, id: &str, version: &str) -> Result<Option<Vec<u8>>> {
        let path = format!("mods/{}/{}/icon", percent_encode(id), percent_encode(version));
        self.body(&path, MAX_ICON_BYTES)
    }

    /// `GET <base>/<path>` with a session's token: the status and the answer.
    pub fn get_signed(&self, path: &str, token: &str) -> Result<(u16, Vec<u8>)> {
        self.check()?;
        let request = self.agent.get(format!("{}/{path}", self.base)).header("authorization", format!("Bearer {token}"));
        answer(request.call().map_err(offline)?)
    }

    /// `POST <base>/<path>` with a session's token: the status and the answer.
    pub fn post(&self, path: &str, token: Option<&str>, kind: &str, body: &[u8]) -> Result<(u16, Vec<u8>)> {
        self.send(path, token, kind, body, None)
    }

    /// One part of a large upload: where it starts and how long the whole is (`repo-server`'s `upload.rs`).
    pub fn post_part(&self, path: &str, token: &str, body: &[u8], offset: usize, total: usize) -> Result<(u16, Vec<u8>)> {
        self.send(path, Some(token), "application/octet-stream", body, Some((offset, total)))
    }

    fn send(
        &self,
        path: &str,
        token: Option<&str>,
        kind: &str,
        body: &[u8],
        part: Option<(usize, usize)>,
    ) -> Result<(u16, Vec<u8>)> {
        self.check()?;
        let mut request = self.agent.post(format!("{}/{path}", self.base)).header("content-type", kind);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        if let Some((offset, total)) = part {
            request = request.header("x-upload-offset", offset.to_string()).header("x-upload-total", total.to_string());
        }
        let request = request.config().timeout_recv_response(Some(ANSWER_TIMEOUT)).build();
        answer(request.send(body).map_err(offline)?)
    }

    /// Every listed version of `id`, each with whether it is pulled.
    fn versions(&self, id: &str) -> Result<Vec<(RemoteVersion, bool)>> {
        let Some(bytes) = self.body(&format!("mods/{}", percent_encode(id)), MAX_METADATA_BYTES)? else {
            return Ok(Vec::new());
        };
        let detail: ModDetail = understood(&bytes)?;
        Ok(detail
            .versions
            .into_iter()
            .map(|v| (RemoteVersion { id: id.to_string(), version: v.version, sha256: v.sha256, size: v.size }, v.pulled))
            .collect())
    }
}

/// The status and the whole body of a short answer.
fn answer(mut response: ureq::http::Response<ureq::Body>) -> Result<(u16, Vec<u8>)> {
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(MAX_METADATA_BYTES).read_to_vec().map_err(offline)?;
    Ok((status, body))
}

impl ModSource for HttpSource {
    fn latest(&self, id: &str) -> Result<Option<RemoteVersion>> {
        Ok(self.listing(id)?.0)
    }

    fn listing(&self, id: &str) -> Result<(Option<RemoteVersion>, Vec<String>)> {
        let (pulled, offered): (Vec<_>, Vec<_>) = self.versions(id)?.into_iter().partition(|(_, pulled)| *pulled);
        let latest = offered
            .into_iter()
            .filter_map(|(v, _)| Some((semver::Version::parse(&v.version).ok()?, v)))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, v)| v);
        Ok((latest, pulled.into_iter().map(|(v, _)| v.version).collect()))
    }

    fn exact(&self, id: &str, version: &str) -> Result<Option<RemoteVersion>> {
        let found = self.versions(id)?.into_iter().find(|(v, pulled)| v.version == version && !pulled);
        Ok(found.map(|(v, _)| v))
    }

    fn fetch(&self, v: &RemoteVersion, to: &Path) -> Result<()> {
        let part = to.with_extension("part");
        let io = |e: std::io::Error| CoreError::new(E_SOURCE, format!("{}: {e}", part.display()));
        let limit = v.size.min(MAX_PACKAGE_BYTES);
        let result = (|| {
            let mut file = File::create(&part).map_err(io)?;
            let mut done = 0u64;
            let found = self.get(&format!("mods/{}/{}/download", v.id, v.version), |piece| {
                done += piece.len() as u64;
                if done > limit {
                    return Err(refused(format!("'{}' {} is larger than announced", v.id, v.version)));
                }
                file.write_all(piece).map_err(io)?;
                self.job.report(done, v.size);
                Ok(())
            })?;
            if !found {
                return Err(CoreError::new(E_MOD_UNAVAILABLE, format!("'{}' {} is gone", v.id, v.version)));
            }
            file.sync_all().map_err(io)?;
            fs::rename(&part, to).map_err(io)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use super::*;

    /// A server that starts a download and then says nothing more.
    fn stalling() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 1024]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npart");
                open.push(stream);
            }
        });
        url
    }

    /// A server that sends one byte of a long download every few milliseconds.
    fn trickling() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let _ = stream.read(&mut [0; 1024]);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n");
                    while stream.write_all(b"x").is_ok() {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });
            }
        });
        url
    }

    #[test]
    fn a_trickle_ends_at_the_deadline_or_the_cancel() {
        let url = trickling();
        let v = RemoteVersion { id: "a".into(), version: "1.0.0".into(), sha256: "0".repeat(64), size: 100_000 };
        let to = std::env::temp_dir().join(format!("gtlauncher-trickle-{}", std::process::id()));
        let started = Instant::now();
        let source = HttpSource::new(&url, Job::default()).unwrap().deadline(Duration::from_millis(400));
        assert_eq!(source.fetch(&v, &to).unwrap_err().code, E_SOURCE_TIMEOUT);
        // Nothing more is asked once it has passed.
        assert_eq!(source.latest("a").unwrap_err().code, E_SOURCE_TIMEOUT);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());

        // Without a deadline only the player ends it.
        let cancel = Arc::new(AtomicBool::new(false));
        let source = HttpSource::new(&url, Job::with_cancel(cancel.clone(), |_, _| {})).unwrap();
        let player = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            cancel.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(source.fetch(&v, &to).unwrap_err().code, gtcore::job::E_CANCELLED);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert!(!to.exists() && !to.with_extension("part").exists());
        player.join().unwrap();
    }

    #[test]
    fn a_silent_server_is_given_up_on_and_cancel_is_heard() {
        assert_eq!(IDLE_TIMEOUT, Duration::from_secs(30));
        let url = stalling();
        let v = RemoteVersion { id: "a".into(), version: "1.0.0".into(), sha256: "0".repeat(64), size: 100 };
        let to = std::env::temp_dir().join(format!("gtlauncher-stall-{}", std::process::id()));
        let idle = Duration::from_millis(300);
        for cancelled in [false, true] {
            let cancel = Arc::new(AtomicBool::new(false));
            let source = HttpSource::with_idle(&url, Job::with_cancel(cancel.clone(), |_, _| {}), idle).unwrap();
            let press = cancel.clone();
            let player = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                press.store(cancelled, Ordering::Relaxed);
            });
            let started = Instant::now();
            let error = source.fetch(&v, &to).unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
            let expected = if cancelled { gtcore::job::E_CANCELLED } else { E_SOURCE_OFFLINE };
            assert_eq!(error.code, expected);
            assert!(!to.exists() && !to.with_extension("part").exists());
            player.join().unwrap();
        }
    }
}
