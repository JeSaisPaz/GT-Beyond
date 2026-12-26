// The PSP's button hints, drawn for the last device used. A click on one presses the button.

import { t, type Lang } from "../i18n.js";
import { dispatch, lastDevice, onDevice, type Device, type NavEvent } from "../nav.js";

export interface Hint {
  /** "move" stands for the direction keys. */
  button: "move" | "accept" | "back" | "menu" | "action" | "select";
  key: string;
}

/** Our own drawings of the four face buttons and the d-pad. */
const PAD: Record<Hint["button"], string> = {
  move: '<svg viewBox="0 0 16 16"><path class="dpad" d="M6 1h4v5h5v4h-5v5H6v-5H1V6h5z"/></svg>',
  accept: '<svg viewBox="0 0 16 16" class="cross"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>',
  back: '<svg viewBox="0 0 16 16" class="circle"><circle cx="8" cy="8" r="4.2"/></svg>',
  menu: '<svg viewBox="0 0 16 16" class="triangle"><path d="M8 3.4l4.6 8H3.4z"/></svg>',
  action: '<svg viewBox="0 0 16 16" class="square"><path d="M4.4 4.4h7.2v7.2H4.4z"/></svg>',
  select: "SELECT",
};

const KEYS: Record<Hint["button"], string> = {
  move: "↑↓←→",
  accept: "Enter",
  back: "Esc",
  menu: "⌫",
  action: "Del",
  select: "R",
};

function glyph(button: Hint["button"], device: Device): HTMLElement {
  const glyph = document.createElement("kbd");
  if (device === "keys") {
    glyph.textContent = KEYS[button];
  } else {
    glyph.className = button === "select" || button === "move" ? "pad wide" : "pad";
    // Constants of this file only.
    glyph.innerHTML = PAD[button];
  }
  return glyph;
}

function item(hint: Hint, device: Device, lang: Lang): HTMLElement {
  const item = document.createElement("span");
  const label = document.createElement("span");
  label.dataset.i18n = hint.key;
  label.textContent = t(lang, hint.key);
  item.append(glyph(hint.button, device), label);
  if (hint.button !== "move") {
    item.className = "press";
    item.addEventListener("click", () => dispatch(hint.button as NavEvent));
  }
  return item;
}

export function hints(footer: HTMLElement, list: Hint[], lang: Lang): void {
  const draw = (device: Device) => footer.replaceChildren(...list.map((hint) => item(hint, device, lang)));
  draw(lastDevice());
  onDevice(draw);
}
