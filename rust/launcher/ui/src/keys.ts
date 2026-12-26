// What `controls.ini` calls a key: SDL's scancode name, from the key's place on the keyboard
// (`KeyboardEvent.code`), as the game reads it.

const NAMED: Record<string, string> = {
  Enter: "Return",
  Escape: "Escape",
  Backspace: "Backspace",
  Tab: "Tab",
  Space: "Space",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Quote: "'",
  Backquote: "`",
  Period: ".",
  Slash: "/",
  IntlBackslash: "NonUSBackslash",
  CapsLock: "CapsLock",
  PrintScreen: "PrintScreen",
  ScrollLock: "ScrollLock",
  Pause: "Pause",
  Insert: "Insert",
  Delete: "Delete",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  NumLock: "Numlock",
  NumpadDivide: "Keypad /",
  NumpadMultiply: "Keypad *",
  NumpadSubtract: "Keypad -",
  NumpadAdd: "Keypad +",
  NumpadEnter: "Keypad Enter",
  NumpadDecimal: "Keypad .",
  ShiftLeft: "Left Shift",
  ShiftRight: "Right Shift",
  ControlLeft: "Left Ctrl",
  ControlRight: "Right Ctrl",
  AltLeft: "Left Alt",
  AltRight: "Right Alt",
};

/** Null for a key the game's file cannot name (comma, semicolon, minus). */
export function scancodeName(code: string, windows: boolean): string | null {
  const letter = /^Key([A-Z])$/.exec(code)?.[1] ?? /^Digit([0-9])$/.exec(code)?.[1];
  if (letter) return letter;
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  const pad = /^Numpad([0-9])$/.exec(code)?.[1];
  if (pad) return `Keypad ${pad}`;
  if (code === "MetaLeft" || code === "MetaRight") {
    return `${code === "MetaLeft" ? "Left" : "Right"} ${windows ? "Windows" : "GUI"}`;
  }
  return NAMED[code] ?? null;
}

/** How a source of `controls.ini` is shown: keys by their cap, pad buttons short. */
export function sourceLabel(source: string): string {
  const shown: Record<string, string> = {
    Return: "Enter",
    Escape: "Esc",
    Up: "↑",
    Down: "↓",
    Left: "←",
    Right: "→",
    PadA: "A",
    PadB: "B",
    PadX: "X",
    PadY: "Y",
    PadBack: "Back",
    PadGuide: "Guide",
    PadStart: "Start",
    PadLeftStick: "L3",
    PadRightStick: "R3",
    PadLeftShoulder: "L1",
    PadRightShoulder: "R1",
    PadLeftTrigger: "L2",
    PadRightTrigger: "R2",
    PadDpadUp: "D-pad ↑",
    PadDpadDown: "D-pad ↓",
    PadDpadLeft: "D-pad ←",
    PadDpadRight: "D-pad →",
  };
  return shown[source] ?? source;
}
