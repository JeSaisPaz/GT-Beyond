//! The intro film: the disc's own opening film (the default), or a local mp4/mkv the player supplies
//! (1080p or more). Nothing of any film is shipped. The film the owner chose, "Gran Turismo PSP Intro
//! 1440p 60fps" by TheSuperjohn501 (https://www.youtube.com/@thesuperjohn501), is not part of GT
//! Beyond or of its download; the player keeps his own copy.
//!
//! The current game has no flag for a film file and plays the disc's PMF opening, so the launcher
//! shows the player's film itself before starting the game (in a player of the system, or mpv/ffplay
//! where they are installed). The runtime still needs a `--intro-film PATH` launch option and a
//! decoder that plays the mp4/mkv where the PSP intro plays.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use gtcore::{CoreError, Result};
use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "gt.intro.v1";
pub const FILE: &str = "intro.json";
pub const E_INTRO_FILE: &str = "E_INTRO_FILE";
/// The channel of the sharper intro film the owner chose.
pub const CHANNEL_NAME: &str = "TheSuperjohn501";
pub const CHANNEL_URL: &str = "https://www.youtube.com/@thesuperjohn501";
/// 1080p is the least accepted: 1920 x 1080, or wider.
pub const MIN_WIDTH: u32 = 1920;
pub const MIN_HEIGHT: u32 = 1080;
/// How much of the head and tail of a film is looked at for its size.
const HEAD: usize = 4 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intro {
    #[serde(default = "schema")]
    pub schema: String,
    /// The player's film; empty for the disc's own.
    #[serde(default)]
    pub file: String,
}

fn schema() -> String {
    SCHEMA.to_string()
}

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::new(E_INTRO_FILE, message)
}

impl Intro {
    /// What the player chose; the disc's own when the file is missing or unreadable.
    pub fn load(data: &Path) -> Self {
        fs::read(data.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|intro| intro.schema == SCHEMA)
            .unwrap_or_else(|| Self { schema: schema(), file: String::new() })
    }

    /// Store the choice; `file` empty means the disc's own.
    pub fn save(data: &Path, file: &str) -> Result<Self> {
        let intro = Self { schema: schema(), file: file.trim().to_string() };
        if !intro.file.is_empty() {
            check_file(Path::new(&intro.file))?;
        }
        let aside = data.join(format!("{FILE}.part"));
        let text = serde_json::to_string_pretty(&intro).map_err(|e| bad(e.to_string()))?;
        fs::write(&aside, text).and_then(|()| fs::rename(&aside, data.join(FILE))).map_err(|e| bad(format!("intro.json: {e}")))?;
        Ok(intro)
    }
}

/// An mp4 or mkv file that is there and, when its size can be read, 1080p or more.
pub fn check_file(path: &Path) -> Result<()> {
    let extension = path.extension().and_then(OsStr::to_str).map(str::to_ascii_lowercase);
    if !matches!(extension.as_deref(), Some("mp4" | "mkv")) {
        return Err(bad(format!("{}: choose an mp4 or mkv film", path.display())));
    }
    let meta = fs::metadata(path).map_err(|e| bad(format!("{}: {e}", path.display())))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(bad(format!("{}: not a film file", path.display())));
    }
    if let Some((width, height)) = dimensions(path)
        && (width < MIN_WIDTH || height < MIN_HEIGHT)
    {
        return Err(bad(format!("{}: {width} × {height} is smaller than 1080p", path.display())));
    }
    Ok(())
}

/// The largest picture in the file's `tkhd` boxes (mp4) or video track headers (mkv), when it can be
/// read from the head or tail without loading the whole film.
fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut bytes = Vec::new();
    {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let head = len.min(HEAD as u64) as usize;
        bytes.resize(head, 0);
        file.read_exact(&mut bytes).ok()?;
        if len > head as u64 {
            let tail = (len - head as u64).min(HEAD as u64) as usize;
            file.seek(SeekFrom::Start(len - tail as u64)).ok()?;
            let mut rest = vec![0; tail];
            file.read_exact(&mut rest).ok()?;
            bytes.extend_from_slice(&rest);
        }
    }
    let mp4 = mp4_size(&bytes);
    if mp4.is_some() { return mp4; }
    mkv_size(&bytes)
}

fn be16(bytes: &[u8]) -> u32 {
    u16::from_be_bytes([bytes[0], bytes[1]]) as u32
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// `tkhd` boxes: the last 8 bytes of the box are width and height, as 16.16 fixed point, for both
/// versions. The largest is the film's.
fn mp4_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut best = None;
    let mut at = 0;
    while at + 4 <= bytes.len() {
        let needle = &bytes[at..];
        let Some(pos) = needle.windows(4).position(|w| w == b"tkhd") else { break };
        at += pos;
        if at >= 4 {
            let size = be32(&bytes[at - 4..]) as usize;
            let start = at - 4;
            let end = start.checked_add(size)?;
            if size >= 84 && end <= bytes.len() {
                let width = be32(&bytes[end - 8..]) >> 16;
                let height = be32(&bytes[end - 4..]) >> 16;
                if width > 0 && height > 0 {
                    best = Some(best.map_or((width, height), |(w, h): (u32, u32)| (w.max(width), h.max(height))));
                }
            }
        }
        at += 4;
    }
    best
}

/// Matroska `PixelWidth` (0xB0) and `PixelHeight` (0xBA), the usual two-byte values.
fn mkv_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let find = |id: u8| -> Option<u32> {
        bytes.windows(4).find(|w| w[0] == id && w[1] == 0x82).map(|w| be16(&w[2..]))
    };
    let width = find(0xB0)?;
    let height = find(0xBA)?;
    (width > 0 && height > 0).then_some((width, height))
}

/// Show the player's film before the game starts, in a player already on the computer. Best effort:
/// a missing player leaves the game to start as usual.
pub fn play(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let status = player(path);
    match status {
        Ok(_) => Ok(()),
        Err(e) => Err(CoreError::new(E_INTRO_FILE, format!("{}: {e}", path.display()))),
    }
}

#[cfg(windows)]
fn player(path: &Path) -> io::Result<std::process::ExitStatus> {
    Command::new("cmd")
        .args(["/C", "start", "", "/wait"])
        .arg(path)
        .status()
}

#[cfg(target_os = "macos")]
fn player(path: &Path) -> io::Result<std::process::ExitStatus> {
    Command::new("open").arg("-W").arg(path).status()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn player(path: &Path) -> io::Result<std::process::ExitStatus> {
    let attempts: [(&str, &[&str]); 2] = [
        ("mpv", &["--fs", "--really-quiet", "--no-terminal"]),
        ("ffplay", &["-autoexit", "-loglevel", "quiet"]),
    ];
    for (program, args) in attempts {
        match Command::new(program).args(args).arg(path).status() {
            Ok(status) => return Ok(status),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Command::new("xdg-open").arg(path).status()
}
