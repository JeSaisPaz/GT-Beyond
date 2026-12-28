// A newer GT Beyond: told once a start, over the home screen, and installed when the player says so.

import { t, type Lang } from "../i18n.js";
import { onProgress, updateInstall, updateLook, updatePage, type CoreError } from "../ipc.js";
import { ask, busy } from "./ask.js";

/** The version the player put off; forgotten when GT Beyond closes. */
const LATER = "update.later";

const PROBLEMS: Record<string, string> = {
  E_UPDATE_FOLDER: "update.folder",
  E_UPDATE_SPACE: "update.space",
  E_UPDATE_SIGNATURE: "update.signature",
  E_UPDATE_DOWNLOAD: "update.download",
  E_PLAY_BUSY: "update.busy",
  E_JOB_BUSY: "update.busy",
};

/** Asks about a newer version, if there is one, as soon as nothing else has the screen (`held`). */
export async function offerNewer(lang: Lang, held: () => boolean): Promise<void> {
  const newer = await updateLook().catch(() => null);
  if (!newer || sessionStorage.getItem(LATER) === newer.version) return;
  while (held() || document.querySelector("dialog")) await new Promise((resolve) => setTimeout(resolve, 500));
  const { version } = newer;
  const lines = [...(newer.notes ?? "").split("\n").filter(Boolean), t(lang, "show.update.note")];
  const now = await ask(lang, t(lang, "update.title", { version }), lines, [
    { value: false, key: "update.later" },
    { value: true, key: "update.now" },
  ]);
  if (now) await install(lang, version);
  else sessionStorage.setItem(LATER, version);
}

/** Ends with this program, which starts again as the new one, unless something goes wrong. */
async function install(lang: Lang, version: string): Promise<void> {
  const text = document.createElement("p");
  text.textContent = t(lang, "update.running", { version });
  const bar = document.createElement("progress");
  bar.max = 1;
  bar.value = 0;
  const unlisten = await onProgress(({ done, total }) => (bar.value = total ? done / total : 0));
  try {
    await busy(lang, updateInstall(), [text, bar]);
  } catch (error) {
    const { code, message } = error as CoreError;
    if (code === "E_CANCELLED") return;
    const why = t(lang, PROBLEMS[code] ?? "error.other", { path: message });
    const page = await ask(lang, t(lang, "update.failed"), [why, t(lang, "update.kept")], [
      { value: false, key: "close" },
      { value: true, key: "update.page" },
    ]);
    if (page) await updatePage().catch(() => null);
  } finally {
    unlisten();
  }
}
