// Task 8's screens on a small DOM: hostile text stays text, the two views agree, and a pad
// alone reaches every action.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { register } from "node:module";
import { test } from "node:test";
import { Window } from "happy-dom";

import { renderCard } from "../src/components/card.js";
import { addStrings, t } from "../src/i18n.js";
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
  navigator: { languages: ["en"], platform: "Linux x86_64" },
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
    play: () => ({ result: "crashed", status: "exit status: 3", message: "the game's font files are missing", log: "/d/logs/play.log", mods: [], update, liveries: [], tracks: [], chosen: [] }),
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
  answers.play = () => ({ result: "no_graphics", log: "/d/logs/play.log", liveries: [], tracks: [], chosen: [] });
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  const noGraphics = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(noGraphics.includes("graphics driver") && !noGraphics.includes("Exit code"), noGraphics);
  await goTo((b) => b.dataset.key === "close");
  await press("accept");

  // With mods loaded, the crash names them all and offers the same save without them.
  answers.play = () => ({ result: "crashed", status: "exit status: 3", log: "/d/logs/play.log", mods: ["Grip", "Hook"], liveries: [], tracks: [], chosen: [] });
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  assert.ok(document.querySelector("dialog.ask")!.textContent!.includes("Grip, Hook"));
  await goTo((b) => b.dataset.key === "play.withoutMods");
  await press("accept");
  assert.deepEqual(called("play").slice(-2), [{ withoutMods: false, without: [], discs: { picked: {}, without: [], retry: [] } }, { withoutMods: true, without: [], discs: { picked: {}, without: [], retry: [] } }]);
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
  answers.workshop_file_plan = () => [{ id: "f", name: "File", version: "1.0.0", areas: [] }];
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
  answers = { home_car: () => ({ code: "a_1", name: "Honda A '01", maker: "Honda", drawn: false }), play: () => ({ result: "closed", update: null, liveries: [], tracks: [], chosen: [] }) };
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

  // Our Discord and website: the pad reaches them, and the screen hands the shell no address.
  for (const [key, command] of [["options.discord", "discord_page"], ["options.website", "website_page"]]) {
    await goTo((b) => b.dataset.key === key);
    await press("accept");
    assert.equal(called(command!).length, 1);
  }
});

/** A click without waiting for what it starts. */
const click = (selector: string): void => document.querySelector<HTMLElement>(selector)!.click();
async function tap(selector: string): Promise<void> {
  click(selector);
  await settle();
}
const text = (selector: string): string => document.querySelector(selector)!.textContent!;
const dialogs = (): HTMLDialogElement[] => [...document.querySelectorAll("dialog")];
/** The questions asked, as their headings. */
const asked = (): (string | null | undefined)[] => dialogs().map((d) => d.querySelector("h2")?.textContent);

test("a lesson page that cannot read its medals lists the lessons and can be left", async () => {
  answers = { lesson_medals: () => Promise.reject({ code: "E_LEARN_IO", message: "learn.json: EOF" }) };
  await open("learn", "?damaged");
  assert.ok(document.querySelectorAll(".lesson-row").length > 0);
  const before = went.length;
  await press("back");
  assert.equal(went.at(-1), "/home.html");
  assert.equal(went.length, before + 1);
});

test("a lesson left while it compiles does not start the game, and its result is announced", async () => {
  const stub = "export async function load() {} export function compileScript() { return { bytes: new Uint8Array([1]), diagnostics: [] }; }";
  register(
    "data:text/javascript," +
      encodeURIComponent(
        `export async function resolve(specifier, context, next) { return specifier === "/gtts/tools/gtts/compiler/web.js" ` +
          `? { url: "data:text/javascript,${encodeURIComponent(stub)}", shortCircuit: true } : next(specifier, context); }`,
      ),
  );
  // TypeScript's script tag: there is no file to load here.
  const append = document.head.append;
  document.head.append = (node: Node) => void queueMicrotask(() => node.dispatchEvent(new window.Event("load") as unknown as Event));
  answers = { lesson_medals: () => ({}), test_lesson: () => ({ trace: [], skipped: null, outcome: { result: "closed" } }) };
  await open("learn", "?left");
  await tap('[data-lesson="pay"]');
  const editor = document.querySelector("textarea.editor")!;
  assert.equal(document.getElementById(editor.getAttribute("aria-labelledby")!)!.textContent, "1. Pay yourself");
  assert.equal(document.querySelector(".verdict")!.getAttribute("role"), "status");
  // The compiler's module is read off this thread: waited for, not counted in turns.
  const compiled = async (verdict: Element) => {
    while (verdict.textContent === t("en", "learn.checking")) await new Promise((resolve) => setTimeout(resolve, 5));
    await settle();
  };
  click('[data-id="learn.test"]');
  const left = document.querySelector(".verdict")!;
  click('[data-id="learn.back"]');
  await compiled(left);
  assert.equal(called("test_lesson").length, 0);
  await tap('[data-lesson="pay"]');
  click('[data-id="learn.test"]');
  await compiled(document.querySelector(".verdict")!);
  assert.equal(called("test_lesson").length, 1);
  document.head.append = append;
});

test("a compiler that did not load is loaded again at the next check", async () => {
  const append = document.head.append;
  const events = ["error", "load"];
  document.head.append = (node: Node) =>
    void queueMicrotask(() => node.dispatchEvent(new window.Event(events.shift()!) as unknown as Event));
  const { compile } = (await import(`../src/learn/compile.js${"?fails"}`)) as typeof import("../src/learn/compile.js");
  await assert.rejects(compile("x"));
  assert.ok((await compile("x")).bytes);
  assert.deepEqual(events, []);
  document.head.append = append;
});

test("while Play prepares the home screen stays", async () => {
  const game = Promise.withResolvers<unknown>();
  answers = { home_car: () => null, play: () => game.promise };
  await open("home", "?held");
  await tap(".gtile-play");
  const before = went.length;
  await tap(".gtile-mods");
  await tap(".car-choice");
  await press("back");
  assert.equal(went.length, before);
  assert.deepEqual(dialogs(), []);
  game.resolve({ result: "closed", update: null, liveries: [], tracks: [], chosen: [] });
  await settle();
  await tap(".gtile-mods");
  assert.equal(went.at(-1), "/mods.html");
});

test("cars are painted in sight, can be stopped, and what was left out is told", async () => {
  let game = Promise.withResolvers<unknown>();
  answers = { home_car: () => null, play: () => game.promise };
  await open("home", "?painting");
  const start = async () => {
    await goTo((b) => b.dataset.key === "home.play");
    await press("accept");
  };
  const progress = async (done: number, total: number) => {
    heard["job-progress"]!({ payload: { done, total } as unknown as string });
    await settle();
  };
  await start();
  assert.deepEqual(dialogs(), []);
  await progress(1, 5);
  const words = () => document.querySelector("dialog.busy")?.textContent ?? "";
  assert.ok(words().includes("Painting cars (2 of 5)"), words());
  await progress(2, 5);
  assert.ok(words().includes("(3 of 5)"), words());
  await press("accept");
  assert.equal(called("cancel_job").length, 1);
  game.reject({ code: "E_CANCELLED", message: "cancelled" });
  await settle();
  assert.deepEqual(dialogs(), [], "a stop needs no word");
  assert.equal(focused().dataset.key, "home.play");

  game = Promise.withResolvers();
  await start();
  await progress(0, 1);
  await progress(1, 1);
  assert.deepEqual(dialogs(), [], "the game is on its way");
  const left = { mod_id: "a", name: HOSTILE, livery: "Blue", code: "E_LIVERY_OTHER_CAR", message: "x" };
  game.resolve({ result: "closed", update: null, liveries: [left, { ...left, livery: null, code: "E_LIVERY" }, { ...left, livery: "Red", code: "E_LIVERY_IO" }, { ...left, livery: "Late", code: "E_LIVERY_LATER" }, { ...left, livery: "Slow", code: "E_LIVERY_SLOW" }], tracks: [], chosen: [] });
  await settle();
  const said = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(said.includes(`${HOSTILE}: Blue`) && said.includes("another version of the car") && said.includes("could not be painted") && said.includes("not enough disk space") && said.includes("Late. There was no time left") && said.includes("Slow. This car takes too long to paint on this PC. GT Beyond tries again tomorrow."), said);
  await press("accept");
  assert.deepEqual(dialogs(), []);

  // Tracks have their own words, in their own language, and a full disk its numbers.
  game = Promise.withResolvers();
  await start();
  heard["play-preparing"]!({ payload: "tracks" });
  await progress(0, 2);
  assert.ok(words().includes("Preparing tracks (1 of 2)"), words());
  await progress(2, 2);
  const lost = { mod_id: "a", name: HOSTILE, id: "hill", track: { en: "Hill", fr: "Colline" }, code: "E_TRACK_ROAD", message: "x", room: null };
  const full = { ...lost, id: "bay", track: null, code: "E_TRACK_ROOM", room: { need: 20_000_001, free: 19_999_999 } };
  game.resolve({ result: "closed", update: null, liveries: [], tracks: [lost, full], chosen: [] });
  await settle();
  const told = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(told.includes(`${HOSTILE}: Hill. The game cannot use its road`) && told.includes(`${HOSTILE}: bay. Its files need 21 MB of disk space, and 19 MB are free`), told);
  await press("accept");
  assert.deepEqual(dialogs(), []);

  // Before the game: a mod for a car of another mod without that one, one whose folder is gone, and two for other versions.
  const mods = [
    { mod_id: "b", name: HOSTILE, why: "needs", other: "Fox pack" },
    { mod_id: "c", name: "Gone", why: "not_installed" },
    { mod_id: "d", name: "Old", why: "older_api" },
    { mod_id: "e", name: "New", why: "newer_api" },
  ];
  const played = called("play").length;
  answers.play = ({ without }) => ((without as unknown[]).length ? game.promise : { result: "without", mods, update: null, liveries: [], tracks: [], chosen: [] });
  await start();
  const asked = document.querySelector("dialog.ask")!.textContent!;
  for (const line of [`${HOSTILE} needs Fox pack, which is not on.`, "Gone is not installed.", "Old was made for an older", "New needs a newer"]) assert.ok(asked.includes(line), asked);
  assert.ok(!document.querySelector("[data-ticker]")!.textContent!.includes("Starting"));
  await goTo((b) => b.dataset.key === "hint.back");
  await press("accept");
  assert.deepEqual([dialogs(), called("play").length, focused().dataset.key], [[], played + 1, "home.play"], "back: no game");

  game = Promise.withResolvers();
  await start();
  await goTo((b) => b.closest("dialog") !== null && b.dataset.key === "home.play");
  await press("accept");
  assert.deepEqual(called("play").at(-1), { withoutMods: false, without: mods, discs: { picked: {}, without: [], retry: [] } });
  game.resolve({ result: "closed", update: null, liveries: [], tracks: [], chosen: [] });
  await settle();
  assert.deepEqual(dialogs(), []);
});

test("a late answer of the server does not replace the page asked for since", async () => {
  const slow = Promise.withResolvers<unknown>();
  const list = [remote({ id: "a", name: "Mod A" }), remote({ id: "b", name: "Mod B" })];
  answers = {
    workshop_search: () => ({ mods: list, page: 1, per_page: 20, total: 2 }),
    workshop_mod: ({ id }) => (id === "a" ? slow.promise : list[1]),
    workshop_icon: () => new ArrayBuffer(0),
    workshop_account: () => null,
  };
  await open("workshop", "?late");
  await tap('[data-id="a"]');
  await tap('[data-id="b"]');
  slow.resolve(list[0]);
  await settle();
  assert.equal(text("[data-page] h2"), "Mod B");

  const later = Promise.withResolvers<unknown>();
  answers.workshop_mod = () => later.promise;
  await press("back");
  await tap('[data-id="a"]');
  await tap("[data-publish]");
  later.resolve(list[0]);
  await settle();
  assert.ok(document.querySelector<HTMLElement>("[data-page]")!.hidden);
  assert.ok(!document.querySelector<HTMLElement>("[data-send]")!.hidden);
});

test("a refused upload says why, and a mod file says what it changes before it is installed", async () => {
  let installed = false;
  const why = "scripts/main.ts: calls a function the game does not have";
  answers = {
    workshop_search: () => ({
      mods: [remote({ id: "f", name: "File", publisher: "kaz-gh", installed: installed ? "1.0.0" : null })],
      page: 1,
      per_page: 20,
      total: 1,
    }),
    workshop_icon: () => new ArrayBuffer(0),
    workshop_account: () => "kaz",
    workshop_mine: () => [],
    list_dir: () => ({ path: "/d", entries: [{ name: "f.gtmod", path: "/d/f.gtmod", kind: "file", size: 9 }] }),
    workshop_publish: () => Promise.reject({ code: "E_PUBLISH", message: why }),
    workshop_file_plan: () => [{ id: "f", name: "File", version: "1.0.0", areas: ["career"] }],
    workshop_install_file: () => {
      installed = true;
      return { id: "f", name: "File" };
    },
    set_enabled: () => ({ also: [], prompt: null }),
  };
  await open("workshop", "?why");
  assert.ok(text("[data-mods] .card").includes("by <b>kaz</b> (kaz-gh)"), text("[data-mods] .card"));

  await tap("[data-publish]");
  await tap("[data-folder]");
  await tap('[data-kind="here"]');
  await tap('[data-key="workshop.send"]');
  const [refusal] = dialogs();
  assert.ok(refusal, "no dialog");
  assert.ok(refusal.textContent!.includes(why), refusal.textContent!);
  const described = document.getElementById(refusal.getAttribute("aria-describedby")!)!;
  assert.ok(described.textContent!.includes(why));
  assert.equal(refusal.getAttribute("aria-label"), "The mod could not be sent.");
  await tap('dialog [data-key="close"]');

  // What keeps a large mod out is said in the player's words.
  answers.workshop_publish = () => Promise.reject({ code: "E_LARGE_FIRST", message: "more than 256 MiB unpacked takes an account with an approved mod" });
  await tap("[data-folder]");
  await tap('[data-kind="here"]');
  await tap('[data-key="workshop.send"]');
  assert.ok(text("[data-status]").includes("takes an account with an approved mod: publish a smaller one first"), text("[data-status]"));
  assert.equal(dialogs().length, 0);

  // An account without GitHub is told where to link one.
  const page = "https://gtbeyond.android-dev-network.win/account";
  answers.workshop_publish = () => Promise.reject({ code: "E_GITHUB_NEEDED", message: page });
  await tap("[data-folder]");
  await tap('[data-kind="here"]');
  await tap('[data-key="workshop.send"]');
  assert.ok(text("[data-status]").includes(`GitHub account linked to your Workshop account. Link it at ${page}`), text("[data-status]"));
  assert.equal(dialogs().length, 0);

  // The same question as for a mod of the server; "Cancel" installs nothing.
  await tap("[data-browse]");
  await tap("[data-file]");
  assert.equal(dialogs()[0]!.getAttribute("aria-label"), "Choose a mod file");
  await tap('[data-kind="file"]');
  assert.deepEqual(asked(), ["Install File?"]);
  assert.ok(text("dialog").includes("Changes your credits and career"));
  await tap('dialog [data-key="work.cancel"]');
  assert.equal(called("workshop_install_file").length, 0);
  await tap("[data-file]");
  await tap('[data-kind="file"]');
  await tap('dialog [data-key="workshop.install"]');
  assert.deepEqual(called("workshop_install_file"), [{ path: "/d/f.gtmod" }]);
  // The list shown says what the preset has now.
  assert.equal(text("[data-mods] .card-switch"), "In your preset");
});

test("a share code says what its mods change; a preset that cannot be read is marked and not used", async () => {
  answers = {
    list_presets: () => ({
      active: "p",
      presets: [...PRESETS.presets, { id: "preset-cut", name: "preset-cut", locked: false, mods: 0, broken: true }],
    }),
    preview_code: () => [{ id: "cup", name: "Cup", version: "1.0.0", download: true, available: true, areas: ["physics"] }],
    apply_code: () => "preset-x",
  };
  await open("presets", "?broken");
  const broken = document.querySelector('[data-id="preset-cut"]')!;
  assert.equal(broken.getAttribute("aria-disabled"), "true");
  assert.ok(broken.textContent!.includes("Cannot be read: preset-cut"), broken.textContent!);
  await tap('[data-id="preset-cut"]');
  assert.deepEqual(called("select_preset"), []);
  assert.equal(text("[data-status]"), "Cannot be read: preset-cut");

  const code = async () => {
    await tap("[data-paste]");
    const paste = new window.Event("paste", { bubbles: true });
    Object.assign(paste, { clipboardData: { getData: () => "GTB1-AB" } });
    focused().dispatchEvent(paste as unknown as Event);
    await press("start");
    await tap('dialog [data-key="code.install"]');
  };
  await code();
  assert.ok(text("dialog").includes("Changes how cars drive"), text("dialog"));
  await tap('dialog [data-key="work.cancel"]');
  assert.deepEqual(dialogs(), []);
  await code();
  await tap('dialog [data-key="workshop.install"]');
  await press("start"); // the name, left empty
  assert.deepEqual(dialogs(), []);

  await tap("[data-new]");
  for (const key of "x") focused().dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true }) as unknown as Event);
  await press("start");
  const sources = shown(document.querySelector("dialog.ask")!).map((b) => b.textContent);
  assert.ok(!sources.some((label) => label!.includes("preset-cut")), String(sources));
  await press("back");
});

test("the import says it replaces saves, and offers no Cancel it cannot keep", async () => {
  const done = Promise.withResolvers<number>();
  answers = {
    list_presets: () => PRESETS,
    list_dir: () => ({ path: "/saves", entries: [] }),
    find_saves: () => ["UCES01245-GAMEDAT"],
    import_saves: () => done.promise,
  };
  await open("import", "?replaces");
  await tap("[data-choose]");
  await tap('[data-kind="here"]');
  assert.ok(text("dialog").includes(t("en", "import.replaces", { name: "Mine" })), text("dialog"));
  await tap('dialog [data-key="import.confirm"]');
  assert.deepEqual(shown(document.querySelector("dialog.busy")!), []);
  done.resolve(1);
  await settle();
  assert.deepEqual(dialogs(), []);
});

test("data on a folder that is not there is named; try again or start anew", async () => {
  const missing = () => Promise.reject({ code: "E_DATA_MISSING", message: "/mnt/usb/GT Beyond" });
  answers = { setup_state: missing, reopen_data: missing };
  await open("first", "?missing");
  const line = t("en", "data.missing.detail", { path: "/mnt/usb/GT Beyond" });
  assert.ok(text("dialog").includes(line), text("dialog"));
  assert.deepEqual(shown(document.querySelector("dialog")!).map((b) => (b as HTMLElement).dataset.key), [
    "data.missing.again",
    "data.missing.anew",
  ]);
  await tap('dialog [data-key="data.missing.again"]');
  assert.deepEqual(called("reopen_data"), [{ anew: false }]);
  assert.equal(dialogs().length, 1, "still missing: asked again");
  answers.reopen_data = () => new Promise(() => {});
  await tap('dialog [data-key="data.missing.anew"]');
  assert.deepEqual(called("reopen_data").at(-1), { anew: true });
});

test("options fields are named; the graphics cards are looked for once; a second window stops a move", async () => {
  const cards = Promise.withResolvers<string[]>();
  answers = {
    options_info: () => ({
      enhanced: true, hd_textures: "", language: "en", server: "", controls: [{ button: "cross", keys: [], pads: [] }],
      music_volume: 100, menu_volume: 100, graphics_card: "", data: "/d", disc: "/d/disc", saves: "/d/saves", converted: "/d/converted", converted_mb: 0, movable: true,
    }),
    home_car: () => ({ code: "a_1", name: "Honda NSX '91", maker: "Honda", drawn: true }),
    graphics_cards: () => cards.promise,
    list_dir: () => ({ path: "/e", entries: [] }),
    move_target: () => "/e/GT Beyond",
    move_data: () => Promise.reject({ code: "E_SETUP_BUSY", message: "busy" }),
  };
  sessionStorage.clear();
  await open("options", "?named");
  const name = (selector: string): string =>
    document
      .querySelector(selector)!
      .getAttribute("aria-labelledby")!
      .split(" ")
      .map((id) => {
        const part = document.getElementById(id)!;
        return part.getAttribute("aria-label") ?? part.textContent;
      })
      .join(" ");
  assert.equal(name('[data-id="options.card"]'), "Graphics card Automatic");
  assert.equal(name('[data-id="options.car"]'), "Car on the home screen Honda NSX '91");

  await tap('[data-id="options.card"]');
  await tap('[data-id="options.card"]');
  cards.resolve(["GPU"]);
  await settle();
  assert.equal(dialogs().length, 1);
  await press("back");

  await tap('[data-tab="controls"]');
  assert.equal(name('[data-id="bind.cross.keys"]'), "✕ Keyboard —");
  await tap('[data-tab="folders"]');
  assert.equal(name('[data-id="open.saves"]'), "Saves Open");
  await tap('[data-id="options.move"]');
  await tap('[data-kind="here"]');
  await tap('dialog [data-key="options.move.yes"]');
  assert.equal(text("[data-message]"), t("en", "options.move.busy"));
});

test("controls capture takes every key and pad button and cancels only from the Cancel action", async () => {
  Object.assign(document, { fonts: { ready: Promise.resolve() } });
  const controls = [
    { button: "cross", keys: [{ name: "Return" }, { name: "Z" }], pads: [{ name: "PadA" }] },
    { button: "square", keys: [{ name: "A" }], pads: [{ name: "PadX" }] },
  ];
  answers = {
    options_info: () => ({
      enhanced: true, hd_textures: "", language: "en", server: "", controls, controls_problem: null,
      music_volume: 100, menu_volume: 100, graphics_card: "", data: "/d", disc: "/d/disc", saves: "/d/saves", converted: "/d/converted",
      converted_mb: 0, movable: true, pad_deadzone: 20, steer_sensitivity: 100, pedal_full_at: 100, mouse_menu: true,
    }),
    home_car: () => ({ code: "a_1", name: "Honda NSX '91", maker: "Honda", drawn: true }),
    bind_control: () => ({ result: "set", lost: [] }),
    capture_pad: () => undefined,
  };
  sessionStorage.clear();
  await open("options", "?capture");
  await tap('[data-tab="controls"]');

  await tap('[data-id="bind.cross.keys"]');
  assert.ok(document.querySelector("[data-capture-cancel]"), "capture waiting for a key");
  (window.dispatchEvent as (event: unknown) => void)(new window.KeyboardEvent("keydown", { code: "Escape", key: "Escape", bubbles: true, cancelable: true }));
  await settle();
  assert.deepEqual(called("bind_control").at(-1), { button: "cross", source: "Escape" });

  await tap('[data-id="bind.cross.pads"]');
  assert.deepEqual(called("capture_pad").at(-1), { on: true });
  heard["pad-button"]!({ payload: "PadB" });
  await settle();
  assert.deepEqual(called("bind_control").at(-1), { button: "cross", source: "PadB" });
  assert.deepEqual(called("capture_pad").at(-1), { on: false });

  await tap('[data-id="bind.cross.keys"]');
  assert.ok(document.querySelector("[data-capture-cancel]"));
  await tap('[data-tab="sound"]');
  assert.ok(document.querySelector("[data-capture-cancel]"), "a stray click does not cancel");
  assert.equal(called("bind_control").length, 2);
  await tap('[data-capture-cancel]');
  assert.equal(document.querySelector("[data-capture-cancel]"), null);
  assert.equal(called("bind_control").length, 2);
});

test("a slow folder does not take over the browser again", async () => {
  const slow = Promise.withResolvers<unknown>();
  const folder = (path: string, names: string[]) => ({
    path,
    entries: [
      { name: "..", path: "/", kind: "up", size: 0 },
      ...names.map((name) => ({ name, path: `${path}/${name}`, kind: "dir", size: 0 })),
    ],
  });
  answers = { list_dir: ({ path }) => (path === "/h/net" ? slow.promise : path === "/" ? folder("/", ["h"]) : folder("/h", ["net"])) };
  const { pickFile } = await import("../src/components/files.js");
  const picked = pickFile({ lang: "en", title: "files.title", start: "/h" });
  await settle();
  await tap('[data-path="/h/net"]');
  await press("menu");
  slow.resolve(folder("/h/net", ["x"]));
  await settle();
  assert.equal(text(".files-path"), "/");
  await press("back");
  assert.equal(await picked, null);
});

test("a newer GT Beyond is told once a start, waits for the game and is installed only on a yes", async () => {
  const LATER = "update.later";
  sessionStorage.removeItem(LATER);
  const look = Promise.withResolvers<unknown>();
  const game = Promise.withResolvers<unknown>();
  const work = Promise.withResolvers<void>();
  const newer = { version: "0.3.3", notes: `Fixed: ${HOSTILE}\n\nThe second line` };
  answers = {
    home_car: () => null,
    play: () => game.promise,
    update_look: () => look.promise,
    update_install: () => work.promise,
  };
  // The home screen does not wait for the answer, and a game that starts meanwhile is left alone.
  await open("home", "?update");
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  look.resolve(newer);
  await settle();
  assert.equal(document.querySelector("dialog"), null);
  game.resolve({ result: "closed", update: null, liveries: [], tracks: [], chosen: [] });
  await new Promise((resolve) => setTimeout(resolve, 600));
  let dialog = document.querySelector("dialog.ask")!;
  assert.equal(dialog.querySelector("h2")!.textContent, "GT Beyond 0.3.3 is ready");
  const lines = () => [...dialog.querySelectorAll("p")].map((p) => p.textContent);
  assert.deepEqual(lines(), [`Fixed: ${HOSTILE}`, "The second line", t("en", "show.update.note")]);
  assert.deepEqual(shown(dialog).map((b) => b.textContent), ["Later", "Update now"]);
  // The press that was meant for the screen below must not update.
  assert.equal(focused().dataset.key, "update.later");
  await reachesAll(dialog);

  // Circle, too, is a later: not told again until the next start.
  await press("back");
  assert.equal(document.querySelector("dialog"), null);
  assert.equal(focused().dataset.key, "home.play");
  await open("home", "?update2");
  assert.equal(called("update_look").length, 1);
  assert.equal(document.querySelector("dialog"), null);
  assert.deepEqual(called("update_install"), []);

  // The next start.
  sessionStorage.removeItem(LATER);
  await open("home", "?update3");
  await goTo((b) => b.dataset.key === "update.now");
  await press("accept");
  dialog = document.querySelector("dialog.busy")!;
  assert.equal(called("update_install").length, 1);
  heard["job-progress"]!({ payload: { done: 1, total: 4 } as unknown as string });
  assert.equal(dialog.querySelector("progress")!.value, 0.25);
  await press("accept");
  assert.equal(called("cancel_job").length, 1);
  work.reject({ code: "E_CANCELLED", message: "cancelled" });
  await settle();
  assert.equal(document.querySelector("dialog"), null, "a cancel needs no word");
});

test("an update that failed says why, that the old version stays, and where the download is", async () => {
  sessionStorage.removeItem("update.later");
  const said: Record<string, string> = {
    E_UPDATE_FOLDER: "GT Beyond cannot write to its folder: /opt/games.",
    E_UPDATE_SPACE: "There is not enough free disk space.",
    E_UPDATE_SIGNATURE: "The download is not a genuine GT Beyond",
    E_UPDATE_DOWNLOAD: "The new version could not be downloaded.",
    E_PLAY_BUSY: "GT Beyond is still at work",
    E_JOB_BUSY: "GT Beyond is still at work",
    E_UPDATE_IO: "That did not work.",
  };
  for (const [code, words] of Object.entries(said)) {
    answers = {
      home_car: () => null,
      update_look: () => ({ version: "0.3.3", notes: null }),
      update_install: () => Promise.reject({ code, message: "/opt/games" }),
    };
    await open("home", `?failed-${code}`);
    await goTo((b) => b.dataset.key === "update.now");
    await press("accept");
    const dialog = document.querySelector("dialog.ask")!;
    assert.ok(dialog.textContent!.includes(words), dialog.textContent!);
    assert.ok(dialog.textContent!.includes("Your version stays as it was."));
    await goTo((b) => b.dataset.key === "update.page");
    await press("accept");
    assert.equal(called("update_page").length, 1);
    assert.equal(document.querySelector("dialog"), null);
  }
});

test("an error names what it is about, and one in other words still says something", async () => {
  const { problem, reason } = await import("../src/components/ask.js");
  const say = (code: string, message?: string) => problem("en", { code, message });
  assert.equal(say("E_MOD_UNAVAILABLE", "not available: gone 2.0.0, old 1.0.0"), t("en", "error.unavailable", { message: "gone 2.0.0, old 1.0.0" }));
  assert.equal(say("E_MOD_UNAVAILABLE", "the mod server has no mod 'x'"), t("en", "error.unavailable", { message: "x" }));
  assert.equal(say("E_MOD_UNAVAILABLE"), t("en", "error.unavailable", { message: "?" }));
  assert.equal(
    say("E_CAR_ID", "mods 'It's A' and 'B' both add the car 'x_1'; only one of the two can be on"),
    t("en", "error.carId", { first: "It's A", second: "B", car: "x_1" }),
  );
  assert.equal(say("E_CAR_ID", "other words"), t("en", "error.carId", { first: "?", second: "?", car: "?" }));
  assert.equal(
    say("E_NO_ROOM", "'It's a harbour' needs 9.7 GB on this disk, and 9.6 GB are free"),
    t("en", "error.room", { name: "It's a harbour", needs: "9.7", free: "9.6" }),
  );
  assert.equal(say("E_API_INCOMPATIBLE", "other words"), t("en", "error.api", { needs: "?", has: "?" }));
  assert.equal(say("E_NEVER_HEARD_OF", "raw"), t("en", "error.other"));
  assert.equal(reason({ code: "E_NEVER_HEARD_OF", message: "raw" }), "raw");
  assert.equal(reason({ code: "E_CAR_ID", message: "raw" }), null);
});

test("play asks for a disc image, can do without it, and offers to try a failed conversion again", async () => {
  Object.assign(document, { fonts: { ready: Promise.resolve() } });
  Object.assign(globalThis, { setInterval: () => 0 });
  const failed = { mod_id: "rings", name: "Rings", why: "convert", code: "E_CONVERT_FAILED", message: "no road on it" };
  const unknown = {
    mod_id: "other", name: "Other", why: "unknown_disc",
    title: "Gran Turismo 3", region: "japan", version: "1.00", knows: ["Europe, 2.00"],
  };
  const absent = { mod_id: "rings", name: "Rings", why: "no_disc", game: "Gran Turismo 3" };
  const ended = { update: null, liveries: [], tracks: [], chosen: [] };
  type Args = { without: unknown[]; discs: { without: string[]; retry: unknown[] } };
  answers = {
    shell_info: () => ({ version: "1", lang: "en", art: [] }),
    home_car: () => null,
    play: (args) => {
      const { discs } = args as unknown as Args;
      if (!discs.without.length) return { result: "disc", game: "gtx", name: "Gran Turismo 3", mods: ["Rings"], space: 64, problem: "E_DISC_NOT_ISO", ...ended };
      if (!discs.retry.length) return { result: "without", mods: [failed, unknown], ...ended };
      return { result: "closed", ...ended, chosen: [absent] };
    },
  };
  await open("home", "?disc");
  await goTo((b) => b.dataset.key === "home.play");
  await press("accept");
  const question = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(question.includes("Rings needs your own image (.iso) of Gran Turismo 3.") && question.includes("A program of the mod reads the image") && question.includes("64 MB") && question.includes("Nothing is uploaded.") && question.includes("Turn it into an .iso first."), question);
  await goTo((b) => b.dataset.key === "play.disc.without");
  await press("accept");
  const left = document.querySelector("dialog.ask")!.textContent!;
  assert.ok(left.includes("Rings could not be converted. The mod says: no road on it"), left);
  assert.ok(left.includes("This is Gran Turismo 3, Japan, 1.00. The mod knows: Europe, 2.00."), left);
  await goTo((b) => b.dataset.key === "play.again");
  await press("accept");
  const last = called("play").at(-1) as unknown as Args;
  assert.deepEqual([last.without, last.discs.without, last.discs.retry], [[], ["gtx"], [failed, unknown]]);
  assert.ok(document.querySelector("[data-ticker]")!.textContent!.includes("no disc image of Gran Turismo 3 was picked"));
});

test("a mod's page names the mods it needs and leads to them", async () => {
  const fox = remote({ id: "fox", name: "Fox cars", needs: [] });
  const night = remote({ id: "night", name: "Night", needs: [{ id: "fox", name: SERVER_TEXT, author: "<b>kaz</b>" }, { id: "nowhere", name: null, author: null }] });
  answers = {
    // A list says nothing of it.
    workshop_search: () => ({ mods: [remote({ id: "night" }), remote({ id: "fox" }), remote({ id: "old" })], page: 1, per_page: 20, total: 3 }),
    workshop_mod: ({ id }) => ({ night, fox, old: remote({ id: "old" }) })[id as string],
    workshop_icon: () => new ArrayBuffer(0),
    workshop_account: () => null,
  };
  await open("workshop", "?needs");
  await tap('[data-id="night"]');
  const shown = () => document.querySelector("[data-page]")!.textContent!;
  assert.ok(shown().includes(`Needs: ${SERVER_TEXT} by <b>kaz</b>`) && shown().includes("Needs: nowhere, which is not in the Workshop"), shown());
  assert.equal(document.querySelectorAll("main img[onerror], main script, main b").length, 0);
  await reachesAll(document.body);
  await goTo((b) => b.dataset.key === "workshop.needs");
  await press("accept");
  assert.equal(text("[data-page] h2"), "Fox cars");
  assert.ok(!shown().includes("Needs:"));
  await press("back");
  await tap('[data-id="old"]');
  assert.ok(!shown().includes("Needs:"), "an older server says nothing");
});
