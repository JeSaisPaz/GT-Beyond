// The game's drop-down list: opened under a field, the current value selected.

import { pushScope } from "../nav.js";

export interface Choice<T> {
  value: T;
  label: string;
}

/** The chosen value; null when left with circle or a click outside. `preview` gets each value selected on the way. */
export function dropdown<T>(field: HTMLElement, choices: Choice<T>[], current: T, preview?: (value: T) => void): Promise<T | null> {
  const { promise, resolve } = Promise.withResolvers<T | null>();
  const list = document.createElement("dialog");
  list.className = "dropdown";
  const named = field.getAttribute("aria-labelledby");
  if (named) list.setAttribute("aria-labelledby", named);
  let picked: T | null = null;
  const rows = choices.map(({ value, label }) => {
    const row = document.createElement("button");
    row.type = "button";
    row.textContent = label;
    row.dataset.key = field.dataset.key ?? "";
    if (value === current) row.dataset.current = "true";
    if (preview) row.addEventListener("focus", () => preview(value));
    row.addEventListener("click", () => {
      picked = value;
      list.close();
    });
    return row;
  });
  list.append(...rows);
  list.addEventListener("click", (event) => {
    if (event.target === list) list.close();
  });

  const pop = pushScope({ root: list, back: () => list.close() });
  list.addEventListener("close", () => {
    pop();
    list.remove();
    field.focus();
    resolve(picked);
  });
  document.body.append(list);
  list.showModal();
  const box = field.getBoundingClientRect();
  list.style.minWidth = `${box.width}px`;
  list.style.left = `${box.left}px`;
  // Under the field, or above it near the bottom of the window; a list too long for both from the top.
  const below = box.bottom + list.offsetHeight <= window.innerHeight;
  list.style.top = `${below ? box.bottom : Math.max(0, box.top - list.offsetHeight)}px`;
  (rows.find((r) => r.dataset.current) ?? rows[0])?.focus();
  return promise;
}
