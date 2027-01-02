// Presets: which mods are on, in what order, with which save. Choose one, make one, share one.

import { ask, busy, confirmInstall, downloading, problem } from "../components/ask.js";
import { hints } from "../components/hints.js";
import { askText } from "../components/keyboard.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import {
  applyCode,
  createPreset,
  deletePreset,
  listPresets,
  previewCode,
  selectPreset,
  shareCode,
  type PresetCard,
  shellInfo,
} from "../ipc.js";
import { lastDevice, pushScope, startNav } from "../nav.js";

/** Set before anything is shown. */
let lang: Lang = "en";
const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

let presets: PresetCard[] = [];
let active = "";
/** The row the focus returns to. */
let selected = "";

const say = (message: string): void => {
  find("[data-status]").textContent = message;
};

function row(preset: PresetCard): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "row preset";
  button.dataset.id = preset.id;
  button.dataset.key = "presets.title";
  button.setAttribute("aria-pressed", String(preset.id === active));
  const unreadable = preset.broken ? t(lang, "mods.warn.broken", { other: preset.name }) : "";
  if (unreadable) button.setAttribute("aria-disabled", "true");
  const texts = [
    ["preset-name", unreadable || preset.name],
    ["preset-mods", unreadable ? "" : t(lang, "presets.mods", { count: String(preset.mods) })],
    ["preset-state", preset.id === active ? t(lang, "presets.active") : ""],
  ];
  for (const [name, text] of texts) {
    const span = document.createElement("span");
    span.className = name!;
    span.textContent = text!;
    button.append(span);
  }
  button.addEventListener("focus", () => {
    selected = preset.id;
  });
  button.addEventListener("click", () => (unreadable ? say(unreadable) : void attempt(() => selectPreset(preset.id))));
  return button;
}

async function refresh(): Promise<void> {
  ({ active, presets } = await listPresets());
  find("[data-presets-list]").replaceChildren(...presets.map(row));
  // Delete is for the preset in use: on the way up to it, the focus crosses other rows.
  find<HTMLElement>("[data-delete]").hidden = presets.find((p) => p.id === active)?.locked ?? true;
  if (!presets.some((p) => p.id === selected)) selected = active;
  const rows = [...document.querySelectorAll<HTMLElement>("[data-presets-list] button")];
  (rows.find((r) => r.dataset.id === selected) ?? rows[0])?.focus();
}

/** Runs a change, then shows what is there now; what went wrong is said. */
async function attempt(change: () => Promise<unknown>): Promise<void> {
  try {
    say("");
    await change();
    await refresh();
  } catch (error) {
    say(problem(lang, error));
  }
}

/** Which save a new preset starts from: `{ from: null }` for a new one, null when left. */
async function askSave(): Promise<{ from: string | null } | null> {
  return ask(lang, t(lang, "presets.copy"), [], [
    { value: { from: null }, key: "presets.copy.none" },
    ...presets
      .filter((p) => !p.broken)
      .map((p) => ({ value: { from: p.id as string | null }, key: "presets.copy", label: p.name })),
  ]);
}

async function create(): Promise<void> {
  const name = await askText({ lang, title: t(lang, "presets.newName"), max: 64 });
  if (!name?.trim()) return;
  const save = await askSave();
  // The selection moves to the new preset.
  if (save) await attempt(async () => (selected = await createPreset(name, save.from)));
}

async function remove(): Promise<void> {
  const preset = presets.find((p) => p.id === active);
  if (!preset || preset.locked) return;
  const title = t(lang, "presets.deleteTitle", { name: preset.name });
  const sure = await ask(lang, title, [t(lang, "presets.deleteKeeps")], [
    { value: false, key: "presets.delete.no" },
    { value: true, key: "presets.delete.yes" },
  ]);
  if (sure) await attempt(() => deletePreset(preset.id));
}

async function share(): Promise<void> {
  try {
    say("");
    const code = await shareCode(active);
    for (;;) {
      // A controller's press reaches the page from Rust, and the web view lets only a key or a
      // click write the clipboard: with a pad the code is shown to be read.
      const choices = [{ value: false, key: "close" }];
      if (lastDevice() !== "pad") choices.unshift({ value: true, key: "presets.copyCode" });
      const copy = await ask(lang, t(lang, "presets.shareTitle"), [code], choices);
      if (!copy) return;
      await navigator.clipboard.writeText(code);
      say(t(lang, "presets.copied"));
    }
  } catch (error) {
    say(problem(lang, error));
  }
}

/** A code is typed or pasted, shown with what it holds, and only then installed. */
async function paste(): Promise<void> {
  const code = await askText({ lang, title: t(lang, "presets.pasteTitle"), max: 16384 });
  if (!code?.trim()) return;
  try {
    say("");
    const mods = await busy(lang, previewCode(code));
    const lines = mods.map((mod) => {
      const state = !mod.available ? "code.unavailable" : mod.download ? "code.download" : "code.installed";
      return `${mod.id} ${mod.version}: ${t(lang, state)}`;
    });
    // What cannot be had is listed before anything is installed, and nothing is.
    if (mods.some((mod) => !mod.available)) {
      await ask(lang, t(lang, "code.title"), [t(lang, "code.blocked"), ...lines], [{ value: true, key: "close" }]);
      return;
    }
    const go = await ask(lang, t(lang, "code.title"), lines, [
      { value: true, key: "code.install" },
      { value: false, key: "close" },
    ]);
    if (!go || !(await confirmInstall(lang, mods, t(lang, "code.title")))) return;
    const name = await askText({ lang, title: t(lang, "code.name"), max: 64 });
    if (!name?.trim()) return;
    const save = await askSave();
    if (!save) return;
    const { unsigned } = await downloading(lang, applyCode(code, name, save.from));
    if (unsigned.length) {
      await ask(lang, t(lang, "code.title"), [t(lang, "play.unsigned", { names: unsigned.join(", ") })], [{ value: true, key: "close" }]);
    }
    // The new preset is in use; its mods, and what they still ask, are there.
    location.replace("/mods.html");
  } catch (error) {
    say(problem(lang, error));
  }
}

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  const actions: [string, () => void][] = [
    ["[data-new]", () => void create()],
    ["[data-share]", () => void share()],
    ["[data-paste]", () => void paste()],
    ["[data-delete]", () => void remove()],
    ["[data-import]", () => location.replace("/import.html")],
    ["[data-mods]", () => location.replace("/mods.html")],
  ];
  for (const [selector, run] of actions) find(selector).addEventListener("click", run);
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({
    root: document.body,
    back: () => location.replace("/mods.html"),
    // Right of the last toolbar button there is nothing: not the row below, which is wider.
    handle: (nav) => nav === "right" && document.activeElement === [...document.querySelectorAll(".toolbar button:not([hidden])")].at(-1),
  });
  await startNav({ screen: "presets", lang, problem: (message) => say(t(lang, "report.failed", { message })) });
  try {
    await refresh();
  } catch (error) {
    say(problem(lang, error));
    find<HTMLElement>("[data-mods]").focus();
  }
  document.body.dataset.ready = "true";
}

void start();
