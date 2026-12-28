// The on-screen keyboard for preset names, share codes and search, usable with a pad alone.
// Keys and mouse work too: a real keyboard just types.

import { t, type Lang } from "../i18n.js";
import { pushScope, type NavEvent } from "../nav.js";

const ROWS = ["1234567890", "QWERTYUIOP", "ASDFGHJKL-", "ZXCVBNM._':/"].map((row) => [...row]);
const COMMANDS = ["space", "delete", "done"];
const LAYOUT = [...ROWS, COMMANDS];

export interface KeyboardOptions {
  lang: Lang;
  title: string;
  value?: string;
  max: number;
  /** Null when left with circle. */
  done(value: string | null): void;
}

export class Keyboard {
  readonly element = document.createElement("div");
  value: string;
  readonly #options: KeyboardOptions;
  readonly #field = document.createElement("p");
  readonly #keys: HTMLButtonElement[][];
  #row = 0;
  #column = 0;
  /** Where the cursor is across, 0 to 1, so that going down and up returns to the same key. */
  #across = 0;

  constructor(options: KeyboardOptions) {
    this.#options = options;
    this.value = options.value ?? "";
    this.element.className = "keyboard";
    const title = document.createElement("h2");
    title.textContent = options.title;
    this.#field.className = "keyboard-field";
    this.#keys = LAYOUT.map((row) =>
      row.map((key) => {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = key.length > 1 ? t(options.lang, `keyboard.${key}`) : key;
        button.dataset.key = `keyboard.${key}`;
        button.addEventListener("click", () => this.#press(key));
        return button;
      }),
    );
    const rows = this.#keys.map((keys) => {
      const row = document.createElement("div");
      row.append(...keys);
      return row;
    });
    this.element.append(title, this.#field, ...rows);
    this.element.addEventListener("keydown", (event) => this.#typed(event));
    this.element.addEventListener("paste", (event) => this.#pasted(event));
    this.#show();
  }

  /** The keyboard takes every button while it is up. */
  nav(event: NavEvent): boolean {
    const rows = LAYOUT.length;
    const length = LAYOUT[this.#row]!.length;
    switch (event) {
      case "up":
      case "down": {
        this.#row = (this.#row + (event === "up" ? rows - 1 : 1)) % rows;
        this.#column = Math.floor(this.#across * LAYOUT[this.#row]!.length);
        this.#focus();
        break;
      }
      case "left":
      case "right":
        this.#column = (this.#column + (event === "left" ? length - 1 : 1)) % length;
        this.#across = (this.#column + 0.5) / length;
        this.#focus();
        break;
      case "accept":
        this.#press(LAYOUT[this.#row]![this.#column]!);
        break;
      case "action":
        this.#press("delete");
        break;
      case "menu":
        this.#press("space");
        break;
      case "start":
        this.#press("done");
        break;
      case "back":
        this.#options.done(null);
        break;
    }
    return true;
  }

  #press(key: string): void {
    if (key === "done") return this.#options.done(this.value);
    if (key === "delete") this.value = this.value.slice(0, -1);
    else if (this.value.length < this.#options.max) this.value += key === "space" ? " " : key;
    this.#show();
  }

  #typed(event: KeyboardEvent): void {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === "Backspace") this.#press("delete");
    else if (event.key.length === 1 && this.value.length < this.#options.max) {
      this.value += event.key;
      this.#show();
    } else return;
    this.#selectDone();
    // Not a menu button while typing.
    event.preventDefault();
    event.stopPropagation();
  }

  /** A share code is mostly pasted; line breaks picked up with it go. */
  #pasted(event: ClipboardEvent): void {
    const text = event.clipboardData?.getData("text").replace(/[\r\n]+/g, "").trim();
    if (!text) return;
    event.preventDefault();
    this.value = (this.value + text).slice(0, this.#options.max);
    this.#show();
    this.#selectDone();
  }

  /** After typing or pasting, Enter finishes instead of pressing the key selected before. */
  #selectDone(): void {
    this.#row = ROWS.length;
    this.#column = COMMANDS.indexOf("done");
    this.#across = (this.#column + 0.5) / COMMANDS.length;
    this.#focus();
  }

  #focus(): void {
    this.#keys[this.#row]![this.#column]!.focus();
  }

  #show(): void {
    this.#field.textContent = this.value;
  }

  /** Focuses the first key. */
  focus(): void {
    this.#focus();
  }
}

/** Shows the keyboard over the screen; the text, or null when left. */
export function askText(options: Omit<KeyboardOptions, "done">): Promise<string | null> {
  const { promise, resolve } = Promise.withResolvers<string | null>();
  const dialog = document.createElement("dialog");
  dialog.className = "panel keyboard-dialog";
  dialog.setAttribute("aria-label", options.title);
  let result: string | null = null;
  const keyboard = new Keyboard({
    ...options,
    done: (value) => {
      result = value;
      dialog.close();
    },
  });
  dialog.append(keyboard.element);
  const before = document.activeElement as HTMLElement | null;
  const pop = pushScope({ root: dialog, handle: (nav) => keyboard.nav(nav) });
  dialog.addEventListener("close", () => {
    pop();
    dialog.remove();
    before?.focus();
    resolve(result);
  });
  document.body.append(dialog);
  dialog.showModal();
  keyboard.focus();
  return promise;
}
