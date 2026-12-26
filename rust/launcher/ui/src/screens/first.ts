// First start: choose a disc image, see what it is and set the game up. No game art: there is none yet.

import { pickFile } from "../components/files.js";
import { hints, type Hint } from "../components/hints.js";
import { confirmQuit } from "../components/quit.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import { cancelJob, checkDisc, onProgress, shellInfo, type CoreError, type DiscCheck } from "../ipc.js";
import { pushScope, startNav } from "../nav.js";
import { setUp, type Screen } from "./setup.js";

/** Set before anything is shown. */
let lang: Lang = "en";

const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;
const card = find<HTMLElement>("[data-card]");
const choose = find<HTMLButtonElement>("[data-choose]");
const chooseLabel = find<HTMLElement>("[data-choose] .tile-label");
const cancel = find<HTMLButtonElement>("[data-cancel]");
const bar = find<HTMLProgressElement>("[data-bar]");
const percent = find<HTMLElement>("[data-percent]");
const headline = find<HTMLElement>("[data-headline]");
const detail = find<HTMLElement>("[data-detail]");
const disc = find<HTMLElement>("[data-disc]");

/** The folder the last file came from; the browser opens there again. */
let folder = "";

type Verdict = "idle" | "busy" | "good" | "bad";

function say(verdict: Verdict, head = "", more = "", discLine = ""): void {
  card.dataset.verdict = verdict;
  headline.textContent = head;
  detail.textContent = more;
  disc.textContent = discLine;
}

function show(result: DiscCheck): void {
  switch (result.result) {
    case "ok":
      say("good", t(lang, "first.ok"), "", `${result.title} · ${result.disc_id} · ${result.version} ✓`);
      break;
    case "wrong_disc":
      say("bad", t(lang, "first.wrong"), t(lang, "first.wrong.detail"), `${result.title} · ${result.disc_id} · ${result.version}`);
      break;
    case "not_psp":
      say("bad", t(lang, "first.notPsp"), t(lang, "first.notPsp.detail"));
      break;
    case "damaged":
      say("bad", t(lang, "first.damaged"), t(lang, "first.damaged.detail", { file: result.file }));
      break;
  }
}

async function run(path: string, name: string): Promise<void> {
  if (!name.toLowerCase().endsWith(".iso")) {
    say("bad", t(lang, "first.onlyIso"), t(lang, "first.onlyIso.detail", { name }));
    return;
  }
  await busy(async () => {
    startBar(t(lang, "first.checking"), name);
    try {
      const result = await checkDisc(path);
      show(result);
      if (result.result === "ok") await setUp(lang, screen, path);
    } catch (error) {
      const { code } = error as CoreError;
      if (code === "E_CANCELLED") say("idle", t(lang, "first.cancelled"));
      else say("bad", t(lang, "first.error"));
    }
  });
}

/** Runs a long step with the Choose button off. */
async function busy(step: () => Promise<void>): Promise<void> {
  choose.disabled = true;
  try {
    await step();
  } finally {
    choose.disabled = false;
    if (card.dataset.verdict !== "idle" || disc.textContent) chooseLabel.textContent = t(lang, "first.again");
    choose.focus();
  }
}

function startBar(head: string, more: string, discLine = ""): void {
  bar.value = 0;
  percent.textContent = "0 %";
  say("busy", head, more, discLine);
  cancel.focus();
}

/** The card as the setup steps use it; the disc's line stays. */
const screen: Screen = {
  busy: (head, more) => startBar(head, more, disc.textContent ?? ""),
  end: (verdict, head, more) => say(verdict, head, more, disc.textContent ?? ""),
};

async function start(): Promise<void> {
  lang = (await shellInfo()).lang;
  await loadStrings(lang);
  localize(lang);
  const list: Hint[] = [
    { button: "accept", key: "hint.select" },
    { button: "back", key: "hint.back" },
    { button: "select", key: "hint.report" },
  ];
  hints(find("[data-hints]"), list, lang);
  await onProgress(({ done, total }) => {
    bar.value = total ? done / total : 0;
    percent.textContent = `${Math.floor(bar.value * 100)} %`;
  });
  choose.addEventListener("click", async () => {
    const picked = await pickFile({ lang, title: "files.title", start: folder });
    if (!picked) return;
    folder = picked.folder;
    await run(picked.path, picked.name);
  });
  cancel.addEventListener("click", () => void cancelJob());
  pushScope({
    root: find("main"),
    back: () => (card.dataset.verdict === "busy" ? void cancelJob() : confirmQuit(lang)),
  });
  await startNav({ screen: "first", lang, problem: (message) => say("bad", t(lang, "report.failed", { message })) });
  document.body.dataset.ready = "true";
  choose.focus();
  // A first start that was closed goes on where it was.
  await busy(() => setUp(lang, screen));
}

void start();
