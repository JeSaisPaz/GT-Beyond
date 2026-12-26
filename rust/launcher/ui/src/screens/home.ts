// The home screen, laid out as the PSP's: a large Play tile and four smaller ones, the ticker
// below. The car on Play's tray, the background and the sounds come from the player's disc; the
// other pictures are ours.

import { hints } from "../components/hints.js";
import { ask, askPermission, problem } from "../components/ask.js";
import { confirmQuit } from "../components/quit.js";
import { updateNews } from "../components/news.js";
import { Ticker } from "../components/ticker.js";
import { tile, type TileSpec } from "../components/tile.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import { artPicture, homeMusic, onPad, openLog, play, shellInfo, showCars, type CoreError, type UpdateReport } from "../ipc.js";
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
/** Where the tile to select on return is remembered. */
const RETURN = "home.tile";

const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

function clock(): void {
  const face = find("[data-clock]");
  const tick = () => {
    face.textContent = new Date().toLocaleTimeString(lang, { hour: "2-digit", minute: "2-digit" });
  };
  tick();
  setInterval(tick, 5000);
}

/** The car on Play's tray: drawn by the game itself, else the disc's small picture of it. */
const PORTRAIT = "car.portrait";
const CAR = "car.r34_gtr_v_99";

/** Shows a picture of the disc; false, and the place stays empty, without it. */
async function picture(image: HTMLImageElement, key: string): Promise<boolean> {
  const bytes = await artPicture(key).catch(() => null);
  if (!bytes) return false;
  image.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  await image.decode().catch(() => {});
  image.hidden = false;
  return true;
}

async function playCar(): Promise<void> {
  const image = find<HTMLImageElement>(".gtile-play .icon");
  image.classList.add("portrait");
  if (await picture(image, PORTRAIT)) return;
  image.classList.remove("portrait");
  const cars = await showCars().catch(() => []);
  const car = cars.find((slide) => slide.key === CAR) ?? cars[0];
  if (car) await picture(image, car.key);
}

const discPictures = () => Promise.all([picture(find("[data-background]"), "bg.top"), playCar()]);

/** These stop Play; the mods screen names them and has the buttons for them. */
const MOD_PROBLEMS = ["E_CONFLICT", "E_PATCH_CONFLICT", "E_PATCH_OVERLAP", "E_PERMISSION_DENIED"];

/** What the update before the game did goes on the ticker; a held update is asked about. */
async function tell(update: UpdateReport, ticker: Ticker): Promise<void> {
  const news = updateNews(lang, update);
  if (update.offline) news.push(t(lang, "play.offline"));
  if (update.ask && (await askPermission(lang, update.ask))) news.push(t(lang, "play.nextTime"));
  // Said together: the ticker holds one message.
  if (news.length) ticker.say(news.join(" "));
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

/** The window hides while the game runs; a game that did not end well is told about. */
async function playGame(button: HTMLButtonElement, ticker: Ticker, withoutMods = false): Promise<void> {
  // A second press before the window is gone must not start a second game.
  button.disabled = true;
  const back = () => {
    button.disabled = false;
    button.focus();
  };
  ticker.say(t(lang, "play.starting"));
  try {
    const outcome = await play(withoutMods);
    back();
    const next =
      outcome.result === "crashed" ? await askAfterCrash(outcome) : outcome.result === "no_graphics" ? await askWithoutGraphics() : null;
    // A system without an editor for it: at least say why nothing opened.
    if (next === "log") await openLog().catch((error: CoreError) => ticker.say(problem(lang, error)));
    if (outcome.update) await tell(outcome.update, ticker);
    if (next === "again" || next === "plain") await playGame(button, ticker, next === "plain" || withoutMods);
  } catch (error) {
    back();
    const { code } = error as CoreError;
    if (MOD_PROBLEMS.includes(code)) return location.replace("/mods.html");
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
      if (spec.id === "play") void playGame(button, ticker);
      else {
        sessionStorage.setItem(RETURN, spec.id);
        location.replace(`/${spec.id}.html`);
      }
    });
    return button;
  });
  tiles.append(...buttons);

  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "back", key: "hint.quit" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({ root: tiles, back: () => confirmQuit(lang) });
  await startNav({ screen: "home", lang, problem: (message) => ticker.say(t(lang, "report.failed", { message })) });
  await onPad((name) => ticker.say(t(lang, "home.pad", { name })));
  await Promise.all([document.fonts.ready, discPictures()]);
  // Coming back, the tile the player went in by is selected.
  const from = sessionStorage.getItem(RETURN);
  sessionStorage.removeItem(RETURN);
  buttons[Math.max(0, TILES.findIndex((spec) => spec.id === from))]!.focus();
  ticker.say(t(lang, "home.welcome", { version: info.version }));
  document.body.dataset.ready = "true";
  await homeMusic();
}

void start();
