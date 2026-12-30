//! What every screen shares: the player's sounds, the menu sound, the controller and the report
//! of a wrong text.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gtcore::CoreError;
use gtcore::art::{ART_SCHEMA, ArtManifest, Lang};
use gtcore::settings::{Settings, system_language};
use launcher::audio;
use launcher::pads::{PadHub, PadMsg};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

const E_REPORT: &str = "E_REPORT";
const ISSUES: &str = "https://github.com/JeSaisPaz/GT-Beyond/issues/new";
const HOME_MUSIC: &str = "music.home";

/// The player's data and what was converted into its `art` folder.
pub struct Shell {
    data: Option<PathBuf>,
    art: Mutex<Arc<Art>>,
    pads: Option<PadHub>,
}

#[derive(Default)]
struct Art {
    folder: PathBuf,
    manifest: Option<ArtManifest>,
}

impl Art {
    fn load(data: Option<&Path>) -> Art {
        let Some(folder) = data.map(|data| data.join("art")) else { return Art::default() };
        let manifest = fs::read(folder.join("art.json")).ok().and_then(|bytes| {
            serde_json::from_slice::<ArtManifest>(&bytes)
                .map_err(|e| eprintln!("art.json: {e}"))
                .ok()
                .filter(|m| m.schema == ART_SCHEMA)
        });
        Art { folder, manifest }
    }

    /// The file of an art key; only what the manifest names can be read.
    fn path(&self, key: &str) -> Option<PathBuf> {
        let file = self.manifest.as_ref()?.files.get(key)?;
        Path::new(file).file_name().filter(|name| *name == file.as_str()).map(|name| self.folder.join(name))
    }
}

impl Shell {
    /// Starts the controller and sound thread; the window hears it as `nav` and `pad` events.
    pub fn start(app: AppHandle, data: Option<PathBuf>) -> Shell {
        let art = Mutex::new(Arc::new(Art::load(data.as_deref())));
        let pads = PadHub::start(move |msg| {
            // The window being gone is not the controller's problem.
            let _ = match msg {
                PadMsg::Nav(nav) => app.emit("nav", nav),
                PadMsg::Button(source) => app.emit("pad-button", source),
                PadMsg::Connected(name) => app.emit("pad", name),
            };
        })
        .map_err(|e| eprintln!("gt-beyond: no controller: {e}"))
        .ok();
        Shell { data, art, pads }
    }

    /// Reports the next pad button as a `pad-button` event (press-to-set).
    pub fn capture(&self, on: bool) {
        if let Some(pads) = &self.pads {
            pads.capture(on);
        }
    }

    pub fn set_active(&self, on: bool) {
        if let Some(pads) = &self.pads {
            pads.set_active(on);
        }
    }

    fn art(&self) -> Arc<Art> {
        self.art.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

#[derive(Serialize)]
pub struct ShellInfo {
    version: &'static str,
    /// The language the player set, else this computer's.
    lang: Lang,
}

/// Reads the sounds again (setup may have made them since the window opened).
#[tauri::command]
pub fn shell_info(shell: State<'_, Shell>) -> ShellInfo {
    let art = Arc::new(Art::load(shell.data.as_deref()));
    let files = art.manifest.as_ref().map(|m| &m.files).cloned().unwrap_or_default();
    let clicks = files
        .keys()
        .filter_map(|key| Some((key.strip_prefix("click.")?.to_string(), art.path(key)?)))
        .collect::<BTreeMap<_, _>>();
    audio::set_clicks(clicks.into_iter().collect());
    *shell.art.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = art;
    let lang = shell
        .data
        .as_deref()
        .and_then(|data| Settings::load(&data.join("settings.json")).ok())
        .map_or_else(system_language, |settings| settings.language);
    ShellInfo { version: env!("CARGO_PKG_VERSION"), lang }
}

#[tauri::command]
pub fn click(name: String) {
    audio::play_click(&name);
}

#[tauri::command]
pub fn home_music(shell: State<'_, Shell>) {
    let art = shell.art();
    if let Some(path) = art.path(HOME_MUSIC) {
        let repeat = art.manifest.as_ref().and_then(|m| m.music_loop).map(|l| (l.start, l.end));
        audio::play_music(&path, repeat);
    }
}

/// The thread of the HD texture pack's author.
const HD_PACK_PAGE: &str = "https://forums.ppsspp.org/showthread.php?tid=29124";

#[tauri::command]
pub fn hd_pack_page(app: AppHandle) -> Result<(), CoreError> {
    app.opener().open_url(HD_PACK_PAGE, None::<&str>).map_err(|e| CoreError::new(E_REPORT, e.to_string()))
}

/// Where a newer GT Beyond is had: a mod may need a newer mod library than this one has.
const RELEASE_PAGE: &str = "https://github.com/JeSaisPaz/GT-Beyond/releases/latest";

#[tauri::command]
pub fn update_page(app: AppHandle) -> Result<(), CoreError> {
    app.opener().open_url(RELEASE_PAGE, None::<&str>).map_err(|e| CoreError::new(E_REPORT, e.to_string()))
}

/// Our Discord server and website, as the site has them (GT-Beyond-site/src/address.ts). The screen
/// names neither address: it can have only these two opened.
const DISCORD_PAGE: &str = "https://discord.gg/bjzzBpYZb8";
const WEBSITE: &str = "https://gtbeyond.android-dev-network.win";

#[tauri::command]
pub fn discord_page(app: AppHandle) -> Result<(), CoreError> {
    app.opener().open_url(DISCORD_PAGE, None::<&str>).map_err(|e| CoreError::new(E_REPORT, e.to_string()))
}

#[tauri::command]
pub fn website_page(app: AppHandle) -> Result<(), CoreError> {
    app.opener().open_url(WEBSITE, None::<&str>).map_err(|e| CoreError::new(E_REPORT, e.to_string()))
}

/// Opens a pre-filled GitHub issue in the player's browser.
#[tauri::command]
pub fn report(app: AppHandle, screen: String, key: String, lang: String) -> Result<(), CoreError> {
    let title = format!("Wrong text: {screen} ({lang})");
    let body = format!(
        "Screen: {screen}\nText: {key}\nLanguage: {lang}\nVersion: {}\n\nWhat is wrong, and what should it say?\n",
        env!("CARGO_PKG_VERSION"),
    );
    let url = format!("{ISSUES}?title={}&body={}", encode(&title), encode(&body));
    app.opener().open_url(url, None::<&str>).map_err(|e| CoreError::new(E_REPORT, e.to_string()))
}

/// Percent-encodes a query value.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
