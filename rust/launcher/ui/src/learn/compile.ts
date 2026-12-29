// The gtts compiler in the window (tools/gtts/compiler, packed into /gtts by build.rs). Loaded the
// first time a script is checked: TypeScript is large.

export interface Diagnostic {
  line: number;
  col: number;
  code: string;
  message: string;
}

export interface Compiled {
  /** The `.adc`, or null with the reasons. */
  bytes: Uint8Array | null;
  diagnostics: Diagnostic[];
}

interface Compiler {
  load(readText: (url: URL) => Promise<string>): Promise<void>;
  compileScript(source: string, messages?: Record<string, string>): Compiled;
}

let loading: Promise<Compiler> | null = null;
const messages: Partial<Record<string, Record<string, string>>> = {};

/** The language's TypeScript messages, packed under /gtts/locales; English needs none. */
async function diagnostics(lang: string): Promise<Record<string, string> | undefined> {
  const name = lang === "zh" ? "zh-cn" : lang;
  if (name === "en") return undefined;
  if (!(name in messages)) {
    const response = await fetch(`/gtts/locales/${name}.json`);
    messages[name] = response.ok ? ((await response.json()) as Record<string, string>) : undefined;
  }
  return messages[name];
}

async function load(): Promise<Compiler> {
  // TypeScript is a classic script that leaves the global `ts`.
  await new Promise<void>((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "/gtts/typescript.js";
    script.addEventListener("load", () => resolve());
    script.addEventListener("error", () => reject(new Error("TypeScript did not load")));
    document.head.append(script);
  });
  const path = "/gtts/tools/gtts/compiler/web.js";
  const compiler = (await import(path)) as Compiler;
  await compiler.load(async (url) => (await fetch(url)).text());
  return compiler;
}

/** `lang`: the TypeScript diagnostics' language ("en", "fr", "es" or "zh"). */
export async function compile(source: string, lang = "en"): Promise<Compiled> {
  // One that failed is not kept: the next check tries again.
  loading ??= load().catch((error: unknown) => {
    loading = null;
    throw error;
  });
  return (await loading).compileScript(source, await diagnostics(lang));
}
