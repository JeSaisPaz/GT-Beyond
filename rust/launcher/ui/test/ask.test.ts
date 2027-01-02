import assert from "node:assert/strict";
import { test } from "node:test";
import { Window as HappyDom } from "happy-dom";

import { addStrings } from "../src/i18n.js";
import { downloading } from "../src/components/ask.js";

/** What `job-progress` carries: bytes done of total, `total` 0 when unknown. */
type Progress = { done: number; total: number };

/** The window of the screens, with Tauri's event listen standing in for the real one. */
function page(): { hear: (progress: Progress) => void } {
  const window = new HappyDom();
  globalThis.document = window.document as unknown as Document;
  let hear: ((progress: Progress) => void) | undefined;
  const page = window as unknown as Window & typeof globalThis;
  page.__TAURI__ = {
    event: {
      listen: async (_name: string, answer: (event: { payload: Progress }) => void) => {
        hear = (progress) => answer({ payload: progress });
        return () => {};
      },
    },
  } as Window["__TAURI__"];
  globalThis.window = page;
  const tells = (progress: Progress): void => hear?.(progress);
  return { hear: tells };
}

test("a download's bar says how many bytes have arrived", async () => {
  addStrings("en", { "work.title": "Working…", "work.cancel": "Stop" });
  const { hear } = page();
  let settle!: (value: number) => void;
  const work = new Promise<number>((resolve) => (settle = resolve));
  const done = downloading("en", work);
  await new Promise((resolve) => setTimeout(resolve, 0));

  const bar = () => document.querySelector<HTMLProgressElement>("dialog progress");
  assert.ok(bar(), "the wait holds a bar");
  assert.equal(bar()!.value, 0, "nothing has arrived yet");

  hear({ done: 5, total: 10 });
  assert.equal(bar()!.value, 0.5);

  hear({ done: 10, total: 0 });
  assert.equal(bar()!.value, 0, "a total nobody tells stays unset, not a guess");

  settle(7);
  assert.equal(await done, 7);
  assert.equal(document.querySelector("dialog"), null, "the wait ends with the work");
});

test("a publish's bar climbs with its shots and stays empty without a total", async () => {
  const { hear } = page();
  let settle!: (value: string) => void;
  const work = new Promise<string>((resolve) => (settle = resolve));
  const sent = downloading("en", work);
  await new Promise((resolve) => setTimeout(resolve, 0));

  const bar = () => document.querySelector<HTMLProgressElement>("dialog progress")!;
  // The shots of a mod's page, one after the other (workshop-client/src/publish.rs).
  const shots = [4096, 8192, 2048];
  const total = shots.reduce((all, size) => all + size, 0);
  let uploaded = 0;
  for (const size of shots) {
    uploaded += size;
    hear({ done: uploaded, total });
    assert.equal(bar().value, uploaded / total);
  }
  // A mod without pictures has nothing to measure: no guess.
  hear({ done: 0, total: 0 });
  assert.equal(bar().value, 0, "a total nobody tells stays unset, not a guess");

  settle("sent");
  assert.equal(await sent, "sent");
});
