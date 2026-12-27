// Task 8's screens on a small DOM: hostile text stays text, the two views agree, and a pad
// alone reaches every action.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { Window } from "happy-dom";

import { renderCard } from "../src/components/card.js";
import { addStrings } from "../src/i18n.js";
import type { ModCard } from "../src/ipc.js";
import { dispatch, type NavEvent } from "../src/nav.js";

const read = (file: string): string => readFileSync(new URL(`../../${file}`, import.meta.url), "utf8");

const window = new Window();
const document = window.document as unknown as Document;
const clickTargets: EventTarget[] = [];
const listen = window.EventTarget.prototype.addEventListener;
window.EventTarget.prototype.addEventListener = function (this: object, type: string, ...rest: unknown[]) {
  if (type === "click") clickTargets.push(this as EventTarget);
  return (listen as (...a: unknown[]) => void).call(this, type, ...rest);
} as typeof listen;

// No layout engine: buttons stand in one column in the order they are written, hidden ones
// nowhere.
const element = window.HTMLElement.prototype as unknown as HTMLElement;
element.getClientRects = function (this: HTMLElement) {
  return (this.closest("[hidden]") ? [] : [1]) as unknown as DOMRectList;
};
element.getBoundingClientRect = function (this: HTMLElement) {
  const at = [...document.querySelectorAll("*")].indexOf(this);
  return { x: 0, y: at * 10, width: 100, height: 8 } as DOMRect;
};

const calls: [string, Record<string, unknown> | undefined][] = [];
let answers: Record<string, (args: Record<string, unknown>) => unknown> = {};
const went: string[] = [];
/** The screen's ears, by event. */
const heard: Record<string, (event: { payload: string }) => void> = {};
const globals: Record<string, unknown> = {
  window,
  document,
  navigator: { languages: ["en"] },
  location: { replace: (to: string) => went.push(to), search: "" },
  sessionStorage: new window.Storage(),
  localStorage: new window.Storage(),
  HTMLTextAreaElement: window.HTMLTextAreaElement,
  URLSearchParams,
  fetch: async (url: string) => ({ json: async () => JSON.parse(read(url.slice(1))) }),
};
for (const [name, value] of Object.entries(globals)) {
  Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
}
Object.assign(window, {
  __TAURI__: {
    core: {
      invoke: async (command: string, args?: Record<string, unknown>) => {
        calls.push([command, args]);
        return answers[command]?.(args ?? {});
      },
      convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
    },
    event: {
      listen: async (name: string, handler: (event: { payload: string }) => void) => {
        heard[name] = handler;
        return () => {};
      },
    },
  },
});

/** Lets the screen's pending answers and redraws finish. */
async function settle(): Promise<void> {
  for (let i = 0; i < 20; i++) {
    const { promise, resolve } = Promise.withResolvers<void>();
    setImmediate(resolve);
    await promise;
  }
}
const called = (command: string): (Record<string, unknown> | undefined)[] =>
  calls.filter(([name]) => name === command).map(([, args]) => args);
const focused = (): HTMLElement => document.activeElement as HTMLElement;

async function press(...events: NavEvent[]): Promise<void> {
  for (const event of events) {
    dispatch(event);
    await settle();
  }
}

/** Up and down, starting at the focused button, reach every button of `root` that shows. */
async function reachesAll(root: Element): Promise<void> {
  const seen = new Set<Element>();
  for (const direction of ["up", "down"] as const) {
    for (let i = 0; i < 60; i++) {
      seen.add(focused());
      await press(direction);
    }
  }
  // Compared as markup: a failed comparison of elements would print the whole document.
  const markup = (buttons: Iterable<Element>) => [...buttons].map((b) => b.outerHTML).sort();
  assert.deepEqual(markup([...seen].filter((e) => root.contains(e))), markup(shown(root)));
}

const shown = (root: ParentNode): Element[] => [...root.querySelectorAll("button")].filter((b) => !b.closest("[hidden]"));

/** Focus the button, with the pad's directions only. */
async function goTo(match: (button: HTMLElement) => boolean): Promise<void> {
  for (const direction of ["up", "down"] as const) {
    for (let i = 0; i < 60 && !match(focused()); i++) await press(direction);
  }
  assert.ok(match(focused()), "the pad cannot reach it");
}

/** `again`: something new for a screen that was open before, which starts only when it is loaded. */
async function open(page: string, again = ""): Promise<void> {
  // The first screen's page is the window's own.
  const html = read(page === "first" ? "index.html" : `${page}.html`);
  document.body.innerHTML = html.slice(html.indexOf(">", html.indexOf("<body")) + 1, html.indexOf("</body>"));
  delete document.body.dataset.ready;
  clickTargets.length = 0;
  calls.length = 0;
  answers = { shell_info: () => ({ version: "0.1.0", lang: "en", art: [] }), ...answers };
  // Not a static import: a screen starts when loaded, so it must wait for its page and its Rust.
  await import(`../src/screens/${page}.js${again}`);
  await settle();
  assert.equal(document.body.dataset.ready, "true");
  // Whatever answers a click is a button, which the pad reaches, or a button hint, which is one.
  for (const target of clickTargets) {
    const node = target as unknown as HTMLElement;
    if (node === (document as unknown)) continue;
    assert.ok(node.tagName === "BUTTON" || node.closest("[data-hints], [data-hints-files]"), node.outerHTML);
  }
}

const card = (over: Partial<ModCard>): ModCard => ({
  id: "a",
  name: "A mod",
  version: "1.0.0",
  icon: false,
  enabled: false,
  unsafe: false,
  enhancement: false,
  permissions: [],
  areas: [],
  warnings: [],
  ...over,
});

const HOSTILE = "<img src=x onerror=alert(1)>";

test("hostile_name_is_text", () => {
  addStrings("en", JSON.parse(read("locales/en.json")));
  for (const view of ["grid", "list"] as const) {
    const plain = renderCard(card({ warnings: [{ key: "mods.warn.clash", other: "B" }] }), view, "en");
    const hostile = renderCard(
      card({ name: HOSTILE, version: HOSTILE, warnings: [{ key: "mods.warn.clash", other: HOSTILE }] }),
      view,
      "en",
    );
    assert.equal(hostile.querySelector(".card-name")!.textContent, HOSTILE);
    assert.ok(hostile.querySelector(".card-warning")!.textContent!.includes(HOSTILE));
    assert.equal(hostile.querySelectorAll("*").length, plain.querySelectorAll("*").length);
    assert.equal(hostile.querySelector("img"), null);
  }
});

test("the page runs no inline script", () => {
  const csp: string = JSON.parse(read("../tauri.conf.json")).app.security.csp;
  assert.match(csp, /default-src 'self'/);
  assert.doesNotMatch(csp, /unsafe-inline|unsafe-eval/);
  const pages = readdirSync(new URL("../../", import.meta.url)).filter((f) => f.endsWith(".html"));
  assert.ok(pages.includes("mods.html"));
  for (const page of pages) {
    const html = read(page);
    assert.doesNotMatch(html, /<script(?![^>]*\ssrc=)[^>]*>/, page);
    assert.doesNotMatch(html, /\son\w+\s*=/, page);
  }
});

test("grid and list show the same names, switches and warnings", () => {
  const mods = [
    card({ name: "One", enabled: true, unsafe: true, warnings: [{ key: "mods.warn.unsafe", other: null }] }),
    card({ id: "b", name: "Two", warnings: [{ key: "mods.warn.missing", other: "c" }] }),
    card({ id: "", name: "junk", version: "", warnings: [{ key: "mods.warn.broken", other: "bad" }] }),
  ];
  const view = (kind: "grid" | "list") =>
    mods.map((mod) => {
      const button = renderCard(mod, kind, "en");
      const text = (selector: string) => [...button.querySelectorAll(selector)].map((e) => e.textContent);
      return [text(".card-name"), text(".card-switch"), text(".badge"), text(".card-warning"), button.getAttribute("aria-pressed")];
    });
  assert.deepEqual(view("grid"), view("list"));
  assert.deepEqual(view("grid")[2]![1], [], "a broken folder has no switch");
});

const MODS = [
  card({ name: "One", enabled: true, warnings: [{ key: "mods.warn.permission", other: null }] }),
  card({ id: "b", name: "Two" }),
];
const PRESETS = {
  active: "p",
  presets: [
    { id: "vanilla", name: "Vanilla", locked: true, mods: 0 },
    { id: "p", name: "Mine", locked: false, mods: 1 },
  ],
};

test("the mods screen is worked with the pad alone", async () => {
  let approved = false;
  answers = {
    list_presets: () => PRESETS,
    list_mods: () => MODS,
    clashes: () => [],
    set_enabled: ({ id, enabled }) =>
      id === "a" && enabled && !approved
        ? { also: [], prompt: { mod_id: "a", name: "One", permissions: ["fs"], unsafe: true, enhancement: false } }
        : { also: [], prompt: null },
    answer_permission: () => {
      approved = true;
    },
  };
  await open("mods");
  await reachesAll(document.body);

  await goTo((b) => b.dataset.id === "b");
  await press("accept");
  assert.deepEqual(called("set_enabled").at(-1), { id: "b", enabled: true });

  await goTo((b) => b.dataset.id === "a");
  await press("page_right");
  assert.deepEqual(called("move_mod").at(-1), { id: "a", delta: 1 });
  await press("page_left");
  assert.deepEqual(called("move_mod").at(-1), { id: "a", delta: -1 });
  await press("accept");
  assert.deepEqual(called("set_enabled").at(-1), { id: "a", enabled: false });
  // The buttons under a card are for that card, however the pad got to them.
  await goTo((b) => b.dataset.key === "mods.later");
  await press("accept");
  assert.deepEqual(called("move_mod").at(-1), { id: "a", delta: 1 });

  await press("action");
  assert.equal(document.querySelector("[data-mods]")!.className, "cards cards-list");

  // Triangle asks for the permission; the dialog is answered with the pad.
  await goTo((b) => b.dataset.id === "a");
  await press("menu");
  const dialog = document.querySelector("dialog.ask")!;
  assert.ok(dialog.textContent!.includes("Read and write files"));
  await reachesAll(dialog);
  await goTo((b) => b.dataset.key === "perm.allow");
  await press("accept");
  assert.deepEqual(called("answer_permission"), [{ id: "a", accept: true }]);
  assert.equal(document.querySelector("dialog"), null);

  await press("start");
  assert.equal(went.at(-1), "/presets.html");
  await press("back");
  assert.equal(went.at(-1), "/home.html");
});

test("a clash is shown with both names and either can be turned off", async () => {
  let off = false;
  answers = {
    list_presets: () => PRESETS,
    list_mods: () => MODS,
    clashes: () =>
      off ? [] : [{ first: { id: "a", name: "One" }, second: { id: "b", name: "Two" }, kind: "row", what: "CAR 7" }],
    set_enabled: () => {
      off = true;
      return { also: [], prompt: null };
    },
  };
  await goTo((b) => b.dataset.id === "a");
  await press("action");
  await goTo((b) => b.matches("[data-clashes]"));
  await press("accept");
  const dialog = document.querySelector("dialog.ask")!;
  assert.ok(dialog.textContent!.includes("One and Two both change CAR 7."), dialog.textContent!);
  const labels = shown(dialog).map((b) => b.textContent);
  assert.deepEqual(labels, ["Turn off One", "Turn off Two"]);
  await goTo((b) => b.textContent === "Turn off Two");
  await press("accept");
  assert.deepEqual(called("set_enabled").at(-1), { id: "b", enabled: false });
  assert.equal(document.querySelector("dialog"), null);
});

test("the presets screen is worked with the pad alone, and lists what a code lacks", async () => {
  answers = {
    list_presets: () => PRESETS,
    preview_code: () => [
      { id: "here", version: "1.0.0", download: false, available: true },
      { id: "gone", version: "2.0.0", download: false, available: false },
    ],
  };
  await open("presets");
  await goTo((b) => b.dataset.id === "p");
  await reachesAll(document.body);
  // Delete is for the preset in use, not for whichever row was crossed last.
  await goTo((b) => b.matches("[data-delete]"));
  await press("accept");
  assert.ok(document.querySelector("dialog.ask")!.textContent!.includes("Mine"));
  await press("back");
  assert.deepEqual(called("delete_preset"), []);
  await goTo((b) => b.dataset.id === "vanilla");
  await press("accept");
  assert.deepEqual(called("select_preset").at(-1), { id: "vanilla" });

  await goTo((b) => b.matches("[data-paste]"));
  await press("accept");
  // Pasted into the on-screen keyboard, then done.
  const paste = new window.Event("paste", { bubbles: true });
  Object.assign(paste, { clipboardData: { getData: () => "GTB1-AB\nCD\n" } });
  focused().dispatchEvent(paste as unknown as Event);
  await press("start");
  assert.deepEqual(called("preview_code"), [{ code: "GTB1-ABCD" }]);
  const dialog = document.querySelector("dialog.ask")!;
  assert.ok(dialog.textContent!.includes("gone 2.0.0: not available"), dialog.textContent!);
  assert.deepEqual(shown(dialog).map((b) => b.textContent), ["Close"]);
  await press("accept");
  assert.deepEqual(called("apply_code"), [], "nothing is installed");

  // With a controller there is no Copy: the web view refuses the clipboard without a key or a click.
  answers.share_code = () => "GTB1-XY";
  await goTo((b) => b.matches("[data-share]"));
  await press("accept");
  assert.deepEqual(shown(document.querySelector("dialog.ask")!).map((b) => b.textContent), ["Copy", "Close"]);
  await press("back");
  heard.nav!({ payload: "accept" });
  await settle();
  const code = document.querySelector("dialog.ask")!;
  assert.ok(code.textContent!.includes("GTB1-XY"));
  assert.deepEqual(shown(code).map((b) => b.textContent), ["Close"]);
  await press("back");
});

test("the build after an update says so; a first start's build keeps its words", async () => {
  const words = async (updating: boolean, again: string): Promise<(string | null)[]> => {
    answers = {
      setup_state: () => ({ schema: "gt.setup.v1", stage: "build", iso: null, updating }),
      show_cars: () => [],
      start_build: () => new Promise(() => {}),
    };
    await open("first", again);
    assert.equal(called("start_build").length, 1);
    return [".step", "[data-show] h1", "[data-show] .need"].map((at) => document.querySelector(at)!.textContent);
  };
  assert.deepEqual(await words(false, "?new"), [
    "First start",
    "Building your game",
    "This happens once. You can close GT Beyond at any time: the next start carries on.",
  ]);
  assert.deepEqual(await words(true, "?updated"), [
    "Update",
    "Updating GT Beyond",
    "This takes a few minutes. Your saves, settings and mods stay.",
  ]);
});

test("the save import is confirmed before anything is copied", async () => {
  answers = {
    list_presets: () => PRESETS,
    list_dir: () => ({ path: "/saves", entries: [] }),
    find_saves: () => ["UCES01245-GAMEDAT"],
    import_saves: () => 1,
  };
  await open("import");
  await goTo((b) => b.matches("[data-choose]"));
  await press("accept");
  assert.ok(document.querySelector("[data-hints-files]")!.textContent!.includes("Up a folder"));
  await goTo((b) => b.dataset.kind === "here");
  await press("accept");
  const dialog = document.querySelector("dialog.ask")!;
  assert.ok(dialog.textContent!.includes("Import into Mine") && dialog.textContent!.includes("UCES01245-GAMEDAT"));
  assert.deepEqual(called("import_saves"), []);
  await goTo((b) => b.dataset.key === "import.confirm");
  await press("accept");
  assert.deepEqual(called("import_saves"), [{ dir: "/saves" }]);
  assert.ok(document.querySelector("[data-status]")!.textContent!.includes("1"));
});

test("play tells what the update did, asks about a held one and sends a clash to the mods", async () => {
  Object.assign(document, { fonts: { ready: Promise.resolve() } });
  // The clock of the home screen would keep the test running.
  Object.assign(globalThis, { setInterval: () => 0 });
  const held = { mod_id: "h", name: "Hook", permissions: ["fs"], unsafe: true, enhancement: false };
  const update = { updated: ["grip"], kept_old: [["hud", {}]], held: [held], ask: held, failed: [], offline: false };
  answers = {
    shell_info: () => ({ version: "1", lang: "en", art: [] }),
    home_car: () => ({ code: "a_1", name: "Honda A '01", maker: "Honda", drawn: false }),
    play: () => ({ result: "crashed", status: "exit status: 3", message: "the game's font files are missing", log: "/d/logs/play.log", mods: [], update }),
  };
  await open("home");
  // The disc's small picture stands on the tray until the game has drawn the car.
  const onTray = () => document.querySelector<HTMLImageElement>(".gtile-play .icon")!;
  assert.equal(onTray().getAttribute("src"), "car://localhost/a_1");
  heard["car-drawn"]!({ payload: "b_2" });
  await settle();
  assert.equal(onTray().getAttribute("src"), "car://localhost/a_1", "another car's drawing");
  heard["car-drawn"]!({ payload: "a_1" });
  await settle();
  assert.equal(onTray().getAttribute("src"), "car://localhost/a_1.big");
  await goTo((b) => b.matches(".car-choice"));
  assert.ok(focused().textContent!.includes("Honda A '01"));
  await press("accept");
  assert.equal(went.at(-1), "/cars.html");
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  const crash = document.querySelector("dialog.ask")!;
  assert.ok(crash.textContent!.includes("Exit code 3") && crash.textContent!.includes("font files are missing"));
  await goTo((b) => b.dataset.key === "close");
  await press("accept");
  const ask = document.querySelector("dialog.ask")!;
  assert.ok(ask.textContent!.includes("Hook"), ask.textContent!);
  await goTo((b) => b.dataset.key === "perm.allow");
  await press("accept");
  assert.deepEqual(called("answer_permission"), [{ id: "h", accept: true }]);
  const news = document.querySelector("[data-ticker]")!.textContent!;
  assert.ok(news.includes("hud"), news);

  // Without a graphics driver the reason is said in words, not as a crash with its exit code.
  answers.play = () => ({ result: "no_graphics", log: "/d/logs/play.log" });
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  const noGraphics = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(noGraphics.includes("graphics driver") && !noGraphics.includes("Exit code"), noGraphics);
  await goTo((b) => b.dataset.key === "close");
  await press("accept");

  // With mods loaded, the crash names them all and offers the same save without them.
  answers.play = () => ({ result: "crashed", status: "exit status: 3", log: "/d/logs/play.log", mods: ["Grip", "Hook"] });
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  assert.ok(document.querySelector("dialog.ask")!.textContent!.includes("Grip, Hook"));
  await goTo((b) => b.dataset.key === "play.withoutMods");
  await press("accept");
  assert.deepEqual(called("play").slice(-2), [{ withoutMods: false }, { withoutMods: true }]);
  await goTo((b) => b.dataset.key === "close");
  await press("accept");

  answers.play = () => Promise.reject({ code: "E_CONFLICT", message: "a conflicts with b" });
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  assert.equal(went.at(-1), "/mods.html");
});

test("a lesson's editor is reached, written in and left with the keys alone", async () => {
  answers = { shell_info: () => ({ version: "1", lang: "en", art: [] }), lesson_medals: () => ({}) };
  await open("learn");
  await goTo((b) => b.dataset.lesson === "pay");
  await press("accept");
  const editor = document.querySelector<HTMLTextAreaElement>("textarea.editor")!;
  await goTo((e) => e === editor);
  assert.ok(editor.readOnly);
  await press("accept");
  assert.ok(!editor.readOnly);
  // Written in, the arrows are the editor's own: the screens do not hear them.
  editor.dispatchEvent(new window.KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }) as unknown as Event);
  await settle();
  assert.ok(focused() === editor);
  await press("back");
  assert.ok(editor.readOnly && focused() === editor);
  await press("down");
  assert.equal(focused().dataset.id, "learn.check");
  await press("back");
  assert.equal(focused().dataset.lesson, "pay");
});

const SERVER_TEXT = '<img src=x onerror="alert(1)">';
const remote = (over: object) => ({
  id: "cup",
  name: SERVER_TEXT,
  author: "<b>kaz</b>",
  summary: "<script>x()</script>",
  latest_version: "1.0.0",
  unsafe: false,
  enhancement: false,
  permissions: ["fs"],
  installed: null,
  update: false,
  ...over,
});

test("the workshop is worked with the pad alone and the server's words stay text", async () => {
  let installed = false;
  let account: string | null = null;
  const sent = () => ({ id: "cup", name: SERVER_TEXT, version: "1.0.0", review_state: "rejected", review_reason: SERVER_TEXT, pulled: false });
  answers = {
    workshop_search: () => ({ mods: [remote({ installed: installed ? "1.0.0" : null })], page: 1, per_page: 1, total: 2 }),
    workshop_mod: () => remote({ installed: installed ? "1.0.0" : null }),
    workshop_icon: () => new ArrayBuffer(0),
    // One word this GT Beyond does not know is left out.
    workshop_plan: () => [{ id: "cup", name: "Cup", version: "1.0.0", areas: ["career", "physics", "from_the_future"] }],
    workshop_install: () => {
      installed = true;
      return { added: [{ id: "cup", name: "Cup" }], prompt: { mod_id: "cup", name: "Cup", permissions: ["fs"], unsafe: false } };
    },
    workshop_account: () => account,
    workshop_sign_in: () => (account = "kaz"),
    workshop_mine: () => [sent()],
    list_dir: () => ({ path: "/mods", entries: [] }),
    workshop_publish: () => ({ id: "cup", version: "1.1.0", review_state: "pending", review_reason: null }),
  };
  await open("workshop");
  await reachesAll(document.body);
  const injected = () => document.querySelectorAll("main img[onerror], main script, main b").length;
  assert.equal(injected(), 0);
  assert.equal(document.querySelector("[data-mods] .card-name")!.textContent, SERVER_TEXT);

  await press("page_right");
  assert.deepEqual(called("workshop_search").at(-1), { query: "", page: 2 });

  await goTo((b) => b.dataset.id === "cup");
  await press("accept");
  assert.equal(injected(), 0);
  assert.ok(document.querySelector("[data-page]")!.textContent!.includes("<script>x()</script>"));
  await reachesAll(document.body);
  // What it changes is said before anything is added; "Cancel" adds nothing.
  await goTo((b) => b.dataset.key === "workshop.install");
  await press("accept");
  const told = () => document.querySelector("dialog")!.textContent!;
  assert.ok(told().includes("Changes your credits and career") && told().includes("Changes how cars drive"), told());
  assert.ok(!told().includes("from_the_future"), told());
  await goTo((b) => b.dataset.key === "work.cancel");
  await press("accept");
  assert.equal(called("workshop_install").length, 0);
  await goTo((b) => b.dataset.key === "workshop.install");
  await press("accept");
  await goTo((b) => !!b.closest("dialog") && b.dataset.key === "workshop.install");
  await press("accept");
  // "No" to what it asks turns off what was just added.
  await goTo((b) => b.dataset.key === "perm.deny");
  await press("accept");
  assert.deepEqual(called("set_enabled").at(-1), { id: "cup", enabled: false });
  // Back closes the page first, then leaves.
  const before = went.length;
  await press("back");
  assert.equal(went.length, before);
  assert.ok(!document.querySelector<HTMLElement>("[data-list]")!.hidden);

  await goTo((b) => b.matches("[data-publish]"));
  await press("accept");
  await goTo((b) => b.matches("[data-signin]"));
  await press("accept");
  await reachesAll(document.body);
  assert.equal(injected(), 0);
  assert.ok(document.querySelector("[data-mine]")!.textContent!.includes(`Turned down: ${SERVER_TEXT}`));
  await goTo((b) => b.matches("[data-folder]"));
  await press("accept");
  await goTo((b) => b.dataset.kind === "here");
  await press("accept");
  await goTo((b) => b.dataset.key === "workshop.send");
  await press("accept");
  assert.deepEqual(called("workshop_publish"), [{ folder: "/mods" }]);
  assert.ok(document.querySelector("[data-status]")!.textContent!.includes("Waiting for review"));

  // Without a server: one sentence, and a mod file can still be installed.
  answers.workshop_search = () => Promise.reject({ code: "E_NO_SERVER", message: "none" });
  answers.workshop_install_file = () => ({ id: "f", name: "File" });
  answers.set_enabled = () => ({ also: [], prompt: null });
  answers.list_dir = () => ({ path: "/d", entries: [{ name: "f.gtmod", path: "/d/f.gtmod", kind: "file", size: 9 }] });
  await goTo((b) => b.matches("[data-browse]"));
  await press("accept");
  assert.equal(document.querySelector("[data-note]")!.textContent, "No mod server is set. Check Options, Help.");
  await press("menu");
  assert.deepEqual(called("list_dir").at(-1), { path: "", pack: false, mods: true });
  await goTo((b) => b.dataset.kind === "file");
  await press("accept");
  assert.deepEqual(called("workshop_install_file"), [{ path: "/d/f.gtmod" }]);
  assert.deepEqual(called("set_enabled").at(-1), { id: "f", enabled: true });
});

test("an update that changes more waits for a yes, and a mod too new offers the newer GT Beyond", async () => {
  const report = (over: object) => ({ updated: [], kept_old: [], failed: [], ask: null, widened: [], offline: false, ...over });
  const wider = { id: "cup", name: "Cup", version: "1.1.0", areas: ["physics"] };
  answers = {
    workshop_search: () => ({ mods: [remote({ installed: "1.0.0", update: true, areas: ["races"] })], page: 1, per_page: 20, total: 1 }),
    workshop_mod: () => remote({ installed: "1.0.0", update: true, areas: ["races"] }),
    workshop_icon: () => new ArrayBuffer(0),
    workshop_update: (args) => ((args.accept as unknown[]).length ? report({ updated: ["cup"] }) : report({ widened: [wider] })),
    update_page: () => null,
  };
  await open("workshop", "?wider");
  assert.equal(document.querySelector("[data-mods] .card-areas")!.textContent, "Starts races of its own");
  await goTo((b) => b.dataset.id === "cup");
  await press("accept");
  await goTo((b) => b.dataset.key === "workshop.update");
  await press("accept");
  assert.ok(document.querySelector("dialog")!.textContent!.includes("Changes how cars drive"));
  await goTo((b) => b.dataset.key === "widen.later");
  await press("accept");
  assert.deepEqual(called("workshop_update"), [{ accept: [] }]);
  await goTo((b) => b.dataset.key === "workshop.update");
  await press("accept");
  await goTo((b) => !!b.closest("dialog") && b.dataset.key === "workshop.update");
  await press("accept");
  assert.deepEqual(called("workshop_update").at(-1), { accept: [["cup", "1.1.0"]] });
  assert.ok(document.querySelector("[data-status]")!.textContent!.includes("cup"));

  answers.workshop_update = () => Promise.reject({ code: "E_API_INCOMPATIBLE", message: "mod 'cup' requires api '^1.2', host api is 1.1.0" });
  await goTo((b) => b.dataset.key === "workshop.update");
  await press("accept");
  const refused = document.querySelector("dialog")!.textContent!;
  assert.ok(refused.includes("1.2") && refused.includes("1.1.0"), refused);
  await goTo((b) => b.dataset.key === "mods.update_app");
  await press("accept");
  assert.equal(called("update_page").length, 1);
});

test("a car is found by maker and by words, and chosen with the pad alone", async () => {
  const car = (code: string, name: string, maker: string) => ({ code, name, maker });
  answers = {
    cars: () => [
      car("a_1", "Honda NSX '91", "Honda"),
      car("b_2", "Nissan SKYLINE GT-R Nür (R34) '02", "Nissan"),
      car("c_3", "Nissan SKYLINE GT-R (R32) '89", "Nissan"),
    ],
    home_car: () => ({ ...car("c_3", "", "Nissan"), drawn: true }),
  };
  await open("cars");
  const names = () => [...document.querySelectorAll<HTMLElement>("[data-list] .car")].map((c) => c.dataset.id);
  assert.deepEqual(names(), ["a_1", "b_2", "c_3"]);
  assert.equal(focused().dataset.id, "c_3", "the car on the home screen is selected");
  await reachesAll(document.body);

  // L1 and R1 go through the makers, round and round.
  await press("page_right", "page_right");
  assert.deepEqual(names(), ["b_2", "c_3"]);
  await press("page_right");
  assert.equal(names().length, 3);
  await press("menu");
  await goTo((b) => b.textContent === "Honda");
  await press("accept");
  assert.deepEqual(names(), ["a_1"]);

  const type = async (text: string) => {
    await press("action");
    for (let i = 0; i < 40; i++) await press("action");
    for (const key of text) {
      focused().dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }) as unknown as Event);
    }
    await press("start");
  };
  // Accents and signs do not matter, and a search leaves the maker.
  await type("gtr NUR");
  assert.deepEqual(names(), ["b_2"]);
  await type("zeppelin");
  assert.deepEqual(names(), []);
  assert.equal(document.querySelector("[data-note]")!.textContent, "No car found.");
  await type("skyline");
  await goTo((b) => b.dataset.id === "b_2");
  await press("accept");
  assert.deepEqual(called("choose_car"), [{ code: "b_2" }]);
  assert.equal(went.at(-1), "/home.html");
  await goTo((b) => b.matches("[data-default]"));
  await press("accept");
  assert.deepEqual(called("choose_car").at(-1), { code: "" });
});

test("back from the cars the car button is selected, and the game's end asks for the drawing again", async () => {
  answers = { home_car: () => ({ code: "a_1", name: "Honda A '01", maker: "Honda", drawn: false }), play: () => ({ result: "closed", update: null }) };
  await open("home", "?first");
  await goTo((b) => b.matches(".car-choice"));
  await press("accept");
  await open("home", "?back");
  assert.ok(focused().matches(".car-choice"), focused().outerHTML);
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  assert.equal(called("home_car").length, 2);
  heard["car-drawn"]!({ payload: "a_1" });
  await settle();
  await press("accept");
  assert.equal(called("home_car").length, 2, "it is there");
});

test("a volume is heard on the way through its list and kept when it is chosen", async () => {
  Object.assign(globalThis, { CSS: { escape: (text: string) => text } });
  // On the page's own body, which this harness does not take over.
  document.body.dataset.screenRoot = "";
  const sound = { music_volume: 100, menu_volume: 55 };
  answers = {
    options_info: () => ({ enhanced: true, hd_textures: "", language: "en", server: "", controls: [], ...sound }),
    home_car: () => ({ code: "a_1", name: "Honda NSX '91", maker: "Honda", drawn: true }),
    set_volumes: ({ music, menu, keep }) => {
      if (keep) Object.assign(sound, { music_volume: music, menu_volume: menu });
    },
  };
  await open("options");
  const value = (key: string) => document.querySelector(`[data-key="${key}"] .field-value`)!.textContent;
  await press("page_right");
  assert.equal(value("options.volume.menu"), "55%");
  await goTo((b) => b.dataset.key === "options.volume.music");
  await press("accept", "down", "down");
  assert.deepEqual(called("set_volumes").at(-1), { music: 80, menu: 55, keep: false });
  // Left with circle, it sounds as before.
  await press("back");
  assert.deepEqual(called("set_volumes").at(-1), { music: 100, menu: 55, keep: true });
  await press("accept", ...Array<NavEvent>(11).fill("down"), "accept");
  assert.deepEqual(called("set_volumes").at(-1), { music: 0, menu: 55, keep: true });
  assert.equal(value("options.volume.music"), "0%");
  assert.equal(focused().dataset.key, "options.volume.music");

  await press("page_left");
  assert.equal(value("options.car"), "Honda NSX '91");
  await goTo((b) => b.dataset.key === "options.car");
  await press("accept");
  assert.equal(went.at(-1), "/cars.html");
});
