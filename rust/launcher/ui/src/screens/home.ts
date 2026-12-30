// The home screen, laid out as the PSP's: a large Play tile and four smaller ones, the ticker
// below. The car on Play's tray, which the player chooses, the background and the sounds come from the player's disc; the
// other pictures are ours.

import { hints } from "../components/hints.js";
import { ask, askPermission, askWider, busy, offerUpdate, problem } from "../components/ask.js";
import { confirmQuit } from "../components/quit.js";
import { updateNews } from "../components/news.js";
import { offerNewer } from "../components/newer.js";
import { Ticker } from "../components/ticker.js";
import { tile, type TileSpec } from "../components/tile.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import {
  artPicture,
  carPictureUrl,
  homeCar,
  homeMusic,
  onCarDrawn,
  onPad,
  onProgress,
  openLog,
  play,
  shellInfo,
  workshopUpdate,
  type CoreError,
  type LiveryProblem,
  type UpdateReport,
  type Widening,
} from "../ipc.js";
import { pushScope, startNav } from "../nav.js";

const TILES: TileSpec[] = [
  { id: "play" },
  { id: "mods" },
  { id: "workshop" },
  { id: "learn" },
  { id: "options" },
];

/** Set before anything is shown. */
let lang: Lang = "en";
/** Where the tile to select on return is remembered; CAR for the car button. */
const RETURN = "home.tile";
const CAR = "car";

const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

function clock(): void {
  const face = find("[data-clock]");
  const tick = () => {
    face.textContent = new Date().toLocaleTimeString(lang, { hour: "2-digit", minute: "2-digit" });
  };
  tick();
  setInterval(tick, 5000);
}

/** Shows a picture of the disc; false, and the place stays empty, without it. */
async function picture(image: HTMLImageElement, key: string): Promise<boolean> {
  const bytes = await artPicture(key).catch(() => null);
  if (!bytes) return false;
  image.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  await image.decode().catch(() => {});
  image.hidden = false;
  return true;
}

/** Puts a picture of the car on Play's tray; false without it. The game's drawing stays once it is there. */
async function putCar(code: string, big: boolean): Promise<boolean> {
  const next = document.createElement("img");
  next.className = big ? "icon portrait" : "icon";
  next.alt = "";
  next.src = carPictureUrl(code, big);
  try {
    await next.decode();
  } catch {
    return false;
  }
  const image = find(".gtile-play .icon");
  if (big || !image.matches(".portrait")) image.replaceWith(next);
  return true;
}

/** The player's car: as the game itself draws it, until then the disc's small picture. */
async function playCar(name: HTMLElement): Promise<void> {
  const drawn = new Set<string>();
  let code = "";
  await onCarDrawn((ready) => {
    drawn.add(ready);
    if (ready === code) void putCar(code, true);
  });
  const car = await homeCar().catch(() => null);
  if (!car) return;
  code = car.code;
  name.textContent = car.name;
  if ((car.drawn || drawn.has(code)) && (await putCar(code, true))) return;
  await putCar(code, false);
}

/** These stop Play; the mods screen names them and has the buttons for them. */
const MOD_PROBLEMS = ["E_CONFLICT", "E_PATCH_CONFLICT", "E_PATCH_OVERLAP", "E_CAR_ID", "E_PERMISSION_DENIED"];

/** What the update before the game did goes on the ticker; a held update is asked about. */
async function tell(update: UpdateReport, ticker: Ticker): Promise<void> {
  const news = updateNews(lang, update);
  if (update.offline) news.push(t(lang, "play.offline"));
  if (update.ask && (await askPermission(lang, update.ask))) news.push(t(lang, "play.nextTime"));
  // Updates that change more: asked once after a game; the Workshop's Update asks again.
  const accept: Widening[] = [];
  for (const wider of update.widened ?? []) {
    const later = `later:${wider.id}@${wider.version}`;
    if (localStorage.getItem(later)) continue;
    const answer = await askWider(lang, wider);
    if (answer) accept.push(wider);
    else if (answer === false) localStorage.setItem(later, "1");
  }
  if (accept.length) {
    try {
      news.push(...updateNews(lang, await busy(lang, workshopUpdate(accept))));
    } catch (error) {
      news.push(problem(lang, error));
    }
  }
  // Said together: the ticker holds one message.
  if (news.length) ticker.say(news.join(" "));
  for (const [, error] of update.failed) if (await offerUpdate(lang, error)) break;
}

type AfterCrash = "again" | "plain" | "log";

/** How the game stopped, in words: its exit code or the signal that ended it. */
function stopped(status: string): string {
  const exit = /^(?:exit status: )?(\d+)$/.exec(status.trim());
  if (exit) return t(lang, "play.crashed.exit", { code: exit[1]! });
  return t(lang, "play.crashed.signal", { signal: status.replace(/^(?:signal: )?/, "") });
}

/** What to do about a game that did not end well. Its mods cannot be told apart, so all are named. */
function askAfterCrash(crash: { status: string; message: string | null; log: string; mods: string[] }): Promise<AfterCrash | null> {
  const lines = [t(lang, "play.crashed.detail", { status: stopped(crash.status), path: crash.log })];
  if (crash.mods.length) lines.unshift(t(lang, "play.crashed.mods", { names: crash.mods.join(", ") }));
  // The game's own words are English; a known reason is said in the player's language, others stay in the log.
  if (crash.message && /^the game's font files/i.test(crash.message)) lines.unshift(t(lang, "play.crashed.fonts"));
  return ask<AfterCrash | null>(lang, t(lang, "play.crashed"), lines, [
    { value: "again", key: "play.again" },
    ...(crash.mods.length ? [{ value: "plain" as const, key: "play.withoutMods" }] : []),
    { value: "log", key: "play.openLog" },
    { value: null, key: "close" },
  ]);
}

/** No driver can show a picture: said in the player's words, without the game's exit code. */
function askWithoutGraphics(): Promise<AfterCrash | null> {
  return ask<AfterCrash | null>(lang, t(lang, "play.failed"), [t(lang, "play.noGraphics")], [
    { value: "again", key: "play.again" },
    { value: "log", key: "play.openLog" },
    { value: null, key: "close" },
  ]);
}

/** Shows how many cars are painted while they are, with a button to stop. The answer takes it away. */
async function showPainting(): Promise<() => void> {
  let done: (() => void) | undefined;
  const words = document.createElement("p");
  words.setAttribute("role", "status");
  const unlisten = await onProgress((now) => {
    if (now.done >= now.total) {
      done?.();
      done = undefined; // a game that starts again may paint again
      return;
    }
    words.textContent = t(lang, "play.painting", { now: String(now.done + 1), all: String(now.total) });
    if (done) return;
    const { promise, resolve } = Promise.withResolvers<void>();
    done = resolve;
    void busy(lang, promise, [words]);
  });
  return () => {
    unlisten();
    done?.();
  };
}

/** Which liveries were left out, and why as far as the player can do something. */
async function tellLiveries(left: LiveryProblem[]): Promise<void> {
  const why = (code: string): string => {
    if (code === "E_LIVERY_IO") return t(lang, "play.livery.disk");
    return t(lang, code === "E_LIVERY_OTHER_CAR" || code === "E_PSP_NO_CAR" ? "play.livery.car" : "play.livery.broken");
  };
  const lines = left.map((p) => t(lang, "play.livery", { livery: p.livery ? `${p.name}: ${p.livery}` : p.name, why: why(p.code) }));
  await ask(lang, t(lang, "play.liveries"), [...new Set(lines)], [{ value: true, key: "close" }]);
}

/** Whether a game is being started: the other tiles, the car and Quit wait for it. */
const held = (): boolean => find("[data-tiles]").getAttribute("aria-busy") === "true";
const hold = (on: boolean): void => find("[data-tiles]").setAttribute("aria-busy", String(on));

/** The window hides while the game runs; a game that did not end well is told about. */
async function playGame(button: HTMLButtonElement, ticker: Ticker, withoutMods = false): Promise<void> {
  // A second press before the window is gone must not start a second game, and the screen stays until
  // the game has answered: what it says is told here.
  button.disabled = true;
  hold(true);
  const back = () => {
    hold(false);
    button.disabled = false;
    button.focus();
    // The game ended the drawing of the car: once more, `car-drawn` tells when it is there.
    if (!document.querySelector(".gtile-play .portrait")) void homeCar().catch(() => null);
  };
  ticker.say(t(lang, "play.starting"));
  const painted = await showPainting();
  try {
    const outcome = await play(withoutMods).finally(painted);
    back();
    const next =
      outcome.result === "crashed" ? await askAfterCrash(outcome) : outcome.result === "no_graphics" ? await askWithoutGraphics() : null;
    // A system without an editor for it: at least say why nothing opened.
    if (next === "log") await openLog().catch((error: CoreError) => ticker.say(problem(lang, error)));
    if (outcome.update) await tell(outcome.update, ticker);
    if (outcome.liveries.length) await tellLiveries(outcome.liveries);
    if (next === "again" || next === "plain") await playGame(button, ticker, next === "plain" || withoutMods);
  } catch (error) {
    back();
    const { code } = error as CoreError;
    // The player stopped the painting.
    if (code === "E_CANCELLED") return ticker.say("");
    if (MOD_PROBLEMS.includes(code)) return location.replace("/mods.html");
    if (await offerUpdate(lang, error)) return;
    await ask(lang, t(lang, "play.failed"), [problem(lang, error)], [{ value: true, key: "close" }]);
  }
}

async function start(): Promise<void> {
  const info = await shellInfo();
  lang = info.lang;
  await loadStrings(lang);
  localize(lang);
  clock();

  const ticker = new Ticker(find("[data-ticker]"));
  const tiles = find<HTMLElement>("[data-tiles]");
  const buttons = TILES.map((spec) => {
    const name = t(lang, `home.${spec.id}`);
    const button = tile(spec, name);
    button.addEventListener("focus", () => {
      ticker.say(t(lang, `home.${spec.id}.about`));
    });
    button.addEventListener("click", () => {
      if (held()) return;
      if (spec.id === "play") void playGame(button, ticker);
      else {
        sessionStorage.setItem(RETURN, spec.id);
        location.replace(`/${spec.id}.html`);
      }
    });
    return button;
  });
  // Over Play's tray: whose car stands there, and the way to another one.
  const change = document.createElement("button");
  change.type = "button";
  change.className = "car-choice";
  change.dataset.key = "home.car";
  const carName = document.createElement("span");
  const label = document.createElement("span");
  label.className = "car-change";
  label.textContent = t(lang, "home.car");
  change.append(label, carName);
  change.addEventListener("focus", () => ticker.say(t(lang, "home.car.about")));
  change.addEventListener("click", () => {
    if (held()) return;
    sessionStorage.setItem(RETURN, CAR);
    location.replace("/cars.html");
  });
  tiles.append(...buttons, change);

  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "back", key: "hint.quit" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({ root: tiles, back: () => void (held() || confirmQuit(lang)) });
  await startNav({ screen: "home", lang, problem: (message) => ticker.say(t(lang, "report.failed", { message })) });
  await onPad((name) => ticker.say(t(lang, "home.pad", { name })));
  await Promise.all([document.fonts.ready, picture(find("[data-background]"), "bg.top"), playCar(carName)]);
  // Coming back, the tile the player went in by is selected.
  const from = sessionStorage.getItem(RETURN);
  sessionStorage.removeItem(RETURN);
  (from === CAR ? change : buttons[Math.max(0, TILES.findIndex((spec) => spec.id === from))]!).focus();
  ticker.say(t(lang, "home.welcome", { version: info.version }));
  document.body.dataset.ready = "true";
  void offerNewer(lang, held);
  await homeMusic();
}

void start();
