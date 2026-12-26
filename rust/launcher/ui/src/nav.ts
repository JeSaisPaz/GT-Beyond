// One way to move around for pad, keyboard and mouse: each ends up as a NavEvent, handled by
// the screen (or dialog) on top.

import { click, onNav, report } from "./ipc.js";
import type { Lang } from "./i18n.js";

/** A menu button, named after the PSP's: cross accepts, circle goes back. */
export type NavEvent =
  | "up"
  | "down"
  | "left"
  | "right"
  | "accept"
  | "back"
  | "action"
  | "menu"
  | "page_left"
  | "page_right"
  | "start"
  | "select";

export type Dir = "up" | "down" | "left" | "right";

/** What was used last; the button hints follow it. */
export type Device = "pad" | "keys";

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * The nearest of `focus` in `dir` from `focus[from]`: its middle must lie past that edge of the
 * current one, and being out of line costs double. `from` itself when nothing is that way.
 */
export function move(focus: Rect[], from: number, dir: Dir): number {
  const here = focus[from];
  if (!here) return focus.length ? 0 : -1;
  const horizontal = dir === "left" || dir === "right";
  const sign = dir === "right" || dir === "down" ? 1 : -1;
  let best = from;
  let bestScore = Infinity;
  focus.forEach((to, i) => {
    if (i === from) return;
    const [start, size, side, breadth] = horizontal
      ? (["x", "width", "y", "height"] as const)
      : (["y", "height", "x", "width"] as const);
    const edge = sign > 0 ? here[start] + here[size] : here[start];
    const middle = to[start] + to[size] / 2;
    if ((middle - edge) * sign <= 0) return;
    const along = (middle - (here[start] + here[size] / 2)) * sign;
    const gap = Math.max(0, to[side] - (here[side] + here[breadth]), here[side] - (to[side] + to[breadth]));
    const offset = Math.abs(to[side] + to[breadth] / 2 - (here[side] + here[breadth] / 2));
    const score = along + 2 * gap + offset;
    if (score < bestScore) {
      best = i;
      bestScore = score;
    }
  });
  return best;
}

export interface Scope {
  /** Focus moves among the buttons inside it. */
  root: Element;
  /** True when the screen dealt with the event itself. */
  handle?(nav: NavEvent): boolean;
  /** Circle. */
  back?(): void;
}

const scopes: Scope[] = [];
const listeners: ((device: Device) => void)[] = [];
let device: Device = "keys";

export function pushScope(scope: Scope): () => void {
  scopes.push(scope);
  return () => {
    const at = scopes.lastIndexOf(scope);
    if (at >= 0) scopes.splice(at, 1);
  };
}

export const lastDevice = (): Device => device;

export function onDevice(listener: (device: Device) => void): void {
  listeners.push(listener);
}

function use(next: Device): void {
  if (next === device) return;
  device = next;
  for (const listener of listeners) listener(next);
}

/** A click of the disc's menu; silence without it. */
export function sound(name: "cursor" | "cancel" | "start"): void {
  void click(name);
}

const focusables = (root: Element): HTMLElement[] =>
  [...root.querySelectorAll<HTMLElement>("button:not(:disabled), textarea")].filter((e) => e.getClientRects().length > 0);

const KEYS: Record<string, NavEvent> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  Enter: "accept",
  Escape: "back",
  Backspace: "menu",
  Delete: "action",
  PageUp: "page_left",
  PageDown: "page_right",
  r: "select",
  R: "select",
};

let reportSelected = (): void => {};

export function dispatch(nav: NavEvent): void {
  const scope = scopes.at(-1);
  if (!scope || scope.handle?.(nav)) return;
  const focused = document.activeElement as HTMLElement | null;
  const inside = focused && scope.root.contains(focused) ? focused : null;
  switch (nav) {
    case "up":
    case "down":
    case "left":
    case "right": {
      const items = focusables(scope.root);
      const at = inside ? items.indexOf(inside) : -1;
      const next = at < 0 ? 0 : move(items.map((i) => i.getBoundingClientRect()), at, nav);
      if (next === at || !items[next]) return;
      items[next].focus();
      sound("cursor");
      break;
    }
    case "accept":
      inside?.click();
      break;
    case "back":
      if (!scope.back) return;
      sound("cancel");
      scope.back();
      break;
    case "select":
      reportSelected();
      break;
  }
}

export interface NavOptions {
  /** Named in a report of a wrong text. */
  screen: string;
  lang: Lang;
  /** The browser could not be opened for a report. */
  problem(message: string): void;
}

/** Keeps the arrow at the foot of the selected element. */
function arrow(): void {
  const sprite = document.createElement("img");
  sprite.className = "arrow-sprite";
  sprite.alt = "";
  sprite.src = "/icons/cursor.svg";
  const place = () => {
    const at = document.activeElement;
    if (!at?.matches("button")) return sprite.remove();
    // A dialog covers everything outside it.
    const host = at.closest("dialog") ?? document.body;
    if (sprite.parentElement !== host) host.append(sprite);
    const box = at.getBoundingClientRect();
    // Where rows and cards have no text.
    sprite.style.left = `${box.left + box.width * (box.width > 200 && !at.matches(".gtile") ? 0.6 : 0.76)}px`;
    sprite.style.top = `${box.top + box.height * (at.matches(".car") ? 0.5 : 0.84)}px`;
  };
  document.addEventListener("focusin", place);
  document.addEventListener("focusout", () => queueMicrotask(place));
  document.addEventListener("scroll", place, true);
  window.addEventListener("resize", place);
}

/** Listens to keyboard, mouse and pad from now on. */
export async function startNav({ screen, lang, problem }: NavOptions): Promise<void> {
  arrow();
  // The report names the text the player is looking at.
  reportSelected = () => {
    const focused = document.activeElement as HTMLElement | null;
    const key = focused?.dataset.key ?? focused?.querySelector<HTMLElement>("[data-i18n]")?.dataset.i18n ?? "";
    report(screen, key, lang).catch((error: { message: string }) => problem(error.message));
  };
  document.addEventListener("keydown", (event) => {
    const nav = KEYS[event.key];
    if (!nav || event.ctrlKey || event.altKey || event.metaKey) return;
    // An editor being written in takes its keys itself, all but the one that stops. Read-only it
    // is one more thing the keys move over.
    if (event.key !== "Escape" && (event.target as Element).matches("textarea:not([readonly])")) return;
    event.preventDefault();
    if (event.repeat && !["up", "down", "left", "right", "page_left", "page_right"].includes(nav)) return;
    use("keys");
    delete document.body.dataset.pointer;
    dispatch(nav);
  });
  // The mouse selects what it moves over, like the PSP's pointer. Only a moving mouse: a list
  // scrolled by the keys must not hand the focus to whatever slides under a resting one.
  document.addEventListener("pointermove", (event) => {
    use("keys");
    document.body.dataset.pointer = "mouse";
    const button = (event.target as Element).closest<HTMLElement>("button:not(:disabled)");
    if (!button || button === document.activeElement || !scopes.at(-1)?.root.contains(button)) return;
    if (document.activeElement?.matches("textarea:not([readonly])")) return;
    button.focus();
    sound("cursor");
  });
  // A click beside the buttons must not take the focus away; a scrollbar must still drag.
  document.addEventListener("mousedown", (event) => {
    const target = event.target as Element;
    if (!target.closest("button, textarea") && target.scrollHeight <= target.clientHeight) event.preventDefault();
  });
  document.addEventListener(
    "click",
    (event) => {
      const button = (event.target as Element).closest("button");
      if (button) sound(button.getAttribute("aria-disabled") === "true" ? "cancel" : "start");
    },
    true,
  );
  await onNav((nav) => {
    use("pad");
    delete document.body.dataset.pointer;
    dispatch(nav);
  });
}
