//! A newer GT Beyond: looked for once at each start, downloaded and installed when the player says so. Nothing is
//! installed that our key did not sign for the version announced (tauri.conf.json, `plugins.updater`).

use std::future::{Future, poll_fn};
use std::io::ErrorKind;
use std::path::Path;
use std::pin::pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, MutexGuard};
use std::task::Poll;
use std::time::Duration;

use gtcore::job::Job;
use gtcore::{CoreError, Result};
use launcher::lock::{Held, lock_game};
use launcher::self_update::{
    E_UPDATE_DOWNLOAD, E_UPDATE_IO, E_UPDATE_SIGNATURE, E_UPDATE_SPACE, Started, check_place,
};
use launcher::setup::DiskSpace;
use serde::Serialize;
use tauri::async_runtime::Mutex;
use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

use super::cars::Cars;
use super::play::{GameExe, Playing};
use super::setup::{Jobs, Launcher, data_dir, job};

/// How long the look for a newer version may take.
const LOOK: Duration = Duration::from_secs(20);
/// A read that gets nothing for this long is given up, so cancelling never waits longer either.
const IDLE: Duration = Duration::from_secs(30);
/// Our tests' feed in place of the public one. Only the address changes: an update still needs our signature, and a
/// release takes `https` alone.
const FEED: &str = "GT_BEYOND_UPDATE_FEED";

/// What this start's look found; `None` before it.
#[derive(Default)]
pub struct SelfUpdate(Mutex<Option<Option<Update>>>);

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Newer {
    version: String,
    /// The first lines of what is new, in English.
    notes: Option<String>,
}

fn started() -> Started {
    Started::now(!cfg!(debug_assertions) && matches!(bundle_type(), Some(BundleType::AppImage | BundleType::Nsis)))
}

/// Nothing else is going on, and none of it starts until this is dropped.
struct Alone<'a> {
    cancel: Arc<AtomicBool>,
    _no_step: MutexGuard<'a, ()>,
    _no_play: MutexGuard<'a, ()>,
    _no_game: Held,
}

/// Refused while a game runs, a build, a copy or a move is going.
fn alone<'a>(playing: &'a Playing, jobs: &'a Jobs, data: &Path) -> Result<Alone<'a>> {
    // The data folder moves under this one.
    let _no_play = playing.begin()?;
    // A game may outlive the launcher that started it.
    let _no_game = lock_game(&data.join("logs"))?;
    let (cancel, _no_step) = jobs.start_alone()?;
    Ok(Alone { cancel, _no_step, _no_play, _no_game })
}

/// The newer version there is, if any. Whatever goes wrong with the look is no concern of the player's.
#[tauri::command]
pub async fn update_look(app: AppHandle) -> Option<Newer> {
    started().replaceable()?;
    let data = data_dir().ok()?;
    if !crate::set_up(&data, &app.state::<GameExe>()) {
        return None;
    }
    // Not kept: the next time the home screen asks, it may be over.
    alone(&app.state::<Playing>(), &app.state::<Jobs>(), &data).ok()?;
    let state = app.state::<SelfUpdate>();
    let mut found = state.0.lock().await;
    if found.is_none() {
        *found = Some(look(&app, std::env::var(FEED).ok()).await);
    }
    found.as_ref()?.as_ref().map(|update| Newer { version: update.version.clone(), notes: update.body.clone() })
}

/// The update of the public feed, or of `feed`; none unless it is newer than this program.
async fn look<R: Runtime>(app: &impl Manager<R>, feed: Option<String>) -> Option<Update> {
    let found = async {
        let mut updater = app
            .updater_builder()
            .timeout(LOOK)
            .configure_client(|client| client.connect_timeout(LOOK).read_timeout(IDLE));
        if let Some(feed) = feed {
            updater = updater.endpoints(vec![feed.parse()?])?;
        }
        updater.build()?.check().await
    };
    found.await.unwrap_or_else(|e: Error| {
        eprintln!("gt-beyond: could not look for a newer version: {e}");
        None
    })
}

/// Downloads the update, puts it in the place of this program and starts it. Told with `job-progress` and stopped with
/// `cancel_job`; on an error the program is as it was.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<()> {
    let found = app.state::<SelfUpdate>().0.lock().await.clone().flatten();
    let update = found.ok_or_else(|| CoreError::new(E_UPDATE_IO, "there is no update"))?;
    let program = started().replaceable().ok_or_else(|| CoreError::new(E_UPDATE_IO, "nothing to replace"))?;
    let data = data_dir()?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle;
        let (playing, jobs) = (app.state::<Playing>(), app.state::<Jobs>());
        let alone = alone(&playing, &jobs, &data)?;
        check_place(&program, &DiskSpace)?;
        let bytes = tauri::async_runtime::block_on(download(&update, &job(app.clone(), alone.cancel.clone())))?;
        let cars = app.state::<Cars>();
        let _not_drawing = cars.pause();
        // The new one opens the folder as soon as it runs.
        let launcher = app.state::<Launcher>();
        launcher.close();
        install(&app, &update, &program, &bytes).inspect_err(|_| {
            let _ = launcher.open(&data);
        })
    })
    .await
    .map_err(|e| CoreError::new(E_UPDATE_IO, e.to_string()))??;
    app.restart()
}

/// The new program, whole and signed by us for the version announced.
async fn download(update: &Update, job: &Job) -> Result<Vec<u8>> {
    let mut done = 0;
    let arrived = |length: usize, total: Option<u64>| {
        done += length as u64;
        if let Some(total) = total {
            job.report(done, total);
        }
    };
    let mut download = pin!(update.download(arrived, || {}));
    // Asked at each piece that arrives.
    let bytes = poll_fn(|cx| match job.check() {
        Ok(()) => download.as_mut().poll(cx).map_err(problem),
        Err(cancelled) => Poll::Ready(Err(cancelled)),
    });
    let bytes = bytes.await?;
    job.check()?;
    Ok(bytes)
}

#[cfg(not(windows))]
fn install(_: &AppHandle, _: &Update, program: &Path, bytes: &[u8]) -> Result<()> {
    launcher::self_update::replace(program, bytes)
}

/// Ends this program once the setup runs; the setup starts the new one.
#[cfg(windows)]
fn install(app: &AppHandle, update: &Update, _: &Path, bytes: &[u8]) -> Result<()> {
    update.install(bytes).map_err(|e| {
        // It was hidden for the setup.
        for window in app.webview_windows().values() {
            let _ = window.show();
        }
        problem(e)
    })
}

/// What went wrong, as the page tells it apart.
fn problem(error: Error) -> CoreError {
    let code = match &error {
        Error::Reqwest(_) | Error::Network(_) => E_UPDATE_DOWNLOAD,
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion
        | Error::InvalidUpdaterFormat => E_UPDATE_SIGNATURE,
        Error::Io(e) if e.kind() == ErrorKind::StorageFull => E_UPDATE_SPACE,
        _ => E_UPDATE_IO,
    };
    CoreError::new(code, error.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use gtcore::job::E_CANCELLED;
    use launcher::play::E_PLAY_BUSY;
    use launcher::self_update::replace;
    use tauri::App;
    use tauri::async_runtime::block_on;
    use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};

    use super::*;

    const OLD: &[u8] = b"\x7fELF the old GT Beyond";
    const NEW: &[u8] = b"\x7fELF the new GT Beyond";
    // Made with `tauri signer` and two keys that are gone.
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDhGMzRDMDlBOTJERTM4RTIKUldUaU9ONlNtc0EwandVT1RDbDFqajJidTBLeUJvZElRdlRmUWlDejY4NFFsQjUzQW10Q1pjd0oK";
    /// `NEW`, signed for 9.0.0.
    const NEW_9: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUaU9ONlNtc0EwajZNanBXYkhUZ0JieU1uMk5WMzBJYmpSU3R3OUt5a2twRXpMU0xVT0d3L2xmc3M5UHR3Y2tQQUdPaVNkWnFSWlJvTGVEeDFub2JMWHpLdG5zYUNMTVEwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDA4NTgxCWZpbGU6bmV3CXZlcnNpb246OS4wLjAKdkZOR3Q2U1Z3b0Zzditoa1lHRmtJT3pNa0Y0SVB0K1UwQVJHWGRVcTd6RURCS3RXdTJ6UjNuazh2YktYbmdCRUpkMFlpczNWNlpzcnFITk5xQ0JZQWc9PQo=";
    /// `OLD`, signed for 1.0.0.
    const OLD_1: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUaU9ONlNtc0EwajJ0MVZtRFBsY3BLcWluZDh6ZmpUNFRlSnFISjZDY095K3UzVWtJK1M5N3JJQjFpaHltZWZQcjFmT2JWYVBCK0MyY1ZLNno0V29sb0NMYk9OaUlOeHc0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDA4NTgyCWZpbGU6b2xkCXZlcnNpb246MS4wLjAKS0Jxczl5NFNPQUZML1pxVFVjVkN2OUNiQVp6VlA4aCtXVlgwRnAvRjIzUTJSb3lRdFQ3NHgwOENoSm9Ra2ErTStmVy9YaVBDcm0zWTdURmdPcUNQRFE9PQo=";
    /// `NEW` for 9.0.0, signed by somebody else.
    const THEIRS: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSY3l0YXJ3ajZ2cmpTRklPQ1BPWk5pOUlYbVl4bFh3VDZKT1BaNWxVNXB5SU1NY25mdjR3S1ZYdHBlWStWOTRuK0FHOWdrbXRVNVJyZVFWTGZzMmZHUkFsdzZYaTQ4dGdvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDA4NTgyCWZpbGU6bmV3CXZlcnNpb246OS4wLjAKNkpRa3NnREtZOFBaTFpzbnBvVXBaRTZDWVhHRmRjdHczRUtEcFRiZEprY2JvSUpNZS9qU1Z5djF1VGZac05XL2x2ZGxVdnNVVUo2NlNTeGVwT0c0Qnc9PQo=";
    /// `NEW`, signed for no version.
    const PLAIN: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUaU9ONlNtc0Ewanc0Q3oxbGdvYVpUMWFoQlFlWkRxckF3WWlhaDJtT0JaUWR2MWpSL2xUV08vTWtkRmZ2YmM5R2ZDOWMrQnVWMGlHWWZnY3JSamxxWmRXd1Q0ekFQZlEwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDA4NTgzCWZpbGU6bmV3Cm9mWXVxZGFmKzdMNVVmc1RKcXJWc1BIVUZZL1NWaklBenVCUXE0Y1c2b3B4UUJnRWp0VjF6SHcxclVJbExyWnhRZHBOaGFCRG9SbEx6U0VBOUVscEJRPT0K";

    /// GT Beyond 2.0.0 as it ships, but for the key.
    fn app() -> App<MockRuntime> {
        let shipped: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let mut updater = shipped["plugins"]["updater"].clone();
        updater["pubkey"] = KEY.into();
        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert("updater".into(), updater);
        context.package_info_mut().version = "2.0.0".parse().unwrap();
        mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap()
    }

    /// Answers each request with `answer(path)`: the length it claims and the body.
    fn serve(answer: impl Fn(&str) -> Option<(usize, Vec<u8>)> + Send + 'static) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                // Not a line of HTTP: hung up on.
                let Some(Ok(first)) = lines.next() else { continue };
                let path = first.split(' ').nth(1).unwrap_or_default().to_string();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                let (status, (length, body)) = match answer(&path) {
                    Some(answer) => ("200 OK", answer),
                    None => ("404 Not Found", (0, Vec::new())),
                };
                let head = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
            }
        });
        address
    }

    fn feed(version: &str, signature: &str) -> String {
        let platform = |url: &str| serde_json::json!({ "url": url, "signature": signature });
        // Its own address is not known yet when the feed is written.
        serde_json::json!({ "version": version, "notes": "What is new", "platforms": {
            "linux-x86_64": platform("http://SELF/program"), "windows-x86_64": platform("http://SELF/program"),
        }})
        .to_string()
    }

    /// The update offered by a server with this feed and this program.
    fn offered(app: &App<MockRuntime>, feed: String, program: &'static [u8], claimed: usize) -> Option<Update> {
        let address = Arc::new(std::sync::OnceLock::<String>::new());
        let own = address.clone();
        let url = serve(move |path| match path {
            "/latest.json" => {
                let text = feed.replace("http://SELF", own.wait());
                Some((text.len(), text.into_bytes()))
            }
            "/program" => Some((claimed, program.to_vec())),
            _ => None,
        });
        address.set(url.clone()).unwrap();
        block_on(look(app, Some(format!("{url}/latest.json"))))
    }

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("gt-beyond-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn only_a_newer_version_is_offered() {
        let app = app();
        for (version, newer) in [("1.9.9", false), ("2.0.0", false), ("2.0.0-beta.1", false), ("2.0.1", true), ("10.0.0", true)] {
            let update = offered(&app, feed(version, NEW_9), NEW, NEW.len());
            assert_eq!(update.map(|u| u.version), newer.then(|| version.to_string()), "{version}");
        }
    }

    #[test]
    fn a_feed_that_is_not_there_or_not_readable_offers_nothing() {
        let app = app();
        assert!(block_on(look(&app, Some("no address".into()))).is_none());
        let empty = serve(|_| None);
        assert!(block_on(look(&app, Some(format!("{empty}/latest.json")))).is_none());
        // A server that hangs up in the middle of the TLS greeting, which also needs the TLS provider to be there.
        assert!(block_on(look(&app, Some(empty.replace("http:", "https:")))).is_none());
        let no_platform = r#"{"version":"9.0.0","platforms":{}}"#;
        for text in ["", "<html>", "{}", r#"{"version":"newest","platforms":{}}"#, no_platform] {
            assert!(offered(&app, text.into(), NEW, NEW.len()).is_none(), "{text}");
        }
    }

    #[test]
    fn only_a_whole_program_we_signed_for_that_version_replaces_the_old_one() {
        let app = app();
        let folder = scratch("self-update");
        let program = folder.join("GT Beyond.AppImage");
        fs::write(&program, OLD).unwrap();
        let install = |version: &str, signature: &str, bytes: &'static [u8], claimed: usize| {
            let update = offered(&app, feed(version, signature), bytes, claimed).unwrap();
            let bytes = block_on(download(&update, &Job::default())).map_err(|e| e.code)?;
            replace(&program, &bytes).map_err(|e| e.code)
        };
        let refused = [
            ("changed on the way", install("9.0.0", NEW_9, OLD, OLD.len()), E_UPDATE_SIGNATURE),
            ("signed by somebody else", install("9.0.0", THEIRS, NEW, NEW.len()), E_UPDATE_SIGNATURE),
            ("no signature", install("9.0.0", "", NEW, NEW.len()), E_UPDATE_SIGNATURE),
            ("an old version called new", install("9.0.0", OLD_1, OLD, OLD.len()), E_UPDATE_SIGNATURE),
            ("signed for no version", install("9.0.0", PLAIN, NEW, NEW.len()), E_UPDATE_SIGNATURE),
            ("cut", install("9.0.0", NEW_9, &NEW[..9], NEW.len()), E_UPDATE_DOWNLOAD),
        ];
        for (what, result, code) in refused {
            assert_eq!(result.unwrap_err(), code, "{what}");
        }
        assert_eq!(fs::read(&program).unwrap(), OLD);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

        install("9.0.0", NEW_9, NEW, NEW.len()).unwrap();
        assert_eq!(fs::read(&program).unwrap(), NEW);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_download_can_be_cancelled() {
        let update = offered(&app(), feed("9.0.0", NEW_9), NEW, NEW.len()).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let job = Job::with_cancel(cancel, move |_, _| stop.store(true, Ordering::Relaxed));
        assert_eq!(block_on(download(&update, &job)).unwrap_err().code, E_CANCELLED);
    }

    #[test]
    fn nothing_is_replaced_while_a_game_or_a_job_runs() {
        let data = scratch("self-update-busy");
        let (playing, jobs) = (Playing::default(), Jobs::default());
        let refused = || alone(&playing, &jobs, &data).err().map(|e| e.code);

        // A game of this window, or the data folder moving.
        let game = playing.begin().unwrap();
        assert_eq!(refused().as_deref(), Some(E_PLAY_BUSY));
        drop(game);
        // A game whose launcher is gone.
        let game = lock_game(&data.join("logs")).unwrap();
        assert_eq!(refused().as_deref(), Some(E_PLAY_BUSY));
        drop(game);
        // A job, and one told to stop that has not yet, with a short one after it.
        let job = jobs.start();
        assert_eq!(refused().as_deref(), Some("E_JOB_BUSY"));
        drop(job);
        let writing = jobs.writing.lock().unwrap();
        assert_eq!(refused().as_deref(), Some("E_JOB_BUSY"));
        drop(writing);

        let held = alone(&playing, &jobs, &data).unwrap();
        assert!(playing.begin().is_err());
        assert!(jobs.writing.try_lock().is_err());
        assert_eq!(refused().as_deref(), Some(E_PLAY_BUSY));
        // The page's Cancel reaches it.
        jobs.cancel();
        assert!(held.cancel.load(Ordering::Relaxed));
        drop(held);
        assert_eq!(refused(), None);
        fs::remove_dir_all(data).unwrap();
    }
}
