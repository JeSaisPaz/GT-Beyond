//! The controller rules (repeating, releasing, the stick) and a virtual gamepad through SDL.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use launcher::pads::{Held, NavEvent, PadHub, PadMsg, repeat_tick, stick_direction};
use sdl3_sys::gamepad::{
    SDL_GAMEPAD_AXIS_COUNT, SDL_GAMEPAD_AXIS_LEFTY, SDL_GAMEPAD_BUTTON_COUNT, SDL_GAMEPAD_BUTTON_SOUTH,
};
use sdl3_sys::hints::{SDL_HINT_AUDIO_DRIVER, SDL_SetHint};
use sdl3_sys::joystick::{
    SDL_AttachVirtualJoystick, SDL_DetachVirtualJoystick, SDL_JOYSTICK_TYPE_GAMEPAD, SDL_OpenJoystick,
    SDL_SetJoystickVirtualAxis, SDL_SetJoystickVirtualButton, SDL_VirtualJoystickDesc,
};
use sdl3_sys::stdinc::SDL_INIT_INTERFACE;

fn ms(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}

#[test]
fn a_held_direction_repeats_after_400_ms_then_every_120() {
    let start = Instant::now();
    let mut held = Held::default();
    let mut events: Vec<NavEvent> = held.press(NavEvent::Down, start).into_iter().collect();
    for t in (10..640).step_by(10) {
        events.extend(repeat_tick(&mut held, ms(start, t)));
    }
    held.release(NavEvent::Down);
    events.extend(repeat_tick(&mut held, ms(start, 5_000)));
    // At 0, 400 and 520 ms.
    assert_eq!(events, [NavEvent::Down; 3]);
}

#[test]
fn a_face_button_never_repeats() {
    let start = Instant::now();
    let mut held = Held::default();
    assert_eq!(held.press(NavEvent::Accept, start), Some(NavEvent::Accept));
    assert_eq!(repeat_tick(&mut held, ms(start, 2_000)), []);
}

#[test]
fn inactive_pads_say_nothing_and_let_go() {
    let start = Instant::now();
    let mut held = Held::default();
    held.press(NavEvent::Down, start);
    held.set_active(false);
    assert_eq!(repeat_tick(&mut held, ms(start, 1_000)), []);
    assert_eq!(held.press(NavEvent::Accept, ms(start, 1_000)), None);
    held.set_active(true);
    // What was held when focus left does not come back by itself.
    assert_eq!(repeat_tick(&mut held, ms(start, 2_000)), []);
    assert_eq!(held.press(NavEvent::Down, ms(start, 2_000)), Some(NavEvent::Down));
}

#[test]
fn a_stick_wobbling_at_the_edge_points_once() {
    // Past the press threshold, back a little, past again: still the same press.
    let way = stick_direction(0, 20_000, None);
    assert_eq!(way, Some(NavEvent::Down));
    assert_eq!(stick_direction(0, 18_000, way), way);
    // A diagonal drift does not switch ways while the first one is held.
    assert_eq!(stick_direction(30_000, 15_000, way), way);
    assert_eq!(stick_direction(30_000, 0, way), Some(NavEvent::Right));
    assert_eq!(stick_direction(0, 12_000, way), None);
}

/// A virtual gamepad through the real SDL thread: presses arrive as menu buttons, and none do
/// while the window is not focused.
#[test]
fn a_gamepad_reaches_the_window_only_while_active() {
    // SAFETY: hints are thread-safe; no real sound from a test.
    unsafe { SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr()) };
    let (send, received) = mpsc::channel();
    let hub = PadHub::start(move |msg| {
        let _ = send.send(msg);
    })
    .unwrap();

    // SAFETY: SDL's joystick calls are thread-safe; the pad is detached before SDL quits.
    let (id, pad) = unsafe {
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        SDL_INIT_INTERFACE(&mut desc);
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        let id = SDL_AttachVirtualJoystick(&desc);
        let pad = SDL_OpenJoystick(id);
        assert!(!pad.is_null());
        (id, pad)
    };
    let next = || received.recv_timeout(Duration::from_secs(5)).expect("an event from the pad");
    while !matches!(next(), PadMsg::Connected(_)) {}

    let button = |down| unsafe { SDL_SetJoystickVirtualButton(pad, SDL_GAMEPAD_BUTTON_SOUTH.0, down) };
    button(true);
    assert!(matches!(next(), PadMsg::Nav(NavEvent::Accept)));
    button(false);
    unsafe { SDL_SetJoystickVirtualAxis(pad, SDL_GAMEPAD_AXIS_LEFTY.0, i16::MAX) };
    assert!(matches!(next(), PadMsg::Nav(NavEvent::Down)));

    hub.set_active(false);
    std::thread::sleep(Duration::from_millis(100));
    while received.try_recv().is_ok() {}
    button(true);
    assert!(received.recv_timeout(Duration::from_millis(600)).is_err(), "an inactive pad spoke");

    unsafe { SDL_DetachVirtualJoystick(id) };
}
