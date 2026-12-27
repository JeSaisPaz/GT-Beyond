// Every visible string is a key of locales/<lang>.json.

export type Lang = "en" | "es" | "fr" | "zh";

const tables: Partial<Record<Lang, Record<string, string>>> = {};

export function addStrings(lang: Lang, table: Record<string, string>): void {
  tables[lang] = table;
}

/** Loads `lang` and English, its fallback. */
export async function loadStrings(lang: Lang): Promise<void> {
  await Promise.all(
    [...new Set<Lang>(["en", lang])].map(async (code) => {
      const response = await fetch(`/locales/${code}.json`);
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      addStrings(code, (await response.json()) as Record<string, string>);
    }),
  );
}

/** The string of `key`, `{name}` replaced from `vars`; English, then the key itself, stand in. */
export function t(lang: Lang, key: string, vars?: Record<string, string>): string {
  const text = tables[lang]?.[key] ?? tables.en?.[key] ?? key;
  return vars ? text.replace(/\{(\w+)\}/g, (whole, name: string) => vars[name] ?? whole) : text;
}

/** Fills the elements marked `data-i18n` and tells the page its language (for CJK shapes). */
export function localize(lang: Lang): void {
  document.documentElement.lang = lang;
  for (const element of document.querySelectorAll<HTMLElement>("[data-i18n]")) {
    element.textContent = t(lang, element.dataset.i18n!);
  }
}
