// Bringing a PSP or PPSSPP save: step 5 of the first start (`?setup`), and later from Presets.
// Pick the folder, see what is in it, confirm.

import { ask, busy, problem } from "../components/ask.js";
import { pickFile } from "../components/files.js";
import { hints } from "../components/hints.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import { findSaves, finishSaveImport, importSaves, listPresets, shellInfo } from "../ipc.js";
import { pushScope, startNav } from "../nav.js";

/** Set before anything is shown. */
let lang: Lang = "en";
const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;
const firstStart = new URLSearchParams(location.search).has("setup");

const say = (message: string): void => {
  find("[data-status]").textContent = message;
};

/** Ends the step: home at the first start, else back to the presets. */
async function leave(): Promise<void> {
  try {
    if (firstStart) await finishSaveImport();
    location.replace(firstStart ? "/home.html" : "/presets.html");
  } catch (error) {
    say(problem(lang, error));
  }
}

async function choose(): Promise<void> {
  const dir = (await pickFile({ lang, title: "import.choose", start: "", folders: true }))?.path;
  if (dir === undefined) return;
  try {
    say("");
    const saves = await findSaves(dir);
    if (!saves.length) return say(t(lang, "import.none"));
    const { active, presets } = await listPresets();
    const name = presets.find((p) => p.id === active)?.name ?? active;
    const lines = [...saves, t(lang, "import.replaces", { name })];
    const go = await ask(lang, t(lang, "import.into", { name }), lines, [
      { value: true, key: "import.confirm" },
      { value: false, key: "close" },
    ]);
    if (!go) return;
    const count = await busy(lang, importSaves(dir), [], false);
    say(t(lang, "import.done", { count: String(count) }));
    find("[data-leave]").textContent = t(lang, "import.continue");
    find<HTMLElement>("[data-leave]").focus();
  } catch (error) {
    say(problem(lang, error));
  }
}

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  find("[data-leave]").textContent = t(lang, firstStart ? "import.skip" : "close");
  find("[data-choose]").addEventListener("click", () => void choose());
  find("[data-leave]").addEventListener("click", () => void leave());
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  // The folder browser's own buttons.
  pushScope({ root: document.body, back: () => void leave() });
  await startNav({ screen: "import", lang, problem: (message) => say(t(lang, "report.failed", { message })) });
  find<HTMLElement>("[data-choose]").focus();
  document.body.dataset.ready = "true";
}

void start();
