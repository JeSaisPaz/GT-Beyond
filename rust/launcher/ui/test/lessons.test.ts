// Every lesson's code is compiled with the window's own compiler, uses only what the game
// provides, and its mission tells what it asks for from the start it gives.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";

import { LESSONS } from "../src/learn/lessons.js";

const at = (path: string): URL => new URL(`../../${path}`, import.meta.url);

interface Compiler {
  load(readText: (url: URL) => Promise<string>): Promise<void>;
  compileScript(source: string): { bytes: Uint8Array | null; diagnostics: unknown[] };
}

async function compiler(): Promise<Compiler> {
  const pack = (await import(at("tools/pack-compiler.mjs").href)) as { packCompiler(out: string): void };
  const out = at(".test-out/gtts/");
  pack.packCompiler(out.pathname);
  Object.assign(globalThis, { ts: createRequire(at("package.json"))("typescript") });
  const web = (await import(new URL("tools/gtts/compiler/web.js", out).href)) as Compiler;
  await web.load(async (url) => readFileSync(url, "utf8"));
  return web;
}

/** The gtts functions the game has: the list its loader checks a script against. */
const provided = new Set(
  [...readFileSync(at("../../../api/gtts-provided.inc"), "utf8").matchAll(/"(gtts:\w+::\w+)",/g)].map((m) => m[1]),
);

const used = (source: string): string[] =>
  [...source.matchAll(/^import \{ ([\w, ]+) \} from "(gtts:\w+)";$/gm)].flatMap((m) =>
    m[1]!.split(", ").map((name) => `${m[2]}::${name}`),
  );

test("every lesson's start and solution compile and use what the game provides", async () => {
  const web = await compiler();
  assert.ok(provided.has("gtts:events::on"));
  for (const lesson of LESSONS) {
    for (const source of [lesson.starter, lesson.solution]) {
      const built = web.compileScript(source);
      assert.deepEqual(built.diagnostics, [], `${lesson.id}: ${source}`);
      assert.ok(built.bytes!.length > 0);
      for (const name of used(source)) assert.ok(provided.has(name), `${lesson.id} uses ${name}`);
    }
  }
  const wrong = web.compileScript("export function main(): void {\n  const n: int = \"one\";\n}");
  assert.equal(wrong.bytes, null);
  assert.equal((wrong.diagnostics[0] as { line: number }).line, 2);
});

const MENU = "event menu_open GTTopRoot";
const finished = (place: number) => `event race_end place=${place} time=1'24.926 prize=1320`;
const quit = "event race_end place=0 time= prize=0";

/** The game's lines for each lesson: with the solution, and with the script it starts from. */
const RUNS: Record<string, { solved: string[]; unsolved: string[] }> = {
  pay: { solved: [MENU, "credits add 5000"], unsolved: [MENU, "credits add 1"] },
  hello: { solved: [MENU, "notify Hello, Kazunori"], unsolved: [MENU, "notify Hello, driver"] },
  visits: { solved: [MENU, "notify Visit 1", MENU, "notify Visit 2"], unsolved: [MENU, "notify Visit 0", MENU, "notify Visit 0"] },
  once: { solved: [MENU, "credits add 1000", MENU], unsolved: [MENU, "credits add 1000", MENU, "credits add 1000"] },
  day: { solved: [MENU, "notify Day 331"], unsolved: [MENU, "notify Day ?"] },
  car: { solved: [MENU, "car add ac_427_sc_66", MENU], unsolved: [MENU] },
  cups: { solved: [MENU, "notify Grand Valley Finale"], unsolved: [MENU, "notify Autumn Cup"] },
  greet: { solved: [MENU, "notify Welcome, driver"], unsolved: [MENU, "notify ?"] },
  finish: {
    solved: [finished(4), "credits add 2000", quit],
    unsolved: [finished(4), "credits add 2000", quit, "credits add 2000"],
  },
  podium: {
    solved: [finished(2), "credits add 10000", finished(4)],
    unsolved: [finished(2), "credits add 10000", finished(4), "credits add 10000"],
  },
  race: {
    solved: [MENU, "race launch r_autumn_ps2", "notify Ready to race"],
    unsolved: [MENU, "notify no course of this id"],
  },
  page: { solved: [MENU, "notify Box, box!", "notify Over and out"], unsolved: [MENU, "notify Over and out"] },
  hud: { solved: ["event race_start", "log shown"], unsolved: ["event race_start", "log shape 0: colour is no colour"] },
  save: {
    solved: [MENU, "notify Visit 1", "log kept: visits", MENU, "notify Visit 2", "log kept: visits"],
    unsolved: [MENU, "notify Visit 1", "log kept: ", MENU, "notify Visit 2", "log kept: "],
  },
  cup: {
    solved: [MENU, "log rounds: 2", "championship spring entered fee=0", "race launch suzuka_east_ps2"],
    unsolved: [MENU, "notify points must be a list of 1 to 4"],
  },
  physics: {
    solved: ["event race_start", "log physics changed", "physics gravity=0.3", "physics car 0 grip=2"],
    unsolved: ["event race_start", "log gravity: 0.1 to 10 is needed"],
  },
};

test("a mission is passed by its solution's lines, not by the starting script's or by none", () => {
  for (const lesson of LESSONS) {
    const run = RUNS[lesson.id]!;
    assert.equal(lesson.passed(run.solved), true, lesson.id);
    assert.equal(lesson.passed(run.unsolved), false, lesson.id);
    assert.equal(lesson.passed([]), false, lesson.id);
  }
});

test("every lesson has its words", () => {
  const english = JSON.parse(readFileSync(at("locales/en.json"), "utf8")) as Record<string, string>;
  for (const lesson of LESSONS) {
    for (const part of ["name", "mission", "hint"]) assert.ok(english[`learn.${lesson.id}.${part}`], `${lesson.id}.${part}`);
  }
});
