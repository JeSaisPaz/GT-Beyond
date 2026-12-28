// The first start after the disc check: copy, art, build. Every step is resumable and its end is
// written down, so closing is safe anywhere and the next start goes on from there.

import { ask } from "../components/ask.js";
import { t, type Lang } from "../i18n.js";
import { checkBuilder, convertArt, copyDisc, reopenData, setupState, type CoreError } from "../ipc.js";
import { runShow } from "./show.js";

export interface Screen {
  /** A step starts: the bar from 0, Cancel shown. */
  busy(head: string, detail: string): void;
  end(verdict: "good" | "idle" | "bad", head: string, detail: string): void;
}

const PROBLEMS: Record<string, string> = {
  E_SETUP_SPACE: "setup.space",
  E_SETUP_ISO_MISSING: "setup.isoMissing",
  E_SETUP_ISO_DAMAGED: "setup.damaged",
  E_SETUP_BUSY: "setup.busy",
  E_BUILD_MISSING: "setup.noBuilder",
};

/**
 * The data was moved to a folder that is not there now, say on a drive not plugged in: try again, or
 * start anew. Both start the launcher again; left, the card keeps saying which folder.
 */
async function missingData(lang: Lang, screen: Screen, path: string): Promise<void> {
  for (;;) {
    const detail = t(lang, "data.missing.detail", { path });
    screen.end("bad", t(lang, "data.missing"), detail);
    const anew = await ask(lang, t(lang, "data.missing"), [detail], [
      { value: false, key: "data.missing.again" },
      { value: true, key: "data.missing.anew" },
    ]);
    if (anew === null) return;
    try {
      return await reopenData(anew);
    } catch (error) {
      const { code, message } = error as CoreError;
      if (code !== "E_DATA_MISSING") return screen.end("bad", t(lang, "setup.error"), "");
      path = message;
    }
  }
}

/**
 * Runs the steps that are left, after copying from `iso` if the player just chose one. Does
 * nothing when the first start never began.
 */
export async function setUp(lang: Lang, screen: Screen, iso?: string): Promise<void> {
  const copy = async (from: string): Promise<void> => {
    if (!from) throw { code: "E_SETUP_ISO_MISSING", message: "" } satisfies CoreError;
    screen.busy(t(lang, "setup.copying"), t(lang, "setup.copying.detail"));
    await copyDisc(from);
  };
  try {
    if (iso !== undefined) await copy(iso);
    for (;;) {
      const state = await setupState();
      if (!state) return;
      if (state.stage === "copy") {
        await copy(state.iso ?? "");
      } else if (state.stage === "art") {
        screen.busy(t(lang, "setup.art"), t(lang, "setup.art.detail"));
        await convertArt(lang);
      } else if (state.stage === "build") {
        await checkBuilder();
        // The card is behind the show now: Back asks to quit instead of stopping the build.
        screen.end("idle", "", "");
        await runShow(lang, state.updating);
      } else {
        location.replace(state.stage === "save_import" ? "/import.html?setup" : "/home.html");
        return;
      }
    }
  } catch (error) {
    const { code, message } = error as CoreError;
    if (code === "E_DATA_MISSING") return missingData(lang, screen, message);
    if (code === "E_CANCELLED") {
      screen.end("idle", t(lang, "setup.cancelled"), t(lang, "setup.cancelled.detail"));
      return;
    }
    const key = PROBLEMS[code];
    if (!key) return screen.end("bad", t(lang, "setup.error"), "");
    const verdict = code === "E_BUILD_MISSING" ? "idle" : "bad";
    screen.end(verdict, t(lang, key), t(lang, `${key}.detail`));
  }
}
