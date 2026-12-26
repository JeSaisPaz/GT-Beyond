//! Controllers: one thread owns SDL3, turns pads into menu events and plays the menu sound
//! ([`crate::audio`]).

use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sdl3_sys::events::{
    SDL_EVENT_GAMEPAD_ADDED, SDL_EVENT_GAMEPAD_AXIS_MOTION, SDL_EVENT_GAMEPAD_BUTTON_DOWN,
    SDL_EVENT_GAMEPAD_BUTTON_UP, SDL_EVENT_GAMEPAD_REMOVED, SDL_Event, SDL_PollEvent, SDL_WaitEventTimeout,
};
use sdl3_sys::gamepad::{
    SDL_CloseGamepad, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, SDL_GAMEPAD_AXIS_LEFTX, SDL_GAMEPAD_AXIS_LEFTY,
    SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, SDL_GAMEPAD_BUTTON_BACK, SDL_GAMEPAD_BUTTON_GUIDE, SDL_GAMEPAD_BUTTON_LEFT_STICK,
    SDL_GAMEPAD_BUTTON_RIGHT_STICK,
    SDL_GAMEPAD_BUTTON_DPAD_DOWN, SDL_GAMEPAD_BUTTON_DPAD_LEFT, SDL_GAMEPAD_BUTTON_DPAD_RIGHT,
    SDL_GAMEPAD_BUTTON_DPAD_UP, SDL_GAMEPAD_BUTTON_EAST, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER,
    SDL_GAMEPAD_BUTTON_NORTH, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, SDL_GAMEPAD_BUTTON_SOUTH,
    SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_WEST, SDL_Gamepad, SDL_GamepadButton, SDL_GetGamepadName,
    SDL_OpenGamepad,
};
use sdl3_sys::hints::{SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, SDL_HINT_NO_SIGNAL_HANDLERS, SDL_SetHint};
use sdl3_sys::init::{SDL_INIT_AUDIO, SDL_INIT_GAMEPAD, SDL_InitSubSystem, SDL_Quit};
use serde::Serialize;

use gtcore::{CoreError, Result};

use crate::audio::{Mixer, sdl_error};

const E_PADS: &str = "E_PADS";
/// A held direction repeats after this, then every `REPEAT`.
const DELAY: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(120);
/// The stick points a way past `PRESS` (of 32767) and lets go under `RELEASE`.
const PRESS: i32 = 19_660;
const RELEASE: i32 = 13_100;

/// A menu button, named after the PSP's: cross accepts, circle goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NavEvent {
    Up,
    Down,
    Left,
    Right,
    /// Cross.
    Accept,
    /// Circle.
    Back,
    /// Square.
    Action,
    /// Triangle.
    Menu,
    PageLeft,
    PageRight,
    Start,
    Select,
}

impl NavEvent {
    fn repeats(self) -> bool {
        matches!(self, Self::Up | Self::Down | Self::Left | Self::Right)
    }
}

/// What is held down, and when each held direction repeats next.
#[derive(Debug, Default)]
pub struct Held {
    inactive: bool,
    down: Vec<(NavEvent, Instant)>,
}

impl Held {
    /// A button went down: the event to act on now, if any.
    pub fn press(&mut self, nav: NavEvent, now: Instant) -> Option<NavEvent> {
        if self.inactive || self.down.iter().any(|&(held, _)| held == nav) {
            return None;
        }
        self.down.push((nav, now + DELAY));
        Some(nav)
    }

    pub fn release(&mut self, nav: NavEvent) {
        self.down.retain(|&(held, _)| held != nav);
    }

    pub fn release_all(&mut self) {
        self.down.clear();
    }

    /// While inactive nothing is pressed; turning inactive lets everything go.
    pub fn set_active(&mut self, on: bool) {
        self.inactive = !on;
        if !on {
            self.release_all();
        }
    }
}

/// The repeats due at `now` for the held directions.
pub fn repeat_tick(held: &mut Held, now: Instant) -> Vec<NavEvent> {
    let mut due = Vec::new();
    for (nav, next) in &mut held.down {
        if nav.repeats() && now >= *next {
            due.push(*nav);
            // After a stall, repeat once rather than in a burst.
            *next = (*next + REPEAT).max(now);
        }
    }
    due
}

/// The way the left stick points, given the way it pointed before (hysteresis, one axis only).
pub fn stick_direction(x: i16, y: i16, before: Option<NavEvent>) -> Option<NavEvent> {
    let (x, y) = (i32::from(x), i32::from(y));
    let along = |nav| match nav {
        NavEvent::Left => -x,
        NavEvent::Right => x,
        NavEvent::Up => -y,
        _ => y,
    };
    if let Some(nav) = before {
        if along(nav) > RELEASE {
            return before;
        }
    }
    let ways = [NavEvent::Left, NavEvent::Right, NavEvent::Up, NavEvent::Down];
    ways.into_iter().max_by_key(|&nav| along(nav)).filter(|&nav| along(nav) > PRESS)
}

fn button(code: u8) -> Option<NavEvent> {
    Some(match SDL_GamepadButton(code.into()) {
        SDL_GAMEPAD_BUTTON_SOUTH => NavEvent::Accept,
        SDL_GAMEPAD_BUTTON_EAST => NavEvent::Back,
        SDL_GAMEPAD_BUTTON_WEST => NavEvent::Action,
        SDL_GAMEPAD_BUTTON_NORTH => NavEvent::Menu,
        SDL_GAMEPAD_BUTTON_DPAD_UP => NavEvent::Up,
        SDL_GAMEPAD_BUTTON_DPAD_DOWN => NavEvent::Down,
        SDL_GAMEPAD_BUTTON_DPAD_LEFT => NavEvent::Left,
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => NavEvent::Right,
        SDL_GAMEPAD_BUTTON_LEFT_SHOULDER => NavEvent::PageLeft,
        SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER => NavEvent::PageRight,
        SDL_GAMEPAD_BUTTON_START => NavEvent::Start,
        SDL_GAMEPAD_BUTTON_BACK => NavEvent::Select,
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub enum PadMsg {
    Nav(NavEvent),
    /// The button pressed while capturing, as `controls.ini` names it.
    Button(&'static str),
    /// A controller arrived (also the ones there at start).
    Connected(String),
}

/// The running controller and sound thread; dropping it stops it.
pub struct PadHub {
    capture: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PadHub {
    /// Starts SDL on its own thread; `sink` is called on it.
    pub fn start(sink: impl Fn(PadMsg) + Send + 'static) -> Result<PadHub> {
        let active = Arc::new(AtomicBool::new(true));
        let capture = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = mpsc::channel();
        let flags = (active.clone(), stop.clone(), capture.clone());
        let thread = thread::Builder::new()
            .name("pads".into())
            .spawn(move || run(&sink, &flags.0, &flags.1, &flags.2, &ready))
            .map_err(|e| CoreError::new(E_PADS, e.to_string()))?;
        started.recv().map_err(|_| CoreError::new(E_PADS, "controller thread ended at start"))??;
        Ok(PadHub { capture, active, stop, thread: Some(thread) })
    }

    /// While on, the next button or trigger pressed is reported as [`PadMsg::Button`] instead
    /// of as a menu event, and capturing ends.
    pub fn capture(&self, on: bool) {
        self.capture.store(on, Ordering::Relaxed);
    }

    /// Off while the window is not focused: no events, held buttons let go, sound paused.
    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
    }
}

impl Drop for PadHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // A panic on that thread has already been printed.
            let _ = thread.join();
        }
    }
}

/// What `controls.ini` calls a pad button.
fn source_name(code: u8) -> Option<&'static str> {
    Some(match SDL_GamepadButton(code.into()) {
        SDL_GAMEPAD_BUTTON_SOUTH => "PadA",
        SDL_GAMEPAD_BUTTON_EAST => "PadB",
        SDL_GAMEPAD_BUTTON_WEST => "PadX",
        SDL_GAMEPAD_BUTTON_NORTH => "PadY",
        SDL_GAMEPAD_BUTTON_BACK => "PadBack",
        SDL_GAMEPAD_BUTTON_GUIDE => "PadGuide",
        SDL_GAMEPAD_BUTTON_START => "PadStart",
        SDL_GAMEPAD_BUTTON_LEFT_STICK => "PadLeftStick",
        SDL_GAMEPAD_BUTTON_RIGHT_STICK => "PadRightStick",
        SDL_GAMEPAD_BUTTON_LEFT_SHOULDER => "PadLeftShoulder",
        SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER => "PadRightShoulder",
        SDL_GAMEPAD_BUTTON_DPAD_UP => "PadDpadUp",
        SDL_GAMEPAD_BUTTON_DPAD_DOWN => "PadDpadDown",
        SDL_GAMEPAD_BUTTON_DPAD_LEFT => "PadDpadLeft",
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => "PadDpadRight",
        _ => return None,
    })
}

fn run(
    sink: &dyn Fn(PadMsg),
    active: &AtomicBool,
    stop: &AtomicBool,
    capture: &AtomicBool,
    ready: &mpsc::Sender<Result<()>>,
) {
    // SAFETY: SDL is used by this thread only, and quit before it ends.
    let gamepads = unsafe {
        // Ending the process stays the system's: SDL would turn SIGINT and SIGTERM into events.
        SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, c"1".as_ptr());
        // Without a window of its own SDL would drop events; the hub's own switch follows focus.
        SDL_SetHint(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, c"1".as_ptr());
        SDL_InitSubSystem(SDL_INIT_GAMEPAD)
    };
    if !gamepads {
        let _ = ready.send(Err(CoreError::new(E_PADS, sdl_error())));
        return;
    }
    // SAFETY: as above. No sound is not fatal: the launcher works silent.
    let mut mixer = unsafe { SDL_InitSubSystem(SDL_INIT_AUDIO) }
        .then(Mixer::open)
        .unwrap_or_else(|| Err(sdl_error()))
        .map_err(|error| eprintln!("pads: no menu sound: {error}"))
        .ok();
    let _ = ready.send(Ok(()));

    let mut held = Held::default();
    let mut stick = ([0i16; 2], None);
    let mut open: HashMap<u32, *mut SDL_Gamepad> = HashMap::new();
    let mut was_active = true;
    while !stop.load(Ordering::Relaxed) {
        let on = active.load(Ordering::Relaxed);
        if on != was_active {
            was_active = on;
            held.set_active(on);
            stick.1 = None;
            if let Some(mixer) = &mut mixer {
                mixer.set_paused(!on);
            }
        }
        let mut event = SDL_Event::default();
        // SAFETY: SDL writes a whole event; each union field is read only for its own type.
        while unsafe { SDL_PollEvent(&mut event) } {
            let kind = unsafe { event.r#type };
            let now = Instant::now();
            if kind == SDL_EVENT_GAMEPAD_ADDED.0 {
                let id = unsafe { event.gdevice.which };
                let pad = unsafe { SDL_OpenGamepad(id) };
                if !pad.is_null() {
                    open.insert(id.0, pad);
                    // SAFETY: an open pad's name is NUL-terminated or null.
                    sink(PadMsg::Connected(name(unsafe { SDL_GetGamepadName(pad) })));
                }
            } else if kind == SDL_EVENT_GAMEPAD_REMOVED.0 {
                if let Some(pad) = open.remove(&unsafe { event.gdevice.which }.0) {
                    unsafe { SDL_CloseGamepad(pad) };
                    held.release_all();
                    stick.1 = None;
                }
            } else if kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN.0 {
                let code = unsafe { event.gbutton.button };
                if on && capture.load(Ordering::Relaxed) {
                    if let Some(source) = source_name(code) {
                        capture.store(false, Ordering::Relaxed);
                        sink(PadMsg::Button(source));
                    }
                } else if let Some(nav) = button(code).and_then(|nav| held.press(nav, now)) {
                    sink(PadMsg::Nav(nav));
                }
            } else if kind == SDL_EVENT_GAMEPAD_BUTTON_UP.0 {
                if let Some(nav) = button(unsafe { event.gbutton.button }) {
                    held.release(nav);
                }
            } else if kind == SDL_EVENT_GAMEPAD_AXIS_MOTION.0 {
                let (axis, value) = unsafe { (i32::from(event.gaxis.axis), event.gaxis.value) };
                let trigger = if axis == SDL_GAMEPAD_AXIS_LEFT_TRIGGER.0 {
                    Some("PadLeftTrigger")
                } else if axis == SDL_GAMEPAD_AXIS_RIGHT_TRIGGER.0 {
                    Some("PadRightTrigger")
                } else {
                    None
                };
                if let Some(source) = trigger.filter(|_| on && i32::from(value) > PRESS) {
                    if capture.swap(false, Ordering::Relaxed) {
                        sink(PadMsg::Button(source));
                    }
                }
                if axis == SDL_GAMEPAD_AXIS_LEFTX.0 {
                    stick.0[0] = value;
                } else if axis == SDL_GAMEPAD_AXIS_LEFTY.0 {
                    stick.0[1] = value;
                } else {
                    continue;
                }
                let way = stick_direction(stick.0[0], stick.0[1], stick.1);
                if way != stick.1 {
                    if let Some(old) = stick.1 {
                        held.release(old);
                    }
                    stick.1 = way;
                    if let Some(nav) = way.and_then(|nav| held.press(nav, now)) {
                        sink(PadMsg::Nav(nav));
                    }
                }
            }
        }
        for nav in repeat_tick(&mut held, Instant::now()) {
            sink(PadMsg::Nav(nav));
        }
        if let Some(mixer) = &mut mixer {
            mixer.pump();
        }
        // SAFETY: a null event only waits.
        unsafe { SDL_WaitEventTimeout(std::ptr::null_mut(), 10) };
    }
    drop(mixer);
    for pad in open.into_values() {
        // SAFETY: opened above and closed once.
        unsafe { SDL_CloseGamepad(pad) };
    }
    // SAFETY: nothing of SDL is used after this.
    unsafe { SDL_Quit() };
}

fn name(raw: *const c_char) -> String {
    if raw.is_null() {
        return String::new();
    }
    // SAFETY: SDL's NUL-terminated string, copied at once.
    unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned()
}
