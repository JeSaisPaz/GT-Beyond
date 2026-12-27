// The show that plays while the game is built: the disc's cars with their names and facts
// (text alone without art), a real bar and the time left. Disc text is untrusted: it reaches
// the page through textContent only.

import { t, type Lang } from "../i18n.js";
import { artPicture, cancelJob, onBuild, showCars, startBuild, type CoreError, type Slide } from "../ipc.js";

const SLIDE_MS = 8000;

/** Builds the game unless it is already built, with the show on screen; resolves when it is. */
export async function runShow(lang: Lang, updating: boolean): Promise<void> {
  const panel = document.querySelector<HTMLElement>("[data-show]")!;
  const find = <E extends Element>(selector: string): E => panel.querySelector<E>(selector)!;
  const picture = find<HTMLImageElement>("[data-show-picture]");
  const name = find<HTMLElement>("[data-show-name]");
  const fact = find<HTMLElement>("[data-show-fact]");
  const phase = find<HTMLElement>("[data-show-phase]");
  const problem = find<HTMLElement>("[data-show-problem]");
  const bar = find<HTMLProgressElement>("[data-show-bar]");
  const percent = find<HTMLElement>("[data-show-percent]");
  const left = find<HTMLElement>("[data-show-left]");
  const button = find<HTMLButtonElement>("[data-show-button]");

  for (const other of document.querySelectorAll<HTMLElement>(".stage > .panel")) other.hidden = other !== panel;
  // The page's words are a first start's.
  if (updating) {
    document.querySelector(".step")!.textContent = t(lang, "show.update.step");
    find("h1").textContent = t(lang, "show.update.title");
    find(".need").textContent = t(lang, "show.update.note");
  }

  let next = 0;
  async function slide(cars: Slide[]): Promise<void> {
    const car = cars[next++ % cars.length]!;
    const bytes = await artPicture(car.key).catch(() => null);
    URL.revokeObjectURL(picture.src);
    picture.hidden = !bytes;
    if (bytes) picture.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
    name.textContent = car.name ?? "";
    fact.textContent = car.fact ?? "";
  }

  const stopListening = await onBuild((progress) => {
    const key = `show.phase.${progress.phase}`;
    const text = t(lang, key);
    phase.textContent = text === key ? "" : text;
    bar.value = progress.fraction;
    percent.textContent = `${Math.floor(progress.fraction * 100)} %`;
    if (progress.left === null) left.textContent = "";
    else if (progress.left < 60) left.textContent = t(lang, "show.leftSoon");
    else left.textContent = t(lang, "show.left", { min: String(Math.ceil(progress.left / 60)) });
  });

  // Without art there are no slides, and the title and note above the bar are the screen.
  const cars = await showCars().catch(() => []);
  if (cars.length) await slide(cars);
  const timer = cars.length > 1 ? setInterval(() => void slide(cars), SLIDE_MS) : undefined;

  let building = false;
  button.onclick = () => {
    if (building) void cancelJob();
  };
  try {
    for (;;) {
      building = true;
      problem.textContent = "";
      button.textContent = t(lang, "show.cancel");
      button.focus();
      try {
        await startBuild();
        return;
      } catch (error) {
        const { code } = error as CoreError;
        building = false;
        left.textContent = "";
        problem.textContent = code === "E_CANCELLED" ? t(lang, "show.cancelled") : t(lang, "show.error");
        button.textContent = t(lang, "show.retry");
        button.focus();
        // A retry carries on from the work already done.
        const retry = Promise.withResolvers<unknown>();
        button.addEventListener("click", retry.resolve, { once: true });
        await retry.promise;
      }
    }
  } finally {
    clearInterval(timer);
    stopListening();
  }
}
