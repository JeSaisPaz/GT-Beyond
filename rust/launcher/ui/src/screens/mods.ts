// The mods of the preset in use, as a garage: each is a space, cross switches it on or off.

import { ask, askPermission, problem } from "../components/ask.js";
import { renderCard, type View } from "../components/card.js";
import { hints } from "../components/hints.js";
import { askText } from "../components/keyboard.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import {
  clashes,
  createPreset,
  listMods,
  listPresets,
  moveMod,
  setEnabled,
  type ModCard,
  type PresetCard,
  shellInfo,
  updatePage,
} from "../ipc.js";
import { pushScope, startNav, type NavEvent } from "../nav.js";

/** Set before anything is shown. */
let lang: Lang = "en";
const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

let view: View = "grid";
let preset: PresetCard | undefined;
let mods: ModCard[] = [];
/** The mod the shoulder buttons and triangle act on: the last one focused. */
let selected = "";

const say = (message: string): void => {
  find("[data-status]").textContent = message;
};

const waits = (mod: ModCard | undefined): boolean =>
  !!mod?.warnings.some((warning) => warning.key === "mods.warn.permission");

function toolbar(count: number): void {
  find<HTMLElement>("[data-view]").textContent = t(lang, view === "grid" ? "mods.view.list" : "mods.view.grid");
  const button = find<HTMLElement>("[data-clashes]");
  button.hidden = count === 0;
  button.textContent = t(lang, "mods.clashes", { count: String(count) });
}

/** A button under one mod's card. It names its mod, so nothing depends on where the focus was. */
function action(key: string, run: () => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "small";
  button.dataset.key = key;
  button.textContent = t(lang, key);
  button.addEventListener("click", run);
  return button;
}

function bay(mod: ModCard): HTMLElement {
  const bay = document.createElement("div");
  bay.className = "bay";
  const card = renderCard(mod, view, lang);
  card.addEventListener("click", () => void toggle(mod.id, !mod.enabled));
  const actions = document.createElement("div");
  actions.className = "bay-actions";
  if (mod.enabled) {
    actions.append(
      action("mods.earlier", () => void shift(mod.id, -1)),
      action("mods.later", () => void shift(mod.id, 1)),
    );
  }
  if (waits(mod)) actions.append(action("mods.approve", () => void toggle(mod.id, true)));
  if (mod.warnings.some((w) => w.key === "mods.warn.api")) {
    actions.append(action("mods.update_app", () => void updatePage().catch((error) => say(problem(lang, error)))));
  }
  bay.append(card, actions);
  bay.addEventListener("focusin", () => {
    selected = mod.id;
  });
  return bay;
}

function draw(): void {
  const list = find<HTMLElement>("[data-mods]");
  list.className = `cards cards-${view}`;
  list.replaceChildren(...mods.map(bay));
}

/** Reads the preset in use again; the focus returns to the selected card. */
async function refresh(): Promise<number> {
  const { active, presets } = await listPresets();
  preset = presets.find((p) => p.id === active);
  mods = await listMods(active);
  // A pinned version that is gone: the cards say what they can.
  const found = await clashes(active).catch(() => []);
  find("[data-preset]").textContent = t(lang, "mods.preset", { name: preset?.name ?? active });
  find<HTMLElement>("[data-vanilla]").hidden = !preset?.locked;
  find<HTMLElement>("[data-empty]").hidden = mods.length > 0;
  draw();
  if (!mods.some((m) => m.id === selected)) selected = mods[0]?.id ?? "";
  toolbar(found.length);
  const cards = [...document.querySelectorAll<HTMLElement>("[data-mods] .card")];
  (cards.find((c) => c.dataset.id === selected) ?? cards[0] ?? find<HTMLElement>("[data-presets]")).focus();
  return found.length;
}

async function toggle(id: string, on: boolean): Promise<void> {
  if (!id) return;
  selected = id;
  try {
    const before = Number(find<HTMLElement>("[data-clashes]").hidden ? 0 : 1);
    for (;;) {
      const { also, prompt } = await setEnabled(id, on);
      // One question for each mod that needs a yes, the needed ones first.
      if (prompt) {
        if (await askPermission(lang, prompt)) continue;
      } else {
        say(also.length ? t(lang, "mods.also", { names: also.join(", ") }) : "");
      }
      break;
    }
    const count = await refresh();
    if (on && count > 0 && !before) await showClashes();
  } catch (error) {
    say(problem(lang, error));
  }
}

/** One clash at a time, until none is left or the player leaves. */
async function showClashes(): Promise<void> {
  for (;;) {
    const found = await clashes(preset!.id);
    const [clash] = found;
    if (!clash) return;
    // Those that only say which mod wins come last and can all stay: one question for all of them.
    const shown = ["picture", "sound", "model", "engine"].includes(clash.kind) ? found : [clash];
    const lines = shown.map((c) => t(lang, `clash.${c.kind}`, { first: c.first.name, second: c.second.name, what: c.what }));
    const both = new Map(shown.flatMap((c) => [c.first, c.second]).map((mod) => [mod.id, mod.name]));
    const off = await ask(
      lang,
      t(lang, "clash.title"),
      lines,
      [...both].map(([value, name]) => ({ value, key: "clash.off", label: t(lang, "clash.off", { name }) })),
    );
    if (off === null) return;
    await setEnabled(off, false);
    await refresh();
  }
}

/** Moves a mod in the load order. */
async function shift(id: string, delta: number): Promise<void> {
  if (!mods.some((m) => m.id === id && m.enabled)) return;
  selected = id;
  try {
    await moveMod(id, delta);
    await refresh();
  } catch (error) {
    say(problem(lang, error));
  }
}

async function makePreset(): Promise<void> {
  const name = await askText({ lang, title: t(lang, "presets.newName"), max: 64 });
  if (!name?.trim()) return;
  try {
    await createPreset(name, null);
    await refresh();
  } catch (error) {
    say(problem(lang, error));
  }
}

function allow(): void {
  const mod = mods.find((m) => m.id === selected);
  if (mod && waits(mod)) void toggle(mod.id, true);
}

function switchView(): void {
  view = view === "grid" ? "list" : "grid";
  void refresh();
}

const presetsScreen = (): void => location.replace("/presets.html");

function handle(nav: NavEvent): boolean {
  if (nav === "action") switchView();
  else if (nav === "menu") allow();
  else if (nav === "page_left") void shift(selected, -1);
  else if (nav === "page_right") void shift(selected, 1);
  else if (nav === "start") presetsScreen();
  else return false;
  return true;
}

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  const actions: [string, () => void][] = [
    ["[data-presets]", presetsScreen],
    ["[data-view]", switchView],
    ["[data-clashes]", () => void showClashes()],
    ["[data-new]", () => void makePreset()],
  ];
  for (const [selector, run] of actions) find(selector).addEventListener("click", run);
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "mods.hint.toggle" },
      { button: "action", key: "mods.hint.view" },
      { button: "menu", key: "mods.hint.approve" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({ root: document.body, handle, back: () => location.replace("/home.html") });
  await startNav({ screen: "mods", lang, problem: (message) => say(t(lang, "report.failed", { message })) });
  try {
    if ((await refresh()) > 0) await showClashes();
  } catch (error) {
    say(problem(lang, error));
    find<HTMLElement>("[data-presets]").focus();
  }
  document.body.dataset.ready = "true";
}

void start();
