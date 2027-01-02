// The Workshop: the server's mods as folders, one mod's page, a package file from this computer,
// and sending your own. Everything the server says reaches the page as text only.

import { areaWords } from "../components/areas.js";
import { ask, askPermission, askWider, busy, confirmInstall, downloading, offerUpdate, problem, reason } from "../components/ask.js";
import { pickFile } from "../components/files.js";
import { hints } from "../components/hints.js";
import { askText } from "../components/keyboard.js";
import { updateNews } from "../components/news.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import {
  createPreset,
  setEnabled,
  shellInfo,
  workshopAccount,
  workshopIcon,
  workshopInstall,
  workshopFilePlan,
  workshopInstallFile,
  workshopMine,
  workshopMod,
  workshopPlan,
  workshopPrompt,
  workshopPublish,
  workshopSearch,
  workshopSignIn,
  workshopUpdate,
  type CoreError,
  type Named,
  type PermissionPrompt,
  type RemoteCard,
  type Submission,
  type Widening,
  type WorkshopPage,
} from "../ipc.js";
import { pushScope, startNav, type NavEvent } from "../nav.js";

/** Set before anything is shown. */
let lang: Lang = "en";
const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

type Tab = "browse" | "publish";
let tab: Tab = "browse";
let query = "";
let found: WorkshopPage = { mods: [], page: 1, per_page: 20, total: 0 };
/** The mod whose page is open. */
let open: RemoteCard | null = null;
/** The newest request for the list, a mod's page or the Publish tab; answers to older ones are dropped. */
let asked = 0;
/** Pictures already fetched, by id and version; null for a mod without one. */
const pictures = new Map<string, Promise<string | null>>();

const say = (message: string): void => {
  find("[data-status]").textContent = message;
};

/** A sentence in place of the content: no server, no connection, or nothing found. */
function note(text: string): void {
  const line = find<HTMLElement>("[data-note]");
  line.textContent = text;
  line.hidden = !text;
}

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text?: string): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

function button(key: string, run: () => void, label = t(lang, key)): HTMLButtonElement {
  const made = element("button", "small", label);
  made.type = "button";
  made.dataset.key = key;
  made.addEventListener("click", run);
  return made;
}

function picture(mod: RemoteCard): HTMLElement {
  const art = element("span", "card-art");
  const key = `${mod.id}@${mod.latest_version}`;
  let url = pictures.get(key);
  if (!url) {
    url = workshopIcon(mod.id, mod.latest_version).then(
      (bytes) => (bytes.byteLength ? URL.createObjectURL(new Blob([bytes], { type: "image/png" })) : null),
      () => {
        // Asked again next time.
        pictures.delete(key);
        return null;
      },
    );
    pictures.set(key, url);
  }
  void url.then((source) => {
    if (!source) return;
    const image = element("img");
    image.alt = "";
    image.src = source;
    art.append(image);
  });
  return art;
}

function badges(mod: RemoteCard): HTMLElement {
  const all = element("span", "card-badges");
  if (mod.unsafe) all.append(element("span", "badge badge-unsafe", t(lang, "mods.badge.unsafe")));
  if (mod.enhancement) all.append(element("span", "badge", t(lang, "mods.badge.enhancement")));
  return all;
}

const stateOf = (mod: RemoteCard): string =>
  mod.update ? t(lang, "workshop.update.waiting") : mod.installed ? t(lang, "workshop.installed") : "";

/** Whose mod it says it is, and who sent it. */
const byline = (mod: RemoteCard): string =>
  mod.publisher
    ? t(lang, "workshop.byPublisher", { author: mod.author, publisher: mod.publisher })
    : t(lang, "workshop.by", { author: mod.author });

function card(mod: RemoteCard): HTMLButtonElement {
  const card = element("button", "card card-grid");
  card.type = "button";
  card.dataset.id = mod.id;
  card.dataset.key = "workshop.title";
  card.setAttribute("aria-pressed", String(mod.installed !== null));
  card.append(
    picture(mod),
    element("span", "card-name", mod.name),
    element("span", "card-version", byline(mod)),
    badges(mod),
    element("span", "card-switch", stateOf(mod)),
  );
  const areas = areaWords(lang, mod.areas);
  if (areas.length) card.append(element("span", "card-areas", areas.join(" · ")));
  card.addEventListener("click", () => void showMod(mod.id));
  return card;
}

/** Shows one of the three parts, with its tab lit. */
function show(part: "list" | "page" | "send"): void {
  find<HTMLElement>("[data-list]").hidden = part !== "list";
  find<HTMLElement>("[data-page]").hidden = part !== "page";
  find<HTMLElement>("[data-send]").hidden = part !== "send";
  for (const name of ["browse", "publish"] as const) {
    if (name === tab) find(`[data-${name}]`).setAttribute("aria-current", "page");
    else find(`[data-${name}]`).removeAttribute("aria-current");
  }
}

const cardsShown = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>("[data-mods] .card")];

/** Fetches and shows a page of the list; the focus goes to `focus`, else to the first card. */
async function browse(page = found.page, focus = ""): Promise<void> {
  tab = "browse";
  open = null;
  show("list");
  const request = ++asked;
  const list = find<HTMLElement>("[data-mods]");
  const pager = find<HTMLElement>("[data-pager]");
  find("[data-search]").textContent = query ? t(lang, "workshop.search.for", { query }) : t(lang, "workshop.search");
  note(t(lang, "workshop.loading"));
  try {
    const answer = await workshopSearch(query, page);
    if (request !== asked) return;
    found = answer;
    note(found.mods.length ? "" : t(lang, "workshop.none"));
  } catch (error) {
    if (request !== asked) return;
    found = { mods: [], page: 1, per_page: found.per_page, total: 0 };
    note(problem(lang, error));
  }
  list.replaceChildren(...found.mods.map(card));
  const pages = Math.ceil(found.total / found.per_page);
  pager.hidden = pages < 2;
  find("[data-pages]").textContent = t(lang, "workshop.pages", { page: String(found.page), pages: String(pages) });
  find<HTMLElement>("[data-prev]").hidden = found.page <= 1;
  find<HTMLElement>("[data-next]").hidden = found.page >= pages;
  const cards = cardsShown();
  (cards.find((c) => c.dataset.id === focus) ?? cards[0] ?? find<HTMLElement>("[data-file]")).focus();
}

function turn(by: number): void {
  const page = found.page + by;
  if (tab === "browse" && !open && page >= 1 && page <= Math.ceil(found.total / found.per_page)) void browse(page);
}

/** A line for each mod that this one needs, which leads to it. */
function needs(mod: RemoteCard): HTMLElement[] {
  return (mod.needs ?? []).map(({ id, name, author }) => {
    if (!name) return element("p", "", t(lang, "workshop.needs.gone", { id }));
    return button("workshop.needs", () => void showMod(id), t(lang, "workshop.needs", { name, author: author ?? "" }));
  });
}

function drawMod(mod: RemoteCard): void {
  const text = element("div", "modpage-text");
  const version = mod.installed && mod.installed !== mod.latest_version ? "workshop.version.have" : "workshop.version";
  text.append(
    element("h2", "", mod.name),
    element("p", "", byline(mod)),
    element("p", "", t(lang, version, { version: mod.latest_version, installed: mod.installed ?? "" })),
    element("p", "", mod.summary),
  );
  if (mod.source) text.append(element("p", "", t(lang, "workshop.source", { source: mod.source })));
  text.append(...needs(mod));
  const areas = areaWords(lang, mod.areas);
  // One paragraph: a small window shows only a few lines here.
  if (areas.length) text.append(element("p", "", `${t(lang, "area.title")} ${areas.join(" · ")}`));
  if (mod.unsafe) text.append(element("p", "warn", t(lang, "perm.unsafe")));
  if (mod.enhancement) text.append(element("p", "", t(lang, "mods.badge.enhancement")));
  if (mod.permissions.length) {
    text.append(element("p", "", t(lang, "workshop.asks")));
    text.append(...mod.permissions.map((permission) => element("p", "", `• ${t(lang, `perm.${permission}`)}`)));
  }
  const row = element("div", "toolbar");
  if (mod.update) row.append(button("workshop.update", () => void update()));
  else if (!mod.installed) row.append(button("workshop.install", () => void install(mod)));
  else text.append(element("p", "", t(lang, "workshop.installed")));
  row.append(button("close", closeMod));
  find("[data-page]").replaceChildren(picture(mod), text, row);
  row.querySelector("button")!.focus();
}

async function showMod(id: string): Promise<void> {
  const request = ++asked;
  try {
    say("");
    const mod = await workshopMod(id);
    if (request !== asked) return;
    open = mod;
    note("");
    show("page");
    drawMod(mod);
  } catch (error) {
    if (request === asked) say(problem(lang, error));
  }
}

function closeMod(): void {
  if (open) void browse(found.page, open.id);
}

/** Runs `work`; when the preset is Vanilla, which takes no mods, offers to make one first. */
async function intoPreset(work: () => Promise<void>): Promise<void> {
  try {
    say("");
    await work();
  } catch (error) {
    if ((error as CoreError).code !== "E_PROFILE_LOCKED") return refused(error);
    const name = await askText({ lang, title: t(lang, "workshop.preset"), max: 64 });
    if (!name?.trim()) return;
    try {
      await createPreset(name, null);
      await work();
    } catch (again) {
      await refused(again);
    }
  }
}

async function refused(error: unknown): Promise<void> {
  say(problem(lang, error));
  if (await offerUpdate(lang, error)) return;
  const why = reason(error);
  if (why) await ask(lang, problem(lang, error), [why], [{ value: true, key: "close" }]);
}

/**
 * Asks what `added` need, from `prompt` on. A "no" turns all of them off again; leaving the
 * question keeps them waiting, to be allowed on the Mods screen.
 */
async function allow(added: Named[], prompt: PermissionPrompt | null): Promise<void> {
  while (prompt) {
    const answer = await askPermission(lang, prompt);
    if (answer === null) break;
    if (!answer) {
      for (const mod of added) await setEnabled(mod.id, false);
      return say(t(lang, "workshop.declined"));
    }
    prompt = await workshopPrompt(added.map((mod) => mod.id));
  }
  if (added.length) say(t(lang, "workshop.added", { names: added.map((mod) => mod.name).join(", ") }));
}

function install(mod: RemoteCard): Promise<void> {
  return intoPreset(async () => {
    if (!(await confirmInstall(lang, await busy(lang, workshopPlan(mod.id))))) return;
    const { added, prompt } = await downloading(lang, workshopInstall(mod.id));
    await allow(added, prompt);
    await showAgain();
  });
}

/** The open page, or the list, read again after the preset changed; the message stays. */
async function showAgain(): Promise<void> {
  const message = find("[data-status]").textContent ?? "";
  if (open) await showMod(open.id);
  else if (tab === "browse") await browse();
  say(message);
}

async function update(): Promise<void> {
  try {
    say("");
    const accept: Widening[] = [];
    const updated = new Set<string>();
    const unsigned = new Set<string>();
    for (;;) {
      const report = await downloading(lang, workshopUpdate(accept));
      report.updated.forEach((id) => updated.add(id));
      report.unsigned?.forEach((id) => unsigned.add(id));
      const all = { ...report, updated: [...updated], unsigned: [...unsigned] };
      const news = report.offline ? [t(lang, "error.offline")] : updateNews(lang, all);
      say(news.join(" "));
      if (report.ask) {
        if (await askPermission(lang, report.ask)) continue;
        break;
      }
      let more = false;
      for (const wider of report.widened ?? []) {
        if (await askWider(lang, wider)) {
          accept.push(wider);
          more = true;
        }
      }
      if (more) continue;
      for (const [, error] of report.failed) if (await offerUpdate(lang, error)) break;
      break;
    }
    await showAgain();
  } catch (error) {
    await refused(error);
  }
}

async function fromFile(): Promise<void> {
  const file = await pickFile({ lang, title: "workshop.file.title", start: "", mods: true });
  if (!file) return;
  await intoPreset(async () => {
    if (!(await confirmInstall(lang, await busy(lang, workshopFilePlan(file.path), [], false)))) return;
    const mod = await busy(lang, workshopInstallFile(file.path), [], false);
    for (;;) {
      const { also, prompt } = await setEnabled(mod.id, true);
      if (!prompt) {
        say(t(lang, "workshop.added", { names: [...also, mod.name].join(", ") }));
        break;
      }
      // Not allowed: it stays installed and off.
      if (!(await askPermission(lang, prompt))) return say(t(lang, "workshop.kept", { name: mod.name }));
    }
    await showAgain();
  });
}

async function search(): Promise<void> {
  const text = await askText({ lang, title: t(lang, "workshop.search"), value: query, max: 64 });
  if (text === null) return;
  query = text.trim();
  await browse(1);
}

const review = (sent: Submission): string =>
  sent.pulled
    ? t(lang, "workshop.review.pulled")
    : t(lang, `workshop.review.${sent.review_state}`, { reason: sent.review_reason ?? "" });

function submission(sent: Submission): HTMLButtonElement {
  const row = element("button", "row");
  row.type = "button";
  row.dataset.key = "workshop.publish";
  row.dataset.state = sent.pulled ? "pulled" : sent.review_state;
  row.append(element("span", "row-name", `${sent.name} ${sent.version}`), element("span", "preset-state", review(sent)));
  // The reason of a refusal can be longer than a row.
  row.addEventListener("click", () => {
    void ask(lang, `${sent.name} ${sent.version}`, [review(sent)], [{ value: true, key: "close" }]);
  });
  return row;
}

/** The Publish tab: sign in first, then a folder to send and what was sent before. */
async function publishing(): Promise<void> {
  tab = "publish";
  open = null;
  const request = ++asked;
  show("send");
  note("");
  say("");
  const signIn = find<HTMLElement>("[data-signin]");
  const folder = find<HTMLElement>("[data-folder]");
  const list = find<HTMLElement>("[data-mine]");
  signIn.hidden = folder.hidden = list.hidden = true;
  try {
    const login = await workshopAccount();
    if (request !== asked) return;
    find("[data-account]").textContent = login === null ? "" : t(lang, "workshop.signed", { name: login });
    signIn.hidden = login !== null;
    folder.hidden = login === null;
    (login === null ? signIn : folder).focus();
    if (login === null) return;
    const mine = await workshopMine();
    if (request !== asked) return;
    list.replaceChildren(...mine.map(submission));
    list.hidden = mine.length === 0;
  } catch (error) {
    if (request !== asked) return;
    note(problem(lang, error));
    find<HTMLElement>("[data-publish]").focus();
  }
}

async function signIn(): Promise<void> {
  try {
    say("");
    await busy(lang, workshopSignIn(), [element("p", "", t(lang, "workshop.signin.browser"))]);
    await publishing();
  } catch (error) {
    say(problem(lang, error));
  }
}

async function send(): Promise<void> {
  const folder = (await pickFile({ lang, title: "workshop.folder.title", start: "", folders: true }))?.path;
  if (folder === undefined) return;
  const go = await ask(lang, t(lang, "workshop.send.title"), [folder, t(lang, "workshop.send.about")], [
    { value: false, key: "work.cancel" },
    { value: true, key: "workshop.send" },
  ]);
  if (!go) return;
  try {
    say("");
    const sent = await downloading(lang, workshopPublish(folder));
    await publishing();
    const state = t(lang, `workshop.review.${sent.review_state}`, { reason: sent.review_reason ?? "" });
    say(t(lang, "workshop.sent", { name: `${sent.id} ${sent.version}`, state }));
  } catch (error) {
    await refused(error);
  }
}

function handle(nav: NavEvent): boolean {
  if (nav === "action") void search();
  else if (nav === "menu") void fromFile();
  else if (nav === "page_left") turn(-1);
  else if (nav === "page_right") turn(1);
  else return false;
  return true;
}

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  const actions: [string, () => void][] = [
    ["[data-browse]", () => void browse(1)],
    ["[data-publish]", () => void publishing()],
    ["[data-search]", () => void search()],
    ["[data-file]", () => void fromFile()],
    ["[data-prev]", () => turn(-1)],
    ["[data-next]", () => turn(1)],
    ["[data-signin]", () => void signIn()],
    ["[data-folder]", () => void send()],
  ];
  for (const [selector, run] of actions) find(selector).addEventListener("click", run);
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "action", key: "workshop.search" },
      { button: "menu", key: "workshop.file" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  const back = () => (open ? closeMod() : location.replace("/home.html"));
  pushScope({ root: document.body, handle, back });
  await startNav({ screen: "workshop", lang, problem: (message) => say(t(lang, "report.failed", { message })) });
  await browse(1);
  document.body.dataset.ready = "true";
}

void start();
