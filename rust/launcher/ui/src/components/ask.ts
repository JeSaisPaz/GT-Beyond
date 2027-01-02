// Questions over a screen, answered with buttons: cross chooses, circle leaves. And the wait
// for work that can be cancelled.

import { t, type Lang } from "../i18n.js";
import { answerPermission, cancelJob, onProgress, updatePage, type PermissionPrompt, type Widening } from "../ipc.js";
import { pushScope } from "../nav.js";
import { areaWords, bullets } from "./areas.js";

export interface Choice<T> {
  value: T;
  /** Named in a report of a wrong text. */
  key: string;
  /** The button's words; `t(lang, key)` when not given. */
  label?: string;
}

function open(dialog: HTMLDialogElement, back: (() => void) | undefined): void {
  const before = document.activeElement as HTMLElement | null;
  const pop = pushScope({ root: dialog, back });
  dialog.addEventListener("close", () => {
    pop();
    dialog.remove();
    before?.focus();
  });
  document.body.append(dialog);
  dialog.showModal();
  dialog.querySelector("button")?.focus();
}

function panel(kind: string, title: string): HTMLDialogElement {
  const dialog = document.createElement("dialog");
  dialog.className = `panel ask ${kind}`;
  dialog.setAttribute("aria-label", title);
  const heading = document.createElement("h2");
  heading.textContent = title;
  dialog.append(heading);
  return dialog;
}

/** Numbers the dialogs' lines: one can be open over another. */
let asked = 0;

/**
 * Shows `title`, `lines` and one button per choice, the first one focused. The chosen value, or
 * null when left with circle.
 */
export function ask<T>(lang: Lang, title: string, lines: string[], choices: Choice<T>[], kind = ""): Promise<T | null> {
  const { promise, resolve } = Promise.withResolvers<T | null>();
  const dialog = panel(kind, title);
  let result: T | null = null;
  const text = document.createElement("div");
  text.className = "ask-lines";
  // Heard with the title: what is asked, not only the answer selected.
  text.id = `ask-lines-${++asked}`;
  dialog.setAttribute("aria-describedby", text.id);
  for (const line of lines) {
    const paragraph = document.createElement("p");
    paragraph.textContent = line;
    text.append(paragraph);
  }
  const row = document.createElement("div");
  row.className = "ask-choices";
  for (const choice of choices) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "small";
    button.dataset.key = choice.key;
    button.textContent = choice.label ?? t(lang, choice.key);
    button.addEventListener("click", () => {
      result = choice.value;
      dialog.close();
    });
    row.append(button);
  }
  dialog.append(text, row);
  dialog.addEventListener("close", () => resolve(result));
  open(dialog, () => dialog.close());
  return promise;
}

/** Asks whether a mod may run and tells Rust the answer. True when allowed; null when left. */
export async function askPermission(lang: Lang, prompt: PermissionPrompt): Promise<boolean | null> {
  const lines = prompt.permissions.map((permission) => t(lang, `perm.${permission}`));
  if (prompt.unsafe) lines.unshift(t(lang, "perm.unsafe"));
  const areas = areaWords(lang, prompt.areas);
  if (areas.length) lines.push(t(lang, "area.title"), ...bullets(areas));
  const answer = await ask(lang, t(lang, "perm.title", { name: prompt.name }), lines, [
    { value: false, key: "perm.deny" },
    { value: true, key: "perm.allow" },
  ]);
  if (answer !== null) await answerPermission(prompt.mod_id, answer);
  return answer;
}

/**
 * Before `mods` are installed: what each changes, and which the Workshop's owner has not signed. True
 * to go on; nothing is asked when none has anything to tell. The last one names the question unless
 * `title` does.
 */
export async function confirmInstall(lang: Lang, mods: Widening[], title?: string): Promise<boolean> {
  const told = mods.map((mod) => ({ mod, words: areaWords(lang, mod.areas) })).filter(({ words }) => words.length);
  const unsigned = mods.filter((mod) => mod.unsigned).map((mod) => t(lang, "install.unsigned", { name: mod.name }));
  if (!told.length && !unsigned.length) return true;
  const lines = [
    ...unsigned,
    ...told.flatMap(({ mod, words }) => [...(mods.length > 1 ? [`${mod.name}:`] : [t(lang, "area.title")]), ...bullets(words)]),
  ];
  const go = await ask(lang, title ?? t(lang, "install.title", { name: mods.at(-1)!.name }), lines, [
    { value: false, key: "work.cancel" },
    { value: true, key: "workshop.install" },
  ]);
  return go === true;
}

/** An update that changes more than the mod did: true to take it, false for not now, null when left. */
export function askWider(lang: Lang, update: Widening): Promise<boolean | null> {
  const lines = [t(lang, "widen.lead", { version: update.version }), ...bullets(areaWords(lang, update.areas))];
  return ask(lang, t(lang, "widen.title", { name: update.name }), lines, [
    { value: false, key: "widen.later" },
    { value: true, key: "workshop.update" },
  ]);
}

/**
 * A mod for a newer mod library than this GT Beyond has: says which version it needs and offers the
 * way to a newer GT Beyond. False, and nothing shown, for any other error.
 */
export async function offerUpdate(lang: Lang, error: unknown): Promise<boolean> {
  if (!error || typeof error !== "object" || !("code" in error) || error.code !== "E_API_INCOMPATIBLE") return false;
  const go = await ask(lang, t(lang, "mods.update_app"), [problem(lang, error)], [
    { value: false, key: "close" },
    { value: true, key: "mods.update_app" },
  ]);
  if (go) await updatePage().catch(() => null);
  return true;
}

/** Holds the screen while `work` runs; Cancel asks Rust to stop it, where Rust can (`stoppable`). */
export async function busy<T>(lang: Lang, work: Promise<T>, content: HTMLElement[] = [], stoppable = true): Promise<T> {
  const dialog = panel("busy", t(lang, "work.title"));
  dialog.append(...content);
  if (stoppable) {
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "small";
    cancel.dataset.key = "work.cancel";
    cancel.textContent = t(lang, "work.cancel");
    cancel.addEventListener("click", () => void cancelJob());
    dialog.append(cancel);
  }
  // Escape must not hide the wait while the work goes on.
  dialog.addEventListener("cancel", (event) => event.preventDefault());
  open(dialog, stoppable ? () => void cancelJob() : undefined);
  try {
    return await work;
  } finally {
    dialog.close();
  }
}

/**
 * `busy` with a bar of how far a download is (`job-progress`, bytes done of total); Cancel stops it.
 * Where the total is not told, the bar stays empty rather than guessing.
 */
export async function downloading<T>(lang: Lang, work: Promise<T>): Promise<T> {
  const bar = document.createElement("progress");
  bar.max = 1;
  bar.value = 0;
  const unlisten = await onProgress(({ done, total }) => (bar.value = total ? done / total : 0));
  try {
    return await busy(lang, work, [bar]);
  } finally {
    unlisten();
  }
}

const PROBLEMS: Record<string, string> = {
  E_NO_SERVER: "error.server",
  E_SOURCE_OFFLINE: "error.offline",
  E_SOURCE_TIMEOUT: "error.offline",
  E_SOURCE_BUSY: "error.offline",
  E_MOD_UNAVAILABLE: "error.unavailable",
  E_SHARE_CODE: "error.code",
  E_PROFILE_LOCKED: "error.locked",
  E_CANCELLED: "error.cancelled",
  E_SOURCE_URL: "error.serverBad",
  E_PROFILE_MOD_MISSING: "error.modMissing",
  E_DEP_MISSING: "error.modMissing",
  E_CONFLICT: "error.clash",
  E_PATCH_CONFLICT: "error.clash",
  E_PATCH_OVERLAP: "error.clash",
  E_CAR_ID: "error.carId",
  E_NO_ROOM: "error.room",
  E_ORDER_CYCLE: "error.order",
  E_API_INCOMPATIBLE: "error.api",
  E_PERMISSION_DENIED: "error.permission",
  E_UNDECLARED_PERMISSION: "error.permission",
  E_PLAY_BUSY: "error.busy",
  E_PLAY_IO: "error.play",
  E_PLAY_SPAWN: "error.play",
  E_SIGN_IN: "error.signin",
  E_PUBLISH: "error.publish",
  E_LARGE_FIRST: "error.large",
  E_GITHUB_NEEDED: "error.github",
  E_PROFILE_EXISTS: "error.exists",
  E_HD_URL: "error.hd_url",
  E_HD_OFFLINE: "error.hd_offline",
  E_HD_DOWNLOAD: "error.hd_download",
  E_HD_CHECKSUM: "error.hd_checksum",
  E_HD_TOO_LARGE: "error.hd_large",
  E_HD_NONE: "error.hd_none",
  E_HD_IO: "error.hd_io",
  E_INTRO_FILE: "error.intro",
};

/** What to tell the player about an error from Rust. Its raw English is not shown. */
export function problem(lang: Lang, error: unknown): string {
  const { code, message } = error as { code?: string; message?: string };
  const key = PROBLEMS[code ?? ""];
  if (!key) return t(lang, "error.other");
  if (key === "error.api") {
    // "mod 'x' requires api '^1.2', host api is 1.1.0"
    const [, needs, has] = /requires api '[^\d']*([^']+)', host api is (\S+)/.exec(message ?? "") ?? [];
    return t(lang, key, { needs: needs ?? "?", has: has ?? "?" });
  }
  if (key === "error.carId") {
    // "mods 'A' and 'B' both add the car 'x'; only one of the two can be on"
    const [, first, second, car] = /mods '(.+)' and '(.+)' both add the car '([^']+)'/.exec(message ?? "") ?? [];
    return t(lang, key, { first: first ?? "?", second: second ?? "?", car: car ?? "?" });
  }
  if (key === "error.room") {
    // "'Harbour' needs 9.7 GB on this disk, and 9.6 GB are free"
    const [, name, needs, free] = /^'(.+)' needs ([\d.]+) GB on this disk, and ([\d.]+) GB are free/.exec(message ?? "") ?? [];
    return t(lang, key, { name: name ?? "?", needs: needs ?? "?", free: free ?? "?" });
  }
  // The message is the address of the account page.
  if (key === "error.github") return t(lang, key, { address: message ?? "" });
  if (key !== "error.unavailable") return t(lang, key);
  // The list of mods that cannot be had: "not available: gone 2.0.0", or "the mod server has no mod 'x'".
  const list = (message ?? "")
    .replace(/^not available:\s*/i, "")
    .replace(/^the mod server has no mod\s*/i, "")
    .replace(/^'|'$/g, "")
    .trim();
  return t(lang, key, { message: list || "?" });
}

/**
 * Rust's or the mod server's own words, in English, where `problem` cannot say why: an author has to
 * know what to change. Null when the player's sentence says it all.
 */
export function reason(error: unknown): string | null {
  const { code, message } = error as { code?: string; message?: string };
  return message && (code === "E_PUBLISH" || !PROBLEMS[code ?? ""]) ? message : null;
}
