import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { addStrings, t } from "../src/i18n.js";

const table = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`../../locales/${lang}.json`, import.meta.url), "utf8"));
const vars = (text: string): string[] => [...text.matchAll(/\{\w+\}/g)].map((m) => m[0]).sort();

test("every language has every English string, with the same {vars}", () => {
  const english = table("en");
  for (const lang of ["es", "fr", "zh"]) {
    const other = table(lang);
    for (const [key, text] of Object.entries(english)) {
      assert.ok(other[key], `${lang} is missing ${key}`);
      assert.deepEqual(vars(other[key]), vars(text), `${lang} ${key}`);
    }
  }
});

test("a string that a language lacks shows in English", () => {
  addStrings("en", { hello: "Hello {name}" });
  addStrings("fr", {});
  assert.equal(t("fr", "hello", { name: "Ayrton" }), "Hello Ayrton");
});
