import assert from "node:assert/strict";
import { test } from "node:test";
import { Window } from "happy-dom";

import { Keyboard } from "../src/components/keyboard.js";
import { move, type Dir, type NavEvent, type Rect } from "../src/nav.js";

// The home screen: the large Play tile, then Mods, Workshop, Learn and Options around it.
const rect = (x: number, y: number, width: number, height: number): Rect => ({ x, y, width, height });
const HOME = [rect(26, 46, 184, 172), rect(230, 46, 108, 84), rect(350, 46, 108, 84), rect(230, 134, 108, 84), rect(350, 134, 108, 84)];
const [PLAY, MODS, WORKSHOP, LEARN, OPTIONS] = [0, 1, 2, 3, 4];

test("the large tile and the small ones reach each other", () => {
  assert.equal(move(HOME, PLAY, "right"), MODS);
  assert.equal(move(HOME, MODS, "left"), PLAY);
  assert.equal(move(HOME, LEARN, "left"), PLAY);
  assert.equal(move(HOME, MODS, "right"), WORKSHOP);
  assert.equal(move(HOME, MODS, "down"), LEARN);
  assert.equal(move(HOME, OPTIONS, "up"), WORKSHOP);
});

test("at an edge the focus stays, and no move leaves the list", () => {
  assert.equal(move(HOME, PLAY, "left"), PLAY);
  assert.equal(move(HOME, PLAY, "up"), PLAY);
  assert.equal(move(HOME, OPTIONS, "right"), OPTIONS);
  for (let from = -1; from <= HOME.length; from++) {
    for (const dir of ["up", "down", "left", "right"] as Dir[]) {
      const to = move(HOME, from, dir);
      assert.ok(to >= 0 && to < HOME.length, `${from} ${dir} -> ${to}`);
    }
  }
});

test("a share code is typed with the pad alone", () => {
  const window = new Window();
  globalThis.document = window.document as unknown as Document;
  const results: (string | null)[] = [];
  const keyboard = new Keyboard({ lang: "en", title: "Code", max: 4, done: (value) => results.push(value) });
  const press = (...events: NavEvent[]) => events.forEach((event) => keyboard.nav(event));

  press("accept"); // 1
  press("down", "accept"); // Q
  press("right", "down", "accept"); // S
  press("up", "up", "left", "left", "accept"); // wraps to 0
  press("accept"); // the fifth character is over the limit
  press("action", "menu"); // 0 deleted, a space
  press("start");

  assert.deepEqual(results, ["1QS "]);
});

test("after typing on a real keyboard, Enter finishes", () => {
  const window = new Window();
  globalThis.document = window.document as unknown as Document;
  const results: (string | null)[] = [];
  const keyboard = new Keyboard({ lang: "en", title: "Name", max: 9, done: (value) => results.push(value) });
  for (const key of "Rx") {
    keyboard.element.dispatchEvent(new window.KeyboardEvent("keydown", { key }) as unknown as Event);
  }
  keyboard.nav("accept");
  assert.deepEqual(results, ["Rx"]);
});
