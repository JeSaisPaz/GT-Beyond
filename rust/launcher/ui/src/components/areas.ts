// What a mod changes, in the player's words. Rust works the names out from the mod's files; a newer Workshop may
// name something this GT Beyond has no words for, which is left out.

import { t, type Lang } from "../i18n.js";

export function areaWords(lang: Lang, areas: string[] | null | undefined): string[] {
  return (areas ?? []).flatMap((area) => {
    const words = t(lang, `area.${area}`);
    return words === `area.${area}` ? [] : [words];
  });
}

export const bullets = (words: string[]): string[] => words.map((word) => `• ${word}`);
