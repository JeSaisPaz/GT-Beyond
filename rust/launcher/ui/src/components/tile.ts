// A home tile as the PSP draws it: an object standing on a glossy tray that lights up orange when selected,
// with its name in a balloon.

export interface TileSpec {
  /** Also names the picture, `/icons/<id>.webp`; Play's is a car from the disc. */
  id: string;
}

function part(className: string, text = ""): HTMLSpanElement {
  const span = document.createElement("span");
  span.className = className;
  span.textContent = text;
  return span;
}

export function tile(spec: TileSpec, name: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = `gtile gtile-${spec.id}`;
  button.dataset.key = `home.${spec.id}`;

  const icon = document.createElement("img");
  icon.className = "icon";
  icon.alt = "";
  // The web view frames a picture without a source; Play's is shown when it is there.
  if (spec.id === "play") icon.hidden = true;
  else icon.src = `/icons/${spec.id}.webp`;

  button.setAttribute("aria-label", name);
  button.append(part("tray"), icon, part("balloon", name));
  return button;
}
