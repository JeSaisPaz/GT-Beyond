// Stand-ins for the Node calls the gtts compiler makes, over files held in memory.

/** The files the compiler may read, by absolute path. */
export const files = new Map();

const text = (path) => {
  const found = files.get(path);
  if (found === undefined) throw new Error(`no such file: ${path}`);
  return found;
};

export const readFileSync = (path) => text(resolve(path));
export const existsSync = (path) => files.has(resolve(path));
export function writeFileSync() {
  throw new Error('nothing is written here');
}
export const mkdirSync = writeFileSync;

export function resolve(...parts) {
  const out = [];
  for (const part of parts) {
    if (part.startsWith('/')) out.length = 0;
    for (const name of part.split('/')) {
      if (name === '..') out.pop();
      else if (name && name !== '.') out.push(name);
    }
  }
  return `/${out.join('/')}`;
}
export const dirname = (path) => path.slice(0, path.lastIndexOf('/')) || '/';
export const basename = (path) => path.slice(path.lastIndexOf('/') + 1);
export const relative = (from, to) => (to.startsWith(`${from}/`) ? to.slice(from.length + 1) : `../${basename(to)}`);
export const sep = '/';
export const join = resolve;
export const fileURLToPath = (url) => decodeURIComponent(new URL(url).pathname);

export function createHash() {
  // Only a source with a decompiler annotation is hashed; a lesson's has none.
  throw new Error('annotated sources are not compiled here');
}

/** The bytes and encodings the .adc writer uses. */
export const Buffer = {
  from(value, encoding) {
    if (typeof value === 'string') {
      if (encoding === 'utf8') return new TextEncoder().encode(value);
      return Uint8Array.from(value, (c) => c.charCodeAt(0) & 0xff);
    }
    const bytes = Uint8Array.from(value);
    bytes.toString = (as) => (as === 'utf8' ? new TextDecoder().decode(bytes) : String.fromCharCode(...bytes));
    return bytes;
  },
  alloc: (length) => new Uint8Array(length),
};

/** `require('typescript')`: the global TypeScript, with a compiler host that reads `files`. */
export function createRequire(base) {
  const directory = resolve(fileURLToPath(base), '../../../lib');
  return () => {
    const ts = globalThis.ts;
    const patched = Object.create(ts);
    Object.defineProperty(patched, 'createCompilerHost', {
      value: (options) => ({
        getSourceFile: (name, version) => {
          const found = files.get(resolve(name));
          return found === undefined ? undefined : ts.createSourceFile(name, found, version, true);
        },
        getDefaultLibFileName: () => `${directory}/lib.es2020.d.ts`,
        getDefaultLibLocation: () => directory,
        writeFile: () => {},
        getCurrentDirectory: () => '/',
        getCanonicalFileName: (name) => name,
        useCaseSensitiveFileNames: () => true,
        getNewLine: () => '\n',
        fileExists: (name) => files.has(resolve(name)),
        readFile: (name) => files.get(resolve(name)),
        directoryExists: () => true,
        getDirectories: () => [],
        options,
      }),
    });
    return patched;
  };
}
