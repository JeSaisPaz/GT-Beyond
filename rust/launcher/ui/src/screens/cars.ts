// Choosing the car on the home screen: every car of the game with its picture, by maker or by words
// of its name.

import { problem } from "../components/ask.js";
import { dropdown } from "../components/dropdown.js";
import { hints } from "../components/hints.js";
import { askText } from "../components/keyboard.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import { carPictureUrl, cars, chooseCar, homeCar, shellInfo, type Car } from "../ipc.js";
import { pushScope, sound, startNav, type NavEvent } from "../nav.js";

/** Where the player came from is remembered here. */
const FROM = "cars.from";

/** Set before anything is shown. */
let lang: Lang = "en";
let all: Car[] = [];
/** "" for every maker. */
let maker = "";
let query = "";
const cards = new Map<string, HTMLButtonElement>();

const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

/** Letters and digits only, without accents: "gtr" finds "GT-R". */
const plain = (text: string): string => text.normalize("NFD").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

function note(text: string): void {
  const line = find<HTMLElement>("[data-note]");
  line.textContent = text;
  line.hidden = !text;
}

function card(car: Car): HTMLButtonElement {
  const made = document.createElement("button");
  made.type = "button";
  made.className = "car";
  made.dataset.id = car.code;
  made.dataset.key = "cars.title";
  const image = document.createElement("img");
  image.alt = "";
  // Before the source, or the web view fetches all of them.
  image.loading = "lazy";
  image.src = carPictureUrl(car.code);
  const name = document.createElement("span");
  name.textContent = car.name;
  made.append(image, name);
  made.addEventListener("click", () => void choose(car.code));
  return made;
}

/** Shows the cars of the maker that have every word of the search, the first one selected. */
function draw(): void {
  const words = query.split(/\s+/).map(plain).filter(Boolean);
  const found = all.filter((car) => {
    const text = plain(`${car.maker} ${car.name}`);
    return (!maker || car.maker === maker) && words.every((word) => text.includes(word));
  });
  const list = find<HTMLElement>("[data-list]");
  list.replaceChildren(...found.map((car) => cards.get(car.code)!));
  list.scrollTop = 0;
  find("[data-maker] .field-value").textContent = t(lang, "cars.maker", { maker: maker || t(lang, "cars.maker.all") });
  find("[data-search] .field-value").textContent = query ? t(lang, "cars.search.for", { query }) : t(lang, "cars.search");
  find("[data-count]").textContent = t(lang, "cars.count", { count: String(found.length) });
  note(found.length ? "" : t(lang, "cars.none"));
  (list.querySelector<HTMLElement>("button") ?? find<HTMLElement>("[data-maker]")).focus();
}

const makers = (): string[] => ["", ...new Set(all.map((car) => car.maker).filter(Boolean))];

async function pickMaker(): Promise<void> {
  const choices = makers().map((value) => ({ value, label: value || t(lang, "cars.maker.all") }));
  const chosen = await dropdown(find("[data-maker]"), choices, maker);
  if (chosen === null) return;
  maker = chosen;
  draw();
}

/** The next maker, or the one before. */
function turn(by: number): void {
  const names = makers();
  maker = names[(names.indexOf(maker) + by + names.length) % names.length]!;
  sound("cursor");
  draw();
}

async function search(): Promise<void> {
  const text = await askText({ lang, title: t(lang, "cars.search"), value: query, max: 40 });
  if (text === null) return;
  query = text.trim();
  // A search looks through all of them.
  if (query) maker = "";
  draw();
}

/** "" for the default car. */
async function choose(code: string): Promise<void> {
  try {
    await chooseCar(code);
    leave();
  } catch (error) {
    note(problem(lang, error));
  }
}

function leave(): void {
  const from = sessionStorage.getItem(FROM);
  sessionStorage.removeItem(FROM);
  location.replace(from ?? "/home.html");
}

function handle(nav: NavEvent): boolean {
  if (nav === "action") void search();
  else if (nav === "menu") void pickMaker();
  else if (nav === "page_left") turn(-1);
  else if (nav === "page_right") turn(1);
  else return false;
  return true;
}

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  find("[data-maker]").addEventListener("click", () => void pickMaker());
  find("[data-search]").addEventListener("click", () => void search());
  find("[data-default]").addEventListener("click", () => void choose(""));
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "action", key: "cars.search" },
      { button: "menu", key: "cars.hint.maker" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({ root: find("main"), handle, back: leave });
  await startNav({ screen: "cars", lang, problem: (message) => note(t(lang, "report.failed", { message })) });
  await document.fonts.ready;
  try {
    all = await cars();
    for (const car of all) cards.set(car.code, card(car));
    draw();
    const chosen = cards.get((await homeCar()).code);
    chosen?.setAttribute("aria-current", "true");
    chosen?.focus();
  } catch (error) {
    note(problem(lang, error));
    find<HTMLElement>("[data-default]").focus();
  }
  document.body.dataset.ready = "true";
}

void start();
