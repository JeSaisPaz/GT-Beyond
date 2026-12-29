import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { scancodeName, sourceLabel } from "../src/keys.js";

// What controls.ini may hold: gtcore's list of the names the game reads.
const controls = readFileSync(new URL("../../../../gtcore/src/controls.rs", import.meta.url), "utf8");
const names = /KEY_NAMES: &str = "([^"]+)"/
  .exec(controls)![1]!
  .replace(/\\\n\s*/g, "")
  .replaceAll("\\\\", "\\")
  .split(";");
const pads = [.../PAD_NAMES: [^=]+= \[([^\]]+)\]/.exec(controls)![1]!.matchAll(/"(\w+)"/g)].map((m) => m[1]!);

const range = (prefix: string, items: Iterable<string | number>) => [...items].map((item) => `${prefix}${item}`);
/** `KeyboardEvent.code` of a keyboard's keys. */
const CODES = [
  ...range("Key", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
  ...range("Digit", "0123456789"),
  ...range("Numpad", "0123456789"),
  ...range("Numpad", ["Divide", "Multiply", "Subtract", "Add", "Enter", "Decimal"]),
  ...range("F", Array.from({ length: 24 }, (_, i) => i + 1)),
  ...range("Arrow", ["Up", "Down", "Left", "Right"]),
  ...["Shift", "Control", "Alt", "Bracket"].flatMap((key) => [`${key}Left`, `${key}Right`]),
  ..."Enter Escape Backspace Tab Space Equal Backslash Quote Backquote Period Slash IntlBackslash CapsLock".split(" "),
  ..."PrintScreen ScrollLock Pause Insert Delete Home End PageUp PageDown NumLock".split(" "),
];

test("every key has a name the game reads, each its own", () => {
  const given = CODES.map((code) => scancodeName(code, false));
  assert.deepEqual(CODES.filter((_, i) => !names.includes(given[i] ?? "")), []);
  assert.equal(new Set(given).size, CODES.length);
  assert.deepEqual(["MetaLeft", "MetaRight"].map((code) => scancodeName(code, true)), ["Left Windows", "Right Windows"]);
  assert.deepEqual(["MetaLeft", "MetaRight"].map((code) => scancodeName(code, false)), ["Left GUI", "Right GUI"]);
  // The file parts names with the first two and reads the third as nothing.
  for (const code of ["Comma", "Semicolon", "Minus", "F25", "Lang1"]) assert.equal(scancodeName(code, false), null, code);
});

test("each pad button is shown by a short word of its own, a key by its cap", () => {
  const shown = pads.map(sourceLabel);
  assert.equal(pads.length, 17);
  assert.deepEqual(shown.filter((label) => label.startsWith("Pad")), []);
  assert.equal(new Set(shown).size, pads.length);
  assert.deepEqual(["Return", "Escape", "Up", "Keypad 1"].map(sourceLabel), ["Enter", "Esc", "↑", "Keypad 1"]);
});
