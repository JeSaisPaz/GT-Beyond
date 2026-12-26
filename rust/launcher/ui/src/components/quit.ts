// "Quit GT Beyond?", so that a pad alone can leave.

import type { Lang } from "../i18n.js";
import { t } from "../i18n.js";
import { quit } from "../ipc.js";
import { ask } from "./ask.js";

export function confirmQuit(lang: Lang): void {
  if (document.querySelector("dialog.quit")) return;
  const choices = [
    { value: false, key: "quit.no" },
    { value: true, key: "quit.yes" },
  ];
  void ask(lang, t(lang, "quit.title"), [], choices, "quit").then((leave) => (leave ? quit() : undefined));
}
