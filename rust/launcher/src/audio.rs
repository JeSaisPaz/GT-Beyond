//! Menu sound: the clicks and the home music of the player's disc, mixed by SDL on the
//! controller thread ([`crate::pads::PadHub`]). Without that thread nothing sounds.

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use sdl3_sys::audio::{
    SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, SDL_AudioDeviceID, SDL_AudioSpec, SDL_AudioStream, SDL_BindAudioStream,
    SDL_ClearAudioStream, SDL_CloseAudioDevice, SDL_CreateAudioStream, SDL_DestroyAudioStream, SDL_FlushAudioStream,
    SDL_GetAudioStreamQueued, SDL_LoadWAV, SDL_OpenAudioDevice, SDL_PauseAudioDevice, SDL_PutAudioStreamData,
    SDL_ResumeAudioDevice, SDL_SetAudioStreamGain,
};
use sdl3_sys::error::SDL_GetError;
use sdl3_sys::stdinc::SDL_free;

/// Both at 100 %, in the game's own proportion: measured in its output, it plays the music's file at 0.240
/// and the menu sounds, as `gtcore::art::sgd` gives them, at 0.708. Those are stereo; one channel means a file
/// of 0.1.0 that could not be converted again, which is at full level already.
const MUSIC_GAIN: f32 = 0.6;
const CLICK_GAIN: f32 = 1.77;
/// Music queued ahead, and the most put at once.
const AHEAD: usize = 1 << 17;
/// Requests not yet taken are dropped past this: without a sound thread they would pile up.
const PENDING: usize = 16;

enum Request {
    Clicks(HashMap<String, PathBuf>),
    Click(String),
    Music(PathBuf, Option<(u32, u32)>),
    Volume { music: u8, clicks: u8 },
}

static REQUESTS: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());

fn requests() -> MutexGuard<'static, VecDeque<Request>> {
    REQUESTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn request(request: Request) {
    let mut pending = requests();
    if pending.len() == PENDING {
        pending.pop_front();
    }
    pending.push_back(request);
}

/// Which WAV file each click name plays.
pub fn set_clicks(files: HashMap<String, PathBuf>) {
    request(Request::Clicks(files));
}

pub fn play_click(name: &str) {
    request(Request::Click(name.to_string()));
}

/// Plays a WAV file; with `repeat` (start and end in frames) it then loops that part for ever,
/// without it the whole file. The music already playing is left alone.
pub fn play_music(path: &Path, repeat: Option<(u32, u32)>) {
    request(Request::Music(path.to_path_buf(), repeat));
}

/// How loud the music and the menu sounds are from now on, in per cent; 0 is silent.
pub fn set_volumes(music: u8, clicks: u8) {
    request(Request::Volume { music, clicks });
}

pub(crate) fn sdl_error() -> String {
    // SAFETY: SDL's error string is NUL-terminated and copied at once.
    unsafe { CStr::from_ptr(SDL_GetError()) }.to_string_lossy().into_owned()
}

/// A decoded WAV file, in SDL's memory.
struct Wav {
    spec: SDL_AudioSpec,
    data: *mut u8,
    len: usize,
}

impl Wav {
    fn load(path: &Path) -> Result<Wav, String> {
        let name = path.to_str().and_then(|p| CString::new(p).ok()).ok_or("path is not UTF-8")?;
        let mut spec = SDL_AudioSpec { format: Default::default(), channels: 0, freq: 0 };
        let mut data = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: SDL fills spec, data and len on success.
        if !unsafe { SDL_LoadWAV(name.as_ptr(), &mut spec, &mut data, &mut len) } {
            return Err(sdl_error());
        }
        Ok(Wav { spec, data, len: len as usize })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: SDL_LoadWAV allocated `len` bytes at `data`, freed only on drop.
        unsafe { std::slice::from_raw_parts(self.data, self.len) }
    }

    /// Bytes of one frame (one sample of every channel).
    fn frame(&self) -> usize {
        usize::from(self.spec.format.0 as u8) / 8 * self.spec.channels.max(1) as usize
    }
}

impl Drop for Wav {
    fn drop(&mut self) {
        // SAFETY: allocated by SDL, freed once.
        unsafe { SDL_free(self.data.cast()) };
    }
}

/// A stream bound to the device; SDL converts and mixes it.
struct Stream(*mut SDL_AudioStream);

impl Stream {
    fn new(device: SDL_AudioDeviceID, spec: &SDL_AudioSpec) -> Result<Stream, String> {
        // SAFETY: a valid spec; the device side is set by binding.
        let stream = unsafe { SDL_CreateAudioStream(spec, std::ptr::null()) };
        if stream.is_null() || !unsafe { SDL_BindAudioStream(device, stream) } {
            let error = sdl_error();
            unsafe { SDL_DestroyAudioStream(stream) };
            return Err(error);
        }
        Ok(Stream(stream))
    }

    fn put(&self, bytes: &[u8]) -> bool {
        let len = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
        // SAFETY: `len` bytes of `bytes` are valid; SDL copies them.
        unsafe { SDL_PutAudioStreamData(self.0, bytes.as_ptr().cast::<c_void>(), len) }
    }

    fn set_gain(&self, gain: f32) {
        // SAFETY: a live stream.
        unsafe { SDL_SetAudioStreamGain(self.0, gain) };
    }

    fn queued(&self) -> usize {
        // SAFETY: a live stream; -1 on error counts as full.
        usize::try_from(unsafe { SDL_GetAudioStreamQueued(self.0) }).unwrap_or(usize::MAX)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: created by new, destroyed once.
        unsafe { SDL_DestroyAudioStream(self.0) };
    }
}

struct Music {
    path: PathBuf,
    stream: Stream,
    wav: Wav,
    /// Byte offsets: where the next chunk starts, and the part that repeats.
    at: usize,
    start: usize,
    end: usize,
}

/// The playback device and what sounds on it. Lives on the controller thread.
pub(crate) struct Mixer {
    device: SDL_AudioDeviceID,
    files: HashMap<String, PathBuf>,
    clicks: HashMap<String, (Stream, Wav)>,
    music: Option<Music>,
    music_gain: f32,
    /// 1 at 100 %.
    click_volume: f32,
}

fn click_gain(volume: f32, wav: &Wav) -> f32 {
    if wav.spec.channels == 1 { volume } else { CLICK_GAIN * volume }
}

impl Mixer {
    pub(crate) fn open() -> Result<Mixer, String> {
        // SAFETY: the default device in its own format.
        let device = unsafe { SDL_OpenAudioDevice(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, std::ptr::null()) };
        if device.0 == 0 {
            return Err(sdl_error());
        }
        Ok(Mixer {
            device,
            files: HashMap::new(),
            clicks: HashMap::new(),
            music: None,
            music_gain: MUSIC_GAIN,
            click_volume: 1.0,
        })
    }

    pub(crate) fn set_paused(&mut self, paused: bool) {
        // SAFETY: the open device.
        unsafe {
            if paused { SDL_PauseAudioDevice(self.device) } else { SDL_ResumeAudioDevice(self.device) };
        }
    }

    /// Takes the requests and keeps the music ahead.
    pub(crate) fn pump(&mut self) {
        let pending = std::mem::take(&mut *requests());
        for request in pending {
            let done = match request {
                Request::Clicks(files) => {
                    self.files = files;
                    self.clicks.clear();
                    Ok(())
                }
                Request::Click(name) => self.click(name),
                Request::Music(path, repeat) => self.start_music(path, repeat),
                Request::Volume { music, clicks } => {
                    self.music_gain = MUSIC_GAIN * f32::from(music) / 100.0;
                    self.click_volume = f32::from(clicks) / 100.0;
                    self.music.iter().for_each(|m| m.stream.set_gain(self.music_gain));
                    self.clicks.values().for_each(|(stream, wav)| stream.set_gain(click_gain(self.click_volume, wav)));
                    Ok(())
                }
            };
            if let Err(error) = done {
                eprintln!("audio: {error}");
            }
        }
        if let Some(music) = &mut self.music {
            while music.stream.queued() < AHEAD {
                let until = music.end.min(music.at + AHEAD);
                if !music.stream.put(&music.wav.bytes()[music.at..until]) {
                    eprintln!("audio: {}", sdl_error());
                    self.music = None;
                    break;
                }
                music.at = if until == music.end { music.start } else { until };
            }
        }
    }

    fn click(&mut self, name: String) -> Result<(), String> {
        if !self.clicks.contains_key(&name) {
            let Some(path) = self.files.get(&name) else { return Ok(()) };
            let wav = Wav::load(path)?;
            let stream = Stream::new(self.device, &wav.spec)?;
            stream.set_gain(click_gain(self.click_volume, &wav));
            self.clicks.insert(name.clone(), (stream, wav));
        }
        let (stream, wav) = &self.clicks[&name];
        // A click starts over rather than queueing behind itself.
        // SAFETY: a live stream.
        unsafe { SDL_ClearAudioStream(stream.0) };
        if !stream.put(wav.bytes()) || !unsafe { SDL_FlushAudioStream(stream.0) } {
            return Err(sdl_error());
        }
        Ok(())
    }

    fn start_music(&mut self, path: PathBuf, repeat: Option<(u32, u32)>) -> Result<(), String> {
        if self.music.as_ref().is_some_and(|m| m.path == path) {
            return Ok(());
        }
        let wav = Wav::load(&path)?;
        let frame = wav.frame();
        let whole = wav.len - wav.len % frame;
        let (start, end) = repeat
            .map(|(start, end)| (start as usize * frame, end as usize * frame))
            .filter(|&(start, end)| start < end && end <= whole)
            .unwrap_or((0, whole));
        if end == 0 {
            return Err(format!("{}: no sound in it", path.display()));
        }
        let stream = Stream::new(self.device, &wav.spec)?;
        stream.set_gain(self.music_gain);
        self.music = Some(Music { path, stream, wav, at: 0, start, end });
        Ok(())
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.music = None;
        self.clicks.clear();
        // SAFETY: opened by open, closed once, after its streams.
        unsafe { SDL_CloseAudioDevice(self.device) };
    }
}
