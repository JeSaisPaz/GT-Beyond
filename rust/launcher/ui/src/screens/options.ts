// The launcher's Options, laid out as the game's own: title, tabs, fields with drop-downs.
// Every change is written at once to the files the game reads.

import { ask, busy, problem } from "../components/ask.js";
import { dropdown, type Choice } from "../components/dropdown.js";
import { pickFile } from "../components/files.js";
import { askText } from "../components/keyboard.js";
import { hints } from "../components/hints.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import {
  bindControl,
  capturePad,
  deleteConverted,
  discordPage,
  graphicsCards,
  hdPackPage,
  hdTracksInfo,
  hdTracksInstall,
  hdTracksRemove,
  homeCar,
  introChannel,
  moveData,
  moveTarget,
  onPadButton,
  onProgress,
  openFolder,
  optionsInfo,
  resetControls,
  setOption,
  setServer,
  setVolumes,
  shellInfo,
  websitePage,
  type Binding,
  type CoreError,
  type Folder,
  type Options,
  type HdTracksInfo,
  type CarLighting,
  type TrackDetail,
  type ScreenMode,
  type Source,
} from "../ipc.js";
import { scancodeName, sourceLabel } from "../keys.js";
import { dispatch, pushScope, sound, startNav, type NavEvent } from "../nav.js";

const TABS = ["display", "sound", "controls", "folders"] as const;
type Tab = (typeof TABS)[number];

/** Where the tab and the field are kept over the reload a new language takes. */
const TAB = "options.tab";
const FOCUS = "options.focus";


const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

/** Set before anything is shown. */
let lang: Lang = "en";
let options: Options;
/** The HD tracks download and store; null when it cannot be read. */
let tracks: HdTracksInfo | null = null;
/** The name of the car on the home screen. */
let car = "";
let tab: Tab = (sessionStorage.getItem(TAB) as Tab | null) ?? "display";
/** Asked once: the game starts every driver to answer. */
let cards: Promise<string[]> | null = null;
/** Takes the next key or pad button while a control is being set. */
let capturing: ((source: string | null) => void) | null = null;

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text) made.textContent = text;
  return made;
}

function button(className: string, key: string, label: string): HTMLButtonElement {
  const made = element("button", className, label);
  made.type = "button";
  made.dataset.key = key;
  made.dataset.id = key;
  return made;
}

/** The line at the bottom: what the selected field means, or what just happened. */
function say(text: string, bad = false): void {
  const line = find<HTMLElement>("[data-message]");
  line.textContent = text;
  line.classList.toggle("bad", bad);
}

function explain(target: HTMLElement, about: string): void {
  target.addEventListener("focus", () => say(about ? t(lang, about) : ""));
}

/** The setting's name over its box, which a screen reader hears as name and value. */
function labelled(box: HTMLElement, name: string, value: HTMLButtonElement): void {
  const label = element("span", "field-name", t(lang, name));
  label.id = `name.${name}`;
  value.id = `value.${name}`;
  value.setAttribute("aria-labelledby", `${label.id} ${value.id}`);
  box.append(label, value);
}

/** A setting: its name over a box with the value and the arrow that opens the list. */
function field<T>(
  name: string,
  about: string,
  choices: Choice<T>[],
  current: T,
  change: (value: T) => Promise<void>,
  disabled = false,
): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", name, "");
  value.append(element("span", "field-value", choices.find((c) => c.value === current)?.label ?? ""), element("span", "arrow"));
  if (disabled) value.setAttribute("aria-disabled", "true");
  explain(value, about);
  value.addEventListener("click", async () => {
    if (disabled) return say(t(lang, about));
    const chosen = await dropdown(value, choices, current);
    if (chosen !== null && chosen !== current) await apply(() => change(chosen));
  });
  labelled(box, name, value);
  return box;
}

function section(key: string, ...content: HTMLElement[]): HTMLElement {
  const part = element("section");
  const body = element("div", "fields");
  body.append(...content);
  part.append(element("h2", "", t(lang, key)), body);
  return part;
}

function displayTab(): HTMLElement[] {
  const looks: Choice<boolean>[] = [
    { value: false, label: t(lang, "options.look.original") },
    { value: true, label: t(lang, "options.look.enhanced") },
  ];
  // The same values as the game's own Display page (runtime/platform/pc_settings.cpp).
  const sizes: Choice<number>[] = [0, 720, 900, 1080, 1440, 2160].map((height) => ({
    value: height,
    label: height ? `${Math.round((height * 16) / 9)} × ${height}` : t(lang, "options.resolution.screen"),
  }));
  const filters: Choice<number>[] = [1, 2, 4, 8, 16].map((samples) => ({
    value: samples,
    label: samples === 1 ? t(lang, "options.off") : `${samples}×`,
  }));
  const rates: Choice<number>[] = [0, 120, 144, 240, 1000].map((fps) => ({
    value: fps,
    label: fps === 1000 ? "Max" : String(fps || 60),
  }));
  const sharp: Choice<number>[] = ["options.off", "options.sharp.text", "options.sharp.all"].map((key, value) => ({
    value,
    label: t(lang, key),
  }));
  const lightings: Choice<CarLighting>[] = (["original", "modern"] as const).map((value) => ({ value, label: t(lang, `options.car_lighting.${value}`) }));
  const trackDetails: Choice<TrackDetail>[] = (["full", "lower"] as const).map((value) => ({ value, label: t(lang, `options.track_detail.${value}`) }));
  /** The values 0, 1, … under these texts. */
  const levels = (...keys: string[]): Choice<number>[] => keys.map((key, value) => ({ value, label: t(lang, key) }));
  /** A setting of the graphics card's drawing: Original has none. */
  const enhancedOnly = <T>(name: string, about: string, choices: Choice<T>[], current: T, change: (value: T) => Promise<void>) =>
    field(name, about, choices, current, change, !options.enhanced);
  const modes: Choice<ScreenMode>[] = (["windowed", "borderless", "fullscreen"] as const).map((mode) => ({
    value: mode,
    label: t(lang, `options.${mode}`),
  }));
  const languages: Choice<Lang>[] = [
    { value: "en", label: "English" },
    { value: "es", label: "Español" },
    { value: "fr", label: "Français" },
    { value: "zh", label: "中文" },
  ];
  const report = button("plain", "options.report", t(lang, "options.report"));
  report.addEventListener("click", () => dispatch("select"));
  const link = (key: string, page: () => Promise<void>) => {
    const made = button("plain", key, t(lang, key));
    explain(made, "");
    made.addEventListener("click", () => void page().catch(() => say(t(lang, "report.failed"), true)));
    return made;
  };
  return [
    section(
      "options.section.pc",
      field("options.look", options.enhanced ? "options.about.enhanced" : "options.about.original", looks, options.enhanced, (value) =>
        setOption({ setting: "enhanced", value }),
      ),
      enhancedOnly("options.resolution", "options.about.resolution", sizes, options.resolution, (value) =>
        setOption({ setting: "resolution", value }),
      ),
      cardField(),
      field("options.screenMode", "options.about.nextPlay", modes, options.screen_mode, (value) =>
        setOption({ setting: "screen_mode", value }),
      ),
      enhancedOnly("options.filter", "options.about.filter", filters, options.anisotropy, (value) =>
        setOption({ setting: "anisotropy", value }),
      ),
      enhancedOnly("options.fps", "options.about.fps", rates, options.fps, (value) => setOption({ setting: "fps", value })),
      enhancedOnly("options.sharp", "options.about.sharp", sharp, options.upscale_textures, (value) =>
        setOption({ setting: "upscale_textures", value }),
      ),
    ),
    section(
      "options.section.picture",
      enhancedOnly("options.clear_air", "options.about.clear_air", [{ value: false, label: t(lang, "options.off") }, { value: true, label: t(lang, "options.on") }], options.clear_air, (value) =>
        setOption({ setting: "clear_air", value }),
      ),
      enhancedOnly("options.antialiasing", "options.about.antialiasing", [{ value: 0, label: t(lang, "options.off") }, { value: 1, label: "FXAA" }, { value: 2, label: "SMAA" }], options.antialiasing, (value) =>
        setOption({ setting: "antialiasing", value }),
      ),
      ...(["colour_grade", "bloom", "vignette"] as const).map((setting) =>
        enhancedOnly(`options.${setting}`, `options.about.${setting}`, levels("options.off", "options.on"), options[setting], (value) =>
          setOption({ setting, value }),
        ),
      ),
      enhancedOnly("options.hd_art", "options.about.hd_art", [{ value: false, label: t(lang, "options.off") }, { value: true, label: t(lang, "options.on") }], options.hd_art, (value) =>
        setOption({ setting: "hd_art", value }),
      ),
      enhancedOnly("options.track_detail", "options.about.track_detail", trackDetails, options.track_detail, (value) =>
        setOption({ setting: "track_detail", value }),
      ),
      enhancedOnly("options.car_lighting", "options.about.car_lighting", lightings, options.car_lighting, (value) =>
        setOption({ setting: "car_lighting", value }),
      ),
      tracksField(),
      packField(),
    ),
    section(
      "options.section.general",
      field("options.language", options.language === "zh" ? "options.about.zh" : "options.about.language", languages, options.language, async (value) => {
        await setOption({ setting: "language", value });
        // The whole page speaks the new language at once.
        sessionStorage.setItem(FOCUS, "options.language");
        location.reload();
      }),
      carField(),
      introField(),
      serverField(),
    ),
    section("options.section.help", report, link("options.discord", discordPage), link("options.website", websitePage)),
  ];
}

/** The launcher's music or its menu sounds, heard while the list is gone through. */
function volumeField(which: "music" | "menu"): HTMLElement {
  const name = `options.volume.${which}`;
  const now = { music: options.music_volume, menu: options.menu_volume };
  const hear = (percent: number, keep: boolean) => {
    const volumes = { ...now, [which]: percent };
    return setVolumes(volumes.music, volumes.menu, keep);
  };
  const steps = [100, 90, 80, 70, 60, 50, 40, 30, 20, 10, 0, now[which]];
  const choices = [...new Set(steps)].sort((a, b) => b - a).map((value) => ({ value, label: `${value}%` }));
  const box = element("div", "field");
  const value = button("field-box", name, "");
  value.append(element("span", "field-value", `${now[which]}%`), element("span", "arrow"));
  explain(value, `options.about.volume.${which}`);
  value.addEventListener("click", async () => {
    const chosen = await dropdown(value, choices, now[which], (percent) => void hear(percent, false));
    await apply(() => hear(chosen ?? now[which], true));
  });
  labelled(box, name, value);
  return box;
}

/** The car on the home screen, chosen on its own page. */
function carField(): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", "options.car", "");
  value.append(element("span", "field-value", car));
  explain(value, "options.about.car");
  value.addEventListener("click", () => {
    sessionStorage.setItem(FOCUS, "options.car");
    sessionStorage.setItem("cars.from", "/options.html");
    location.replace("/cars.html");
  });
  labelled(box, "options.car", value);
  return box;
}

/** The graphics card that draws: the fastest, or one of those the game finds. */
function cardField(): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", "options.card", "");
  value.append(element("span", "field-value", options.graphics_card || t(lang, "options.card.auto")), element("span", "arrow"));
  if (!options.enhanced) value.setAttribute("aria-disabled", "true");
  explain(value, "options.about.card");
  value.addEventListener("click", async () => {
    if (!options.enhanced) return say(t(lang, "options.about.card"));
    // Asked for already: one list opens when the answer is there.
    if (value.getAttribute("aria-busy") === "true") return;
    value.setAttribute("aria-busy", "true");
    say(t(lang, "options.card.looking"));
    const found = await (cards ??= graphicsCards().catch(() => []));
    value.removeAttribute("aria-busy");
    // Another tab was chosen meanwhile.
    if (!value.isConnected) return;
    say(t(lang, "options.about.card"));
    // A stored card that is not in the computer now stays to be seen.
    const names = [...new Set([...found, options.graphics_card].filter(Boolean))];
    const choices: Choice<string>[] = [{ value: "", label: t(lang, "options.card.auto") }, ...names.map((name) => ({ value: name, label: name }))];
    const chosen = await dropdown(value, choices, options.graphics_card);
    if (chosen !== null && chosen !== options.graphics_card) await apply(() => setOption({ setting: "graphics_card", value: chosen }));
  });
  labelled(box, "options.card", value);
  return box;
}

/** The player's HD texture pack: picked, removed, and whose work it is. */
function packField(): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", "options.hd", "");
  value.append(element("span", "field-value", options.hd_textures.split(/[\\/]/).pop() || t(lang, "options.off")));
  if (!options.enhanced) value.setAttribute("aria-disabled", "true");
  explain(value, "options.about.hd");
  value.addEventListener("click", async () => {
    if (!options.enhanced) return say(t(lang, "options.about.hd"));
    const start = options.hd_textures.replace(/[^\\/]*$/, "");
    const picked = await pickFile({ lang, title: "options.hd.choose", start, pack: true });
    if (picked) await apply(() => setOption({ setting: "hd_textures", value: picked.path }));
  });
  labelled(box, "options.hd", value);
  if (options.hd_textures) {
    const remove = button("plain", "options.hd.remove", t(lang, "options.hd.remove"));
    remove.addEventListener("click", () => apply(() => setOption({ setting: "hd_textures", value: "" })));
    box.append(remove);
  }
  const credit = button("plain", "options.hd.credit", t(lang, "options.hd.credit"));
  credit.addEventListener("click", () => apply(hdPackPage));
  box.append(credit);
  return box;
}

/** Our own sharper track textures: on or off, size and room, Download or Remove. */
function tracksField(): HTMLElement {
  const box = field(
    "options.hd_tracks",
    options.enhanced ? "options.about.hd_tracks" : "options.hd_tracks.needs_enhanced",
    [
      { value: false, label: t(lang, "options.off") },
      { value: true, label: t(lang, "options.on") },
    ],
    options.hd_tracks ?? true,
    (value) => setOption({ setting: "hd_tracks", value }),
    !options.enhanced,
  );
  const note = (key: string, vars?: Record<string, string>, bad = false) =>
    box.append(element("span", bad ? "field-note bad" : "field-note", t(lang, key, vars)));
  if (!tracks) return box;
  const size = String(Math.ceil(tracks.size / 1e6));
  const room = String(Math.ceil(tracks.room / 1e9));
  if (!tracks.bc7) note("options.hd_tracks.no_bc7", undefined, true);
  else if (!options.enhanced) note("options.hd_tracks.needs_enhanced");
  else note("options.hd_tracks.size", { size, room });
  if (tracks.state === "ready") note("options.hd_tracks.ready");
  else if (tracks.state === "newer") note("options.hd_tracks.newer");
  else if (tracks.state === "partly") note("options.hd_tracks.partly");
  const install = () => {
    const bar = element("progress");
    bar.max = 1;
    const words = element("p", "", t(lang, "home.hd_tracks.downloading"));
    return apply(async () => {
      const unlisten = await onProgress(({ done, total }) => (bar.value = total ? done / total : 0));
      try {
        await busy(lang, hdTracksInstall(), [words, bar]);
        return { text: t(lang, "options.hd_tracks.ready") };
      } catch (error) {
        if ((error as CoreError).code === "E_CANCELLED") return { text: t(lang, "error.cancelled") };
        throw error;
      } finally {
        unlisten();
      }
    });
  };
  const offered =
    tracks.state === "none" || tracks.state === "refused" || tracks.state === "partly" || tracks.state === "downloaded" || tracks.state === "newer";
  if (tracks.bc7 && options.enhanced && offered) {
    const download = button("plain", "options.hd_tracks.download", t(lang, "options.hd_tracks.download"));
    download.addEventListener("click", () => void install());
    box.append(download);
  }
  if (tracks.installed !== null || tracks.state === "ready" || tracks.state === "partly" || tracks.state === "downloaded") {
    const remove = button("plain", "options.hd_tracks.remove", t(lang, "options.hd_tracks.remove"));
    remove.addEventListener("click", () =>
      apply(async () => {
        await hdTracksRemove();
        return { text: t(lang, "options.hd_tracks.removed") };
      }),
    );
    box.append(remove);
  }
  return box;
}

/** The intro film: the disc's own, or the player's own mp4/mkv of 1080p or more. */
function introField(): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", "options.intro", "");
  const current = options.intro_file ?? "";
  const name = current.split(/[\\/]/).pop() ?? "";
  value.append(element("span", "field-value", name || t(lang, "options.intro.disc")), element("span", "arrow"));
  explain(value, "options.about.intro");
  value.addEventListener("click", async () => {
    const choices: Choice<"disc" | "file">[] = [
      { value: "disc", label: t(lang, "options.intro.disc") },
      { value: "file", label: name || t(lang, "options.intro.file") },
    ];
    const chosen = await dropdown(value, choices, current ? "file" : "disc");
    if (chosen === null) return;
    if (chosen === "disc") {
      if (current) await apply(() => setOption({ setting: "intro_file", value: "" }));
      return;
    }
    const start = current.replace(/[^\\/]*$/, "");
    const picked = await pickFile({ lang, title: "options.intro.choose", start, video: true });
    if (picked) await apply(() => setOption({ setting: "intro_file", value: picked.path }));
  });
  labelled(box, "options.intro", value);
  const credit = button("plain", "options.intro.credit", t(lang, "options.intro.credit"));
  credit.addEventListener("click", () => void apply(() => introChannel()));
  box.append(credit);
  return box;
}

/** The mod server's address, typed or pasted on the on-screen keyboard. */
function serverField(): HTMLElement {
  const box = element("div", "field");
  const value = button("field-box", "options.server", "");
  value.append(element("span", "field-value", options.server || t(lang, "options.server.none")));
  explain(value, "options.about.server");
  value.addEventListener("click", async () => {
    const url = await askText({ lang, title: t(lang, "options.server"), value: options.server, max: 200 });
    if (url === null) return;
    await apply(async () => {
      try {
        await setServer(url);
      } catch (error) {
        if ((error as CoreError).code !== "E_SOURCE_URL") throw error;
        return { text: t(lang, "options.server.bad"), bad: true };
      }
    });
  });
  labelled(box, "options.server", value);
  return box;
}

const DPAD: Record<string, string> = { up: "↑", down: "↓", left: "←", right: "→" };
const SIGNS: Record<string, string> = { cross: "✕", circle: "○", triangle: "△", square: "□", note: "♪" };
const SHAPES: Record<string, string> = {
  cross: '<svg viewBox="0 0 16 16" class="cross"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>',
  circle: '<svg viewBox="0 0 16 16" class="circle"><circle cx="8" cy="8" r="4.2"/></svg>',
  triangle: '<svg viewBox="0 0 16 16" class="triangle"><path d="M8 3.4l4.6 8H3.4z"/></svg>',
  square: '<svg viewBox="0 0 16 16" class="square"><path d="M4.4 4.4h7.2v7.2H4.4z"/></svg>',
};

/** The PSP button in text, as a message names it. */
function pspText(name: string): string {
  if (DPAD[name]) return `D-pad ${DPAD[name]}`;
  return SIGNS[name] ?? name.toUpperCase();
}

/** The PSP button as its own face shows it. */
function pspName(name: string): HTMLElement {
  const cell = element("span", "psp-button");
  cell.id = `psp.${name}`;
  cell.setAttribute("aria-label", pspText(name));
  const shape = SHAPES[name];
  // Constants of this file only.
  if (shape) cell.innerHTML = shape;
  else cell.textContent = pspText(name);
  return cell;
}

function chips(sources: Source[]): HTMLElement[] {
  if (!sources.length) return [element("span", "none", "—")];
  return sources.map((source) => element("span", source.fixed ? "chip fixed" : "chip", sourceLabel(source.name)));
}

/** One cell of the controls table: press, then press the key or pad button for it. */
function cell(binding: Binding, device: "keys" | "pads"): HTMLButtonElement {
  const made = button("bind", `options.controls.${device === "keys" ? "keyboard" : "pad"}`, "");
  made.dataset.id = `bind.${binding.button}.${device}`;
  made.id = made.dataset.id;
  // The PSP button, the column and what is set.
  made.setAttribute("aria-labelledby", `psp.${binding.button} column.${device} ${made.id}`);
  made.append(...chips(binding[device]));
  explain(made, "options.controls.about");
  made.addEventListener("click", async () => {
    made.replaceChildren(element("span", "waiting", t(lang, device === "keys" ? "options.controls.pressKey" : "options.controls.pressPad")));
    const source = await capture(device);
    if (source === null) {
      made.replaceChildren(...chips(binding[device]));
      say(t(lang, "options.controls.about"));
      return;
    }
    await apply(async () => {
      const bound = await bindControl(binding.button, source);
      const name = sourceLabel(source);
      if (bound.result === "fixed") return { text: t(lang, "options.controls.fixed", { source: name }), bad: true };
      if (bound.result === "unknown") return { text: t(lang, "options.controls.unknown"), bad: true };
      if (!bound.lost.length) return { text: t(lang, "options.controls.set", { source: name }) };
      return { text: t(lang, "options.controls.taken", { source: name, buttons: bound.lost.map(pspText).join(", ") }), bad: true };
    });
  });
  return made;
}

/** Waits for one key or pad button; null when given up (Esc, circle, a click elsewhere). */
function capture(device: "keys" | "pads"): Promise<string | null> {
  const { promise, resolve } = Promise.withResolvers<string | null>();
  const windows = navigator.platform.startsWith("Win");
  const pop = pushScope({
    root: find("[data-panel]"),
    // Every button belongs to the capture; circle gives it up.
    handle: (nav: NavEvent) => {
      if (nav === "back") done(null);
      return true;
    },
  });
  function key(event: KeyboardEvent): void {
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (event.code === "Escape") return done(null);
    if (device === "keys") done(scancodeName(event.code, windows) ?? event.code);
  }
  function elsewhere(event: MouseEvent): void {
    event.preventDefault();
    event.stopPropagation();
    done(null);
  }
  function done(source: string | null): void {
    capturing = null;
    pop();
    window.removeEventListener("keydown", key, true);
    window.removeEventListener("click", elsewhere, true);
    if (device === "pads") void capturePad(false);
    resolve(source);
  }
  window.addEventListener("keydown", key, true);
  window.addEventListener("click", elsewhere, true);
  if (device === "pads") {
    // Circle on a pad gives up: it drives the menus anyway.
    capturing = (source) => done(source === "PadB" ? null : source);
    void capturePad(true);
  }
  return promise;
}

function controlsTab(): HTMLElement[] {
  const reset = button("plain", "options.controls.reset", t(lang, "options.controls.reset"));
  reset.addEventListener("click", () =>
    apply(async () => {
      await resetControls();
      return { text: t(lang, "options.controls.wasReset") };
    }),
  );
  if (options.controls_problem) {
    const problem = element("p", "problem", t(lang, "options.controls.problem"));
    return [section("options.section.controls", problem, reset)];
  }
  const table = element("div", "bindings");
  const column = (id: string, key: string) => {
    const head = element("span", "column", t(lang, key));
    head.id = id;
    return head;
  };
  table.append(
    element("span", "column", t(lang, "options.controls.button")),
    column("column.keys", "options.controls.keyboard"),
    column("column.pads", "options.controls.pad"),
  );
  // The triggers are pedals while no button has them (runtime/platform/input.cpp).
  for (const [action, trigger] of [["options.accelerate", "PadRightTrigger"], ["options.brake", "PadLeftTrigger"]] as const) {
    if (options.controls.some((binding) => binding.pads.some((source) => source.name === trigger))) continue;
    const pedal = element("span");
    pedal.append(element("span", "chip fixed", sourceLabel(trigger)));
    table.append(element("span", "psp-button", t(lang, action)), element("span", "none", "—"), pedal);
  }
  for (const binding of options.controls) {
    table.append(pspName(binding.button), cell(binding, "keys"), cell(binding, "pads"));
  }
  // The same values as the game's own Controls page.
  const percents = (values: number[]): Choice<number>[] => values.map((value) => ({ value, label: `${value}%` }));
  const stick = section(
    "options.section.stick",
    field("options.deadzone", "options.about.deadzone", percents([0, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50]), options.pad_deadzone, (value) =>
      setOption({ setting: "pad_deadzone", value }),
    ),
    field("options.sensitivity", "options.about.sensitivity", percents([50, 75, 100, 125, 150, 175, 200]), options.steer_sensitivity, (value) =>
      setOption({ setting: "steer_sensitivity", value }),
    ),
    field("options.pedals", "options.about.pedals", percents([100, 90, 80, 70, 60, 50, 40, 30]), options.pedal_full_at, (value) =>
      setOption({ setting: "pedal_full_at", value }),
    ),
    field("options.mouse", "", [{ value: false, label: t(lang, "options.off") }, { value: true, label: t(lang, "options.on") }], options.mouse_menu, (value) =>
      setOption({ setting: "mouse_menu", value }),
    ),
  );
  return [section("options.section.controls", table, reset), stick];
}

const MOVE_PROBLEMS: Record<string, string> = {
  E_MOVE_DEST: "options.move.dest",
  E_MOVE_SPACE: "options.move.space",
  E_PLAY_BUSY: "options.move.playing",
  E_SETUP_BUSY: "options.move.busy",
  E_MOVE_FORCED: "options.move.forced",
  E_CANCELLED: "options.move.cancelled",
};

function moveProblem(error: CoreError): string {
  const key = MOVE_PROBLEMS[error.code];
  return key ? t(lang, key) : problem(lang, error);
}

/** Moves the data, showing how far it is; the launcher starts again when it is done. */
async function move(): Promise<void> {
  const picked = await pickFile({ lang, title: "options.move.pick", start: options.data, folders: true });
  if (!picked) return;
  let to: string;
  try {
    to = await moveTarget(picked.path);
  } catch (error) {
    return say(moveProblem(error as CoreError), true);
  }
  const go = await ask(lang, t(lang, "options.move.title"), [t(lang, "options.move.confirm", { to })], [
    { value: false, key: "options.move.no" },
    { value: true, key: "options.move.yes" },
  ]);
  if (!go) return;

  const bar = element("progress");
  bar.max = 1;
  bar.value = 0;
  const unlisten = await onProgress(({ done, total }) => (bar.value = total ? done / total : 0));
  try {
    await busy(lang, moveData(picked.path), [element("p", "", t(lang, "options.move.running")), bar]);
  } catch (error) {
    say(moveProblem(error as CoreError), (error as CoreError).code !== "E_CANCELLED");
  } finally {
    unlisten();
  }
}

function foldersTab(): HTMLElement[] {
  const row = (name: string, path: string, which: Folder): HTMLElement => {
    const made = element("div", "folder");
    const open = button("plain", name, t(lang, "options.open"));
    open.dataset.id = `open.${which}`;
    explain(open, "");
    const label = element("span", "field-name", t(lang, name));
    label.id = `name.${name}`;
    open.id = `open.${which}`;
    open.setAttribute("aria-labelledby", `${label.id} ${open.id}`);
    open.addEventListener("click", () => openFolder(which).catch((error: CoreError) => say(problem(lang, error), true)));
    made.append(label, element("span", "path", path), open);
    if (which === "data") {
      const moving = button("plain", "options.move", t(lang, "options.move"));
      if (!options.movable) moving.setAttribute("aria-disabled", "true");
      explain(moving, options.movable ? "options.move.about" : "options.move.forced");
      moving.addEventListener("click", () => (options.movable ? void move() : say(t(lang, "options.move.forced"), true)));
      made.append(moving);
    }
    if (which === "converted") {
      const size = element("span", "", t(lang, "options.converted.size", { size: String(options.converted_mb) }));
      const remove = button("plain", "options.converted.delete", t(lang, "options.converted.delete"));
      explain(remove, "options.converted.about");
      remove.addEventListener("click", () =>
        deleteConverted()
          .then(() => (size.textContent = t(lang, "options.converted.size", { size: "0" })))
          .catch((error: CoreError) => say(problem(lang, error), true)),
      );
      made.append(size, remove);
    }
    return made;
  };
  return [
    section(
      "options.section.folders",
      row("options.data", options.data, "data"),
      row("options.disc", options.disc, "disc"),
      row("options.saves", options.saves, "saves"),
      row("options.converted", options.converted, "converted"),
    ),
  ];
}

const soundTab = (): HTMLElement[] => [section("options.section.sound", volumeField("music"), volumeField("menu"))];

const CONTENT: Record<Tab, () => HTMLElement[]> = { display: displayTab, sound: soundTab, controls: controlsTab, folders: foldersTab };

function focusOn(id: string | undefined): void {
  const panel = find<HTMLElement>("[data-panel]");
  const target = id ? panel.querySelector<HTMLElement>(`[data-id="${CSS.escape(id)}"]`) : null;
  (target ?? panel.querySelector<HTMLElement>("button"))?.focus();
}

/** Draws the tab again from the files, keeping the field selected. */
function draw(focus: string | undefined = (document.activeElement as HTMLElement | null)?.dataset.id): void {
  const panel = find<HTMLElement>("[data-panel]");
  const scroll = panel.scrollTop;
  panel.replaceChildren(...CONTENT[tab]());
  panel.scrollTop = scroll;
  for (const made of document.querySelectorAll<HTMLElement>("[data-tab]")) {
    made.setAttribute("aria-selected", String(made.dataset.tab === tab));
  }
  focusOn(focus);
}

interface Note {
  text: string;
  bad?: boolean;
}

/** Runs a change, shows the files as they are then and says what happened. */
async function apply(change: () => Promise<Note | void>): Promise<void> {
  const focus = (document.activeElement as HTMLElement | null)?.dataset.id;
  let note: Note | void;
  try {
    note = await change();
    options = await optionsInfo();
    tracks = await hdTracksInfo().catch(() => null);
  } catch (error) {
    note = { text: problem(lang, error), bad: true };
  }
  // Selecting the field again puts its explanation up; what happened comes after.
  draw(focus);
  if (note) say(note.text, note.bad);
}

function open(next: Tab): void {
  if (next === tab) return;
  tab = next;
  sessionStorage.setItem(TAB, tab);
  find<HTMLElement>("[data-panel]").scrollTop = 0;
  draw("");
}

function leave(): void {
  sessionStorage.removeItem(TAB);
  location.replace("/home.html");
}

async function start(): Promise<void> {
  const info = await shellInfo();
  lang = info.lang;
  await loadStrings(lang);
  localize(lang);

  for (const made of document.querySelectorAll<HTMLButtonElement>("[data-tab]")) {
    const name = made.dataset.tab as Tab;
    made.dataset.key = `options.tab.${name}`;
    made.textContent = t(lang, made.dataset.key);
    made.addEventListener("click", () => open(name));
    explain(made, "");
  }
  find<HTMLButtonElement>("[data-done]").addEventListener("click", leave);
  explain(find("[data-done]"), "options.done");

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
    root: find("[data-screen-root]"),
    handle: (nav) => {
      if (nav !== "page_left" && nav !== "page_right") return false;
      const step = nav === "page_left" ? TABS.length - 1 : 1;
      open(TABS[(TABS.indexOf(tab) + step) % TABS.length]!);
      sound("cursor");
      return true;
    },
    back: leave,
  });
  await startNav({ screen: "options", lang, problem: (message) => say(t(lang, "report.failed", { message }), true) });
  await onPadButton((source) => capturing?.(source));
  try {
    options = await optionsInfo();
    tracks = await hdTracksInfo().catch(() => null);
  } catch (error) {
    return say(problem(lang, error), true);
  }
  car = await homeCar().then((shown) => shown.name, () => "");
  await document.fonts.ready;
  draw(sessionStorage.getItem(FOCUS) ?? "");
  sessionStorage.removeItem(FOCUS);
  document.body.dataset.ready = "true";
}

void start();
