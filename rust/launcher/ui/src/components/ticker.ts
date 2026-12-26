// The news ticker: an "i" badge and a line of text that scrolls when it does not fit.

/** Pixels of the window a second at the PSP's size. */
const SPEED = 60;

export class Ticker {
  readonly #window = document.createElement("span");
  readonly #text = document.createElement("span");

  constructor(host: HTMLElement) {
    const badge = document.createElement("span");
    badge.className = "ticker-icon";
    this.#window.className = "ticker-window";
    this.#text.className = "ticker-text";
    this.#window.append(this.#text);
    host.replaceChildren(badge, this.#window);
  }

  say(text: string): void {
    this.#text.textContent = text;
    for (const animation of this.#text.getAnimations()) animation.cancel();
    const space = this.#window.clientWidth;
    const length = this.#text.scrollWidth;
    if (length <= space) return;
    const speed = SPEED * (window.innerWidth / 480);
    // Out to the left, back in from the right; it starts where it can be read.
    this.#text.animate([{ transform: `translateX(${space}px)` }, { transform: `translateX(${-length}px)` }], {
      duration: ((space + length) / speed) * 1000,
      iterations: Infinity,
      iterationStart: space / (space + length),
    });
  }
}
