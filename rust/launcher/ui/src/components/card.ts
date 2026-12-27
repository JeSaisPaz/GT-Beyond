// One mod, a parking space of the garage: the grid and the list show the same card. Names,
// versions and messages come from mods, so they only ever become text.

import { t, type Lang } from "../i18n.js";
import { areaWords } from "./areas.js";
import { modIconUrl, type ModCard } from "../ipc.js";

export type View = "grid" | "list";

function part(name: string, text?: string): HTMLSpanElement {
  const element = document.createElement("span");
  element.className = name;
  if (text !== undefined) element.textContent = text;
  return element;
}

export function renderCard(mod: ModCard, view: View, lang: Lang): HTMLButtonElement {
  const card = document.createElement("button");
  card.type = "button";
  card.className = `card card-${view}`;
  card.dataset.id = mod.id;
  card.dataset.key = "mods.title";
  card.setAttribute("aria-pressed", String(mod.enabled));
  // A folder that cannot be read has no id and nothing to switch.
  if (!mod.id) card.setAttribute("aria-disabled", "true");

  const art = part("card-art");
  if (mod.icon) {
    const image = document.createElement("img");
    image.alt = "";
    image.src = modIconUrl(mod.id);
    art.append(image);
  }

  const badges = part("card-badges");
  if (mod.unsafe) badges.append(part("badge badge-unsafe", t(lang, "mods.badge.unsafe")));
  if (mod.enhancement) badges.append(part("badge", t(lang, "mods.badge.enhancement")));

  const warnings = part("card-warnings");
  warnings.append(...mod.warnings.map((w) => part("card-warning", t(lang, w.key, { other: w.other ?? "" }))));

  card.append(art, part("card-name", mod.name), part("card-version", mod.version), badges);
  if (mod.id) card.append(part("card-switch", t(lang, mod.enabled ? "mods.on" : "mods.off")));
  const areas = areaWords(lang, mod.areas);
  if (areas.length) card.append(part("card-areas", areas.join(" · ")));
  card.append(warnings);
  return card;
}
