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
/** A script of one thing done the first time the main menu opens. */
const onFirstMenu = (imports: string, body: string): string => `import { on } from "gtts:events";
${imports}

let done: boolean = false;

export function main(): void {
  on("menu_open", (event) => {
    if (event.menuId == "GTTopRoot" && !done) {
      done = true;
${body}
    }
  });
}
`;

const launch = (course: string, laps: number, skill: number): string =>
  onFirstMenu(
    `import { launchRace } from "gtts:gameplay";\n${UI}`,
    `      const race = launchRace({
        courseId: "${course}",
        laps: ${laps},
        playerCarId: "ac_427_sc_66",
        opponents: [{ carId: "s2000_99", aiSkill: ${skill} }],
      });
      notify(race.ok ? "Ready to race" : race.message);`,
  );

const pitPage = (press: string): string =>
  onFirstMenu(
    `import { closePage, notify, openPage } from "gtts:ui";`,
    `      openPage({
        title: "Pit wall",
        items: [
          {
            kind: "button",
            text: "Box, box",
            onPress: () => {
${press}
            },
          },
        ],
        onClose: () => {
          notify("Over and out");
        },
      });`,
  );

const nameOnScreen = (colour: string): string => `import { log } from "gtts:devtools";
import { on } from "gtts:events";
import { show } from "gtts:hud";

export function main(): void {
  on("race_grid", () => {
    const shown = show("name", [{ shape: "text", x: 240, y: 30, text: "Driver", colour: "${colour}", align: "centre" }]);
    log(shown.ok ? "shown" : shown.message);
  });
}
`;

const visitCount = (before: string, count: string): string => `import { log } from "gtts:devtools";
import { on } from "gtts:events";
import { getInt, keys, setInt } from "gtts:save";
${UI}
${before}
export function main(): void {
  on("menu_open", (event) => {
    if (event.menuId == "GTTopRoot") {
${count}
      const kept = keys();
      if (kept.ok) {
        log(\`kept: \${kept.value.join(", ")}\`);
      }
    }
  });
}
`;

const springCup = (points: string, more: string): string => `import { defineChampionship, openChampionship, standing } from "gtts:career";
import { log } from "gtts:devtools";
import { on } from "gtts:events";
import { notify } from "gtts:ui";

let done: boolean = false;

export function main(): void {
  const cup = defineChampionship({
    id: "spring",
    name: "Spring Cup",
    rounds: [
      { courseId: "suzuka_east_ps2", laps: 1, playerCarId: "ac_427_sc_66", opponents: [{ carId: "s2000_99", aiSkill: 40 }] },${more}
    ],
    points: [${points}],
    prizes: [{ credits: 10000 }],
    repeat: "always",
  });
  on("menu_open", (event) => {
    if (event.menuId == "GTTopRoot" && !done) {
      done = true;
      if (!cup.ok) {
        notify(cup.message);
        return;
      }
      const table = standing("spring");
      if (table.ok) {
        log(\`rounds: \${table.value.rounds}\`);
      }
      openChampionship("spring");
    }
  });
}
`;

const moonRace = (gravity: string, grip: string): string => `import { log } from "gtts:devtools";
import { on } from "gtts:events";
import { setPhysics } from "gtts:physics";

export function main(): void {
  on("race_start", () => {
    const set = setPhysics({ gravity: ${gravity}, cars: [{ car: 0, grip: ${grip} }] });
    log(set.ok ? "physics changed" : set.message);
  });
}
`;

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
    // Paid for a podium, and not for a finish behind it. A race given up does not show the difference.
    passed: (trace) => {
      const podium = count(trace, /^event race_end place=[1-3] /);
      return count(trace, /^event race_end place=4 /) > 0 && podium > 0 && count(trace, /^credits add 10000$/) === podium;
    },
  },
  {
    id: "race",
    licence: "S",
    starter: launch("autumn", 0, 200),
    solution: launch("r_autumn_ps2", 3, 50),
    passed: (trace) => count(trace, /^race launch r_autumn_ps2$/) > 0 && count(trace, /^notify Ready to race$/) > 0,
  },
  {
    id: "page",
    licence: "S",
    starter: pitPage("              // your lines here"),
    solution: pitPage(`              notify("Box, box!");\n              closePage();`),
    passed: (trace) => count(trace, /^notify Box, box!$/) > 0 && count(trace, /^notify Over and out$/) > 0,
  },
  {
    id: "hud",
    licence: "S",
    starter: nameOnScreen("yellow"),
    solution: nameOnScreen("#ffcc00"),
    passed: (trace) => count(trace, /^log shown$/) > 0,
  },
  {
    id: "save",
    licence: "S",
    starter: visitCount("\nlet visits: int = 0;\n", "      visits = visits + 1;\n      notify(`Visit ${visits}`);"),
    solution: visitCount(
      "",
      `      const before = getInt("visits");
      const visits = before.ok ? before.value + 1 : 1;
      setInt("visits", visits);
      notify(\`Visit \${visits}\`);`,
    ),
    passed: (trace) =>
      count(trace, /^notify Visit 1$/) > 0 && count(trace, /^notify Visit 2$/) > 0 && count(trace, /^log kept: visits$/) > 0,
  },
  {
    id: "cup",
    licence: "S",
    starter: springCup("", ""),
    solution: springCup(
      "10, 6",
      `\n      { courseId: "r_autumn_ps2", laps: 1, playerCarId: "ac_427_sc_66", opponents: [{ carId: "s2000_99", aiSkill: 60 }] },`,
    ),
    // Two rounds, and entered: its first round was started from its page.
    passed: (trace) => count(trace, /^log rounds: 2$/) > 0 && count(trace, /^championship spring entered /) > 0,
  },
  {
    id: "physics",
    licence: "S",
    starter: moonRace("30.0", "1.0"),
    solution: moonRace("0.3", "2.0"),
    passed: (trace) => count(trace, /^physics gravity=0\.3$/) > 0 && count(trace, /^physics car 0 grip=2$/) > 0,
  },
];

/** The first lesson of the entry for people who know TypeScript. */
export const AFTER_BASICS: Licence = "A";

export function lessonById(id: string): Lesson | undefined {
  return LESSONS.find((lesson) => lesson.id === id);
}
