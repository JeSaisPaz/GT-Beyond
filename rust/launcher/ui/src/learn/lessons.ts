// The lessons: what each starts from, one solution, and how the game's `[gtts]` lines show that
// the mission is done. Only what the game provides is used. Their words are
// `learn.<id>.*` in locales/.

export type Licence = "B" | "A" | "S";

export interface Lesson {
  id: string;
  licence: Licence;
  starter: string;
  solution: string;
  /** Whether a test in the game, whose lines these are, did the mission. */
  passed(trace: string[]): boolean;
}

const count = (trace: string[], line: RegExp): number => trace.filter((each) => line.test(each)).length;
const MAIN_MENU = /^event menu_open GTTopRoot$/;

/** A script of one handler: what it does when the main menu opens. */
function onMainMenu(imports: string, before: string, body: string): string {
  return `import { on } from "gtts:events";
import type { EventPayload, EventsResult } from "gtts:events";
${imports}
${before}
export function main(): void {
  on("menu_open", (payload: EventPayload): EventsResult<nil> => {
    if (payload.kind == "menu_open" && payload.menuId == "GTTopRoot") {
${body}
    }
    return { ok: true, value: null };
  });
}
`;
}

function onRaceEnd(body: string): string {
  return `import { on } from "gtts:events";
import type { EventPayload, EventsResult } from "gtts:events";
import { addCredits } from "gtts:career";

export function main(): void {
  on("race_end", (payload: EventPayload): EventsResult<nil> => {
    if (payload.kind == "race_end") {
${body}
    }
    return { ok: true, value: null };
  });
}
`;
}

const CAREER = (names: string): string => `import { ${names} } from "gtts:career";`;
const UI = `import { notify } from "gtts:ui";`;
const CUPS = `
const cups: string[] = ["Autumn Cup", "Winter Cup", "Grand Valley Finale"];
`;

export const LESSONS: Lesson[] = [
  {
    id: "pay",
    licence: "B",
    starter: onMainMenu(CAREER("addCredits"), "", "      addCredits(1);"),
    solution: onMainMenu(CAREER("addCredits"), "", "      addCredits(5000);"),
    passed: (trace) => count(trace, /^credits add 5000$/) > 0,
  },
  {
    id: "hello",
    licence: "B",
    starter: onMainMenu(UI, "", `      notify("Hello, driver");`),
    solution: onMainMenu(UI, "", `      notify("Hello, Kazunori");`),
    passed: (trace) => count(trace, /^notify Hello, (?!driver$).+/) > 0,
  },
  {
    id: "visits",
    licence: "B",
    starter: onMainMenu(UI, "\nlet visits: int = 0;\n", `      notify("Visit " + visits);`),
    solution: onMainMenu(UI, "\nlet visits: int = 0;\n", `      visits = visits + 1;\n      notify("Visit " + visits);`),
    passed: (trace) => count(trace, /^notify Visit 1$/) > 0 && count(trace, /^notify Visit 2$/) > 0,
  },
  {
    id: "once",
    licence: "B",
    starter: onMainMenu(CAREER("addCredits"), "\nlet paid: boolean = false;\n", "      addCredits(1000);"),
    solution: onMainMenu(
      CAREER("addCredits"),
      "\nlet paid: boolean = false;\n",
      "      if (!paid) {\n        paid = true;\n        addCredits(1000);\n      }",
    ),
    passed: (trace) => count(trace, MAIN_MENU) > 1 && count(trace, /^credits add 1000$/) === 1,
  },
  {
    id: "day",
    licence: "A",
    starter: onMainMenu(`${CAREER("day")}\n${UI}`, "", `      notify("Day ?");`),
    solution: onMainMenu(
      `${CAREER("day")}\n${UI}`,
      "",
      `      const today = day();\n      if (today.ok) {\n        notify("Day " + today.value);\n      }`,
    ),
    passed: (trace) => count(trace, /^notify Day \d+$/) > 0,
  },
  {
    id: "car",
    licence: "A",
    starter: onMainMenu(CAREER("addCar"), "\nlet given: boolean = false;\n", "      // your lines here"),
    solution: onMainMenu(
      CAREER("addCar"),
      "\nlet given: boolean = false;\n",
      `      if (!given) {\n        given = true;\n        addCar("ac_427_sc_66");\n      }`,
    ),
    passed: (trace) => count(trace, /^car add ac_427_sc_66$/) === 1,
  },
  {
    id: "cups",
    licence: "A",
    starter: onMainMenu(UI, CUPS, "      notify(cups[0]);"),
    solution: onMainMenu(UI, CUPS, "      notify(cups[cups.length - 1]);"),
    passed: (trace) => count(trace, /^notify Grand Valley Finale$/) > 0,
  },
  {
    id: "greet",
    licence: "S",
    starter: onMainMenu(UI, "\n// your function here\n", `      notify("?");`),
    solution: onMainMenu(
      UI,
      `\nfunction greeting(name: string): string {\n  return "Welcome, " + name;\n}\n`,
      `      notify(greeting("driver"));`,
    ),
    passed: (trace) => count(trace, /^notify Welcome, .+/) > 0,
  },
  {
    id: "finish",
    licence: "S",
    starter: onRaceEnd("      addCredits(2000);"),
    solution: onRaceEnd("      if (payload.finished) {\n        addCredits(2000);\n      }"),
    // Every finished race is paid, and only those.
    passed: (trace) => {
      const finished = count(trace, /^event race_end place=[1-9]/);
      return finished > 0 && count(trace, /^event race_end /) > finished && count(trace, /^credits add 2000$/) === finished;
    },
  },
  {
    id: "podium",
    licence: "S",
    starter: onRaceEnd("      if (payload.finished) {\n        addCredits(10000);\n      }"),
    solution: onRaceEnd("      if (payload.finished && payload.position <= 3) {\n        addCredits(10000);\n      }"),
    // Paid for a podium, and not for a finish behind it or a race given up.
    passed: (trace) => {
      const podium = count(trace, /^event race_end place=[1-3] /);
      return count(trace, /^event race_end /) > podium && podium > 0 && count(trace, /^credits add 10000$/) === podium;
    },
  },
];

/** The first lesson of the entry for people who know TypeScript. */
export const AFTER_BASICS: Licence = "A";

export function lessonById(id: string): Lesson | undefined {
  return LESSONS.find((lesson) => lesson.id === id);
}
