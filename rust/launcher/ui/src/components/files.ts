// Our own file browser: the system's file dialog cannot be driven with a controller.
// File and folder names are untrusted text: they reach the page through textContent only.

import { t, type Lang } from "../i18n.js";
import { listDir, type Entry, type Listing } from "../ipc.js";
import { pushScope, sound, type NavEvent } from "../nav.js";
import { hints } from "./hints.js";
import { problem as errorProblem } from "./ask.js";

/** Rows the shoulder buttons jump. */
const PAGE = 8;

export interface PickOptions {
  lang: Lang;
  /** Key of the dialog's title. */
  title: string;
  /** The folder to open at; the home folder for "". */
  start: string;
  /** Picks a folder instead of a disc image: files are not shown. */
  folders?: boolean;
  /** Picks a mod package instead of a disc image. */
  mods?: boolean;
  /** Shows zip files (a texture pack) instead of disc images. */
  pack?: boolean;
  /** Shows mp4 and mkv films instead of disc images. */
  video?: boolean;
}

export interface Picked {
  /** The file, or the folder when picking folders. */
  path: string;
  name: string;
  /** The folder it is in (or itself). */
  folder: string;
}

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className = ""): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  if (className) made.className = className;
  return made;
}

/** Shows the browser; null when closed with circle. */
export function pickFile({ lang, title, start, folders = false, mods = false, pack = false, video = false }: PickOptions): Promise<Picked | null> {
  const dialog = element("dialog", "files panel");
  const header = element("header");
  const heading = element("h2");
  heading.dataset.i18n = title;
  heading.textContent = t(lang, title);
  dialog.setAttribute("aria-label", heading.textContent);
  const where = element("p", "files-path");
  header.append(heading, where);
  const list = element("div", "files-list");
  const problem = element("p", "files-problem");
  problem.setAttribute("role", "alert");
  const footer = element("footer", "hints");
  footer.dataset.hintsFiles = "";
  dialog.append(header, list, problem, footer);
  hints(
    footer,
    [
      { button: "move", key: "hint.move" },
      { button: "accept", key: "hint.select" },
      { button: "menu", key: "hint.up" },
      { button: "back", key: "hint.back" },
    ],
    lang,
  );

  let folder = start;
  let up: Entry | undefined;
  let picked: Picked | null = null;
  const closed = Promise.withResolvers<Picked | null>();

  function choose(path: string, name: string): void {
    picked = { path, name, folder };
    dialog.close();
  }

  /** The newest folder asked for; a slower answer to an older one is dropped. */
  let asked = 0;

  async function show(path: string, focusPath?: string): Promise<void> {
    const request = ++asked;
    let listing: Listing;
    try {
      listing = await listDir(path, pack, mods, video);
    } catch (error) {
      if (request === asked) problem.textContent = errorProblem(lang, error);
      return;
    }
    if (request !== asked) return;
    const entries = folders ? listing.entries.filter((e) => e.kind !== "file") : listing.entries;
    problem.textContent = "";
    folder = listing.path;
    up = entries.find((e) => e.kind === "up");
    where.textContent = folder === "drives:" ? t(lang, "files.drives") : folder;
    list.replaceChildren(...entries.map(row));
    if (folders && folder !== "drives:") list.prepend(here());
    if (!entries.some((e) => e.kind !== "up")) {
      const empty = element("p", "files-empty");
      empty.textContent = t(lang, mods ? "workshop.file.empty" : "files.empty");
      list.append(empty);
    }
    const rows = [...list.querySelectorAll<HTMLButtonElement>("button")];
    const back = rows.find((r) => r.dataset.path === focusPath);
    (back ?? rows.find((r) => r.dataset.kind === "dir" || r.dataset.kind === "file") ?? rows[0])?.focus();
  }

  function button(kind: string, label: string): HTMLButtonElement {
    const row = element("button", "row");
    row.type = "button";
    row.dataset.kind = kind;
    row.dataset.key = title;
    const name = element("span", "row-name");
    name.textContent = label;
    row.append(element("span", `glyph glyph-${kind}`), name);
    return row;
  }

  /** "Use this folder". */
  function here(): HTMLButtonElement {
    const row = button("here", t(lang, "files.choose"));
    row.addEventListener("click", () => choose(folder, folder));
    return row;
  }

  function row(entry: Entry): HTMLButtonElement {
    const row = button(entry.kind, entry.kind === "up" ? t(lang, "files.up") : entry.name);
    row.dataset.path = entry.path;
    // A mod is a few kilobytes: its size in MB would read as nothing.
    if (entry.kind === "file" && !mods) {
      const size = element("span", "row-size");
      size.textContent = t(lang, "files.size", { mb: Math.round(entry.size / 1e6).toLocaleString(lang) });
      row.append(size);
    }
    row.addEventListener("click", () => {
      if (entry.kind === "file") choose(entry.path, entry.name);
      else void show(entry.path, entry.kind === "up" ? folder : undefined);
    });
    return row;
  }

  function handle(nav: NavEvent): boolean {
    if (nav === "menu" || nav === "left") {
      if (up) {
        sound("cancel");
        void show(up.path, folder);
      }
      return true;
    }
    if (nav === "page_left" || nav === "page_right") {
      const rows = [...list.querySelectorAll<HTMLButtonElement>("button")];
      const at = rows.indexOf(document.activeElement as HTMLButtonElement);
      const step = nav === "page_left" ? -PAGE : PAGE;
      rows[Math.max(0, Math.min(rows.length - 1, at + step))]?.focus();
      sound("cursor");
      return true;
    }
    return false;
  }

  const before = document.activeElement as HTMLElement | null;
  const pop = pushScope({ root: dialog, handle, back: () => dialog.close() });
  dialog.addEventListener("close", () => {
    pop();
    dialog.remove();
    before?.focus();
    closed.resolve(picked);
  });
  document.body.append(dialog);
  dialog.showModal();
  void show(start);
  return closed.promise;
}
