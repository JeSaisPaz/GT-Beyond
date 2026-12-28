// Learn GTTS: the lessons by licence, and one lesson with its editor, check and test in the game.

import { hints } from "../components/hints.js";
import { problem as errorProblem } from "../components/ask.js";
import { loadStrings, localize, t, type Lang } from "../i18n.js";
import { awardMedal, lessonMedals, shellInfo, testLesson, type Medals } from "../ipc.js";
import { compile, type Compiled, type Diagnostic } from "../learn/compile.js";
import { AFTER_BASICS, LESSONS, lessonById, type Lesson, type Licence } from "../learn/lessons.js";
import { pushScope, startNav } from "../nav.js";

const ENTRIES = ["zero", "typescript"] as const;
type Entry = (typeof ENTRIES)[number];

/** Kept over visits: the entry, what was written, and the help taken in each lesson. */
const ENTRY = "learn.entry";
const code = (id: string) => `learn.code.${id}`;
const helped = (id: string) => `learn.help.${id}`;

const GOLD = 3;
const SILVER = 2;
const BRONZE = 1;

const find = <E extends Element>(selector: string): E => document.querySelector<E>(selector)!;

/** Set before anything is shown. */
let lang: Lang = "en";
let medals: Medals = {};
let entry: Entry = (localStorage.getItem(ENTRY) as Entry | null) ?? "zero";
let open: Lesson | null = null;

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text) made.textContent = text;
  return made;
}

function button(className: string, id: string, label: string): HTMLButtonElement {
  const made = element("button", className, label);
  made.type = "button";
  made.dataset.id = id;
  made.dataset.key = id;
  return made;
}

function say(text: string, bad = false): void {
  const line = find<HTMLElement>("[data-message]");
  line.textContent = text;
  line.classList.toggle("bad", bad);
}

const medalName = (medal: number | undefined): string =>
  medal ? t(lang, `learn.medal.${medal}`) : t(lang, "learn.medal.none");

const licences = (): Licence[] => {
  const all: Licence[] = ["B", "A", "S"];
  return entry === "zero" ? all : all.slice(all.indexOf(AFTER_BASICS));
};

function tabs(): void {
  find("[data-tabs]").replaceChildren(
    ...ENTRIES.map((each) => {
      const tab = button("tab", `learn.entry.${each}`, t(lang, `learn.entry.${each}`));
      tab.setAttribute("aria-selected", String(each === entry));
      tab.addEventListener("click", () => {
        entry = each;
        localStorage.setItem(ENTRY, each);
        list();
        find<HTMLButtonElement>(`[data-id="learn.entry.${each}"]`).focus();
      });
      return tab;
    }),
  );
}

function list(selected?: string): void {
  open = null;
  tabs();
  const section = element("section");
  for (const licence of licences()) {
    section.append(element("h2", "", t(lang, "learn.licence", { licence })));
    for (const lesson of LESSONS.filter((each) => each.licence === licence)) {
      const row = button("row lesson-row", `learn.${lesson.id}.name`, "");
      row.dataset.lesson = lesson.id;
      const medal = medals[lesson.id];
      row.append(
        element("span", "row-name", `${LESSONS.indexOf(lesson) + 1}. ${t(lang, `learn.${lesson.id}.name`)}`),
        element("span", medal ? "medal won" : "medal", medalName(medal)),
      );
      row.addEventListener("click", () => show(lesson));
      section.append(row);
    }
  }
  find("[data-panel]").replaceChildren(section);
  say(t(lang, `learn.entry.${entry}.about`));
  const row = selected ? section.querySelector<HTMLElement>(`[data-lesson="${selected}"]`) : null;
  (row ?? section.querySelector<HTMLElement>(".row"))?.focus();
}

/** One compiler diagnostic in the player's language: TypeScript's own translation, or our few plain ones. */
function diagnostic(each: Diagnostic): string {
  let message = each.message;
  if (!each.code.startsWith("TS")) {
    const quoted = /'([^']*)'/.exec(each.message)?.[1] ?? each.message;
    if (each.code === "UNKNOWN_VARIABLE") message = t(lang, "learn.diag.unknownName", { name: quoted });
    else if (each.code === "UNKNOWN_GTTS_MODULE") message = t(lang, "learn.diag.module", { name: quoted });
    else if (each.code === "UNKNOWN_GTTS_EXPORT") message = t(lang, "learn.diag.export", { name: quoted });
    else if (each.code === "UNSUPPORTED_HOST_API" || each.code === "UNSUPPORTED_INTRINSIC") {
      message = t(lang, "learn.diag.notAvailable", { name: quoted });
    } else message = t(lang, "learn.diag.unsupported");
  }
  return t(lang, "learn.error", { line: String(each.line), message });
}

/** Why the game did not load the script: our words, not the game's English log. */
function skipped(lang: Lang, why: string): string {
  const uses = /^it uses (.+)$/.exec(why);
  if (uses) return t(lang, "learn.skipped", { why: t(lang, "learn.skipped.uses", { what: uses[1]! }) });
  if (/^is one script more/.test(why)) return t(lang, "learn.error", { line: "?", message: why });
  return t(lang, "learn.skipped.generic");
}

/** Starts or stops writing in the lesson's editor, and says how to do the other. */
function write(editor: HTMLTextAreaElement, on: boolean): void {
  editor.readOnly = !on;
  if (document.activeElement === editor) say(t(lang, on ? "learn.editor.stop" : "learn.editor.edit"));
}

function show(lesson: Lesson): void {
  open = lesson;
  const section = element("section");
  const editor = element("textarea", "editor");
  editor.spellcheck = false;
  editor.value = localStorage.getItem(code(lesson.id)) ?? lesson.starter;
  editor.addEventListener("input", () => localStorage.setItem(code(lesson.id), editor.value));
  // Until it is chosen it is only looked at, so that the keys and the pad can pass over it.
  editor.readOnly = true;
  editor.addEventListener("click", () => write(editor, true));
  editor.addEventListener("focus", () => say(t(lang, editor.readOnly ? "learn.editor.edit" : "learn.editor.stop")));
  editor.addEventListener("blur", () => write(editor, false));
  // Tab writes spaces; Esc stops writing.
  editor.addEventListener("keydown", (event) => {
    if (event.key !== "Tab" || editor.readOnly) return;
    event.preventDefault();
    editor.setRangeText("  ", editor.selectionStart, editor.selectionEnd, "end");
    editor.dispatchEvent(new Event("input"));
  });
  const heading = element("h2", "", `${LESSONS.indexOf(lesson) + 1}. ${t(lang, `learn.${lesson.id}.name`)}`);
  heading.id = "lesson-name";
  const mission = element("p", "mission", t(lang, `learn.${lesson.id}.mission`));
  mission.id = "lesson-mission";
  editor.setAttribute("aria-labelledby", heading.id);
  editor.setAttribute("aria-describedby", mission.id);
  // Both are read out when they change.
  const verdict = element("p", "verdict");
  verdict.setAttribute("role", "status");
  const help = element("div");
  help.setAttribute("role", "status");
  const judge = (text: string, kind: "good" | "bad" | "") => {
    verdict.textContent = text;
    verdict.className = `verdict ${kind}`;
    verdict.scrollIntoView({ block: "nearest" });
  };
  const took = (): number => Number(localStorage.getItem(helped(lesson.id)) ?? GOLD);
  const take = (medal: number) => localStorage.setItem(helped(lesson.id), String(Math.min(took(), medal)));

  const check = async (): Promise<Compiled | null> => {
    judge(t(lang, "learn.checking"), "");
    const built = await compile(editor.value, lang);
    if (built.bytes) judge(t(lang, "learn.compiles"), "good");
    else judge(built.diagnostics.map(diagnostic).join("\n"), "bad");
    return built.bytes ? built : null;
  };
  const test = async () => {
    const built = await check();
    // The lesson was left while it compiled: nothing to run.
    if (!built?.bytes || !editor.isConnected) return;
    judge(t(lang, "learn.running"), "");
    const run = await testLesson(editor.value, [...built.bytes]);
    if (run.skipped) return judge(skipped(lang, run.skipped), "bad");
    if (run.outcome.result === "crashed") return judge(t(lang, "learn.crashed"), "bad");
    if (run.outcome.result === "no_graphics") return judge(t(lang, "play.noGraphics"), "bad");
    const did = run.trace.filter((line) => !line.startsWith("event menu_open ")).join("\n") || t(lang, "learn.nothing");
    if (!lesson.passed(run.trace)) return judge(`${t(lang, "learn.notYet")}\n${did}`, "bad");
    medals = await awardMedal(lesson.id, took());
    judge(`${t(lang, "learn.passed", { medal: medalName(medals[lesson.id]) })}\n${did}`, "good");
  };

  const actions = element("div", "actions");
  const action = (id: string, run: () => void | Promise<void>) => {
    const made = button("small", id, t(lang, id));
    made.addEventListener("click", async () => {
      if (made.getAttribute("aria-disabled") === "true") return;
      made.setAttribute("aria-disabled", "true");
      try {
        await run();
      } catch (error) {
        judge(errorProblem(lang, error), "bad");
      }
      made.removeAttribute("aria-disabled");
      made.focus();
    });
    actions.append(made);
    return made;
  };
  action("learn.check", async () => void (await check()));
  action("learn.test", test);
  action("learn.hint", () => {
    take(SILVER);
    help.replaceChildren(element("p", "hint", t(lang, `learn.${lesson.id}.hint`)));
  });
  action("learn.solution", () => {
    take(BRONZE);
    help.replaceChildren(element("pre", "solution", lesson.solution));
  });
  action("learn.reset", () => {
    editor.value = lesson.starter;
    localStorage.removeItem(code(lesson.id));
    judge("", "");
  });
  action("learn.back", () => list(lesson.id));

  section.append(
    heading,
    mission,
    editor,
    actions,
    verdict,
    help,
  );
  const panel = find<HTMLElement>("[data-panel]");
  panel.replaceChildren(section);
  say(t(lang, "learn.how"));
  // A lesson opens at its top, the mission in sight. Test is chosen where it can be seen too, else the code.
  panel.scrollTop = 0;
  const run = section.querySelector<HTMLButtonElement>(`[data-id="learn.test"]`)!;
  const seen = run.getBoundingClientRect().bottom <= panel.getBoundingClientRect().bottom;
  (seen ? run : editor).focus({ preventScroll: true });
}

async function start(): Promise<void> {
  const info = await shellInfo();
  lang = info.lang;
  await loadStrings(lang);
  localize(lang);
  // Medals that cannot be read count as none: the lessons are still there to be done.
  medals = await lessonMedals().catch(() => ({}));

  const leave = () => location.replace("/home.html");
  const back = () => (open ? list(open.id) : leave());
  find("[data-done]").addEventListener("click", back);
  hints(
    find("[data-hints]"),
    [
      { button: "accept", key: "hint.select" },
      { button: "back", key: "hint.back" },
      { button: "select", key: "hint.report" },
    ],
    lang,
  );
  pushScope({
    root: document.body,
    back,
    // Enter on the editor writes in it; Esc stops writing before it leaves the lesson.
    handle: (nav) => {
      const editor = document.activeElement;
      if (!(editor instanceof HTMLTextAreaElement) || nav !== (editor.readOnly ? "accept" : "back")) return false;
      write(editor, editor.readOnly);
      return true;
    },
  });
  await startNav({ screen: "learn", lang, problem: (message) => say(t(lang, "report.failed", { message }), true) });
  const wanted = lessonById(new URLSearchParams(location.search).get("lesson") ?? "");
  if (wanted) show(wanted);
  else list();
  document.body.dataset.ready = "true";
}

void start();
