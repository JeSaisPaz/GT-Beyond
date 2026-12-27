// Packs the gtts compiler for the launcher's window into <out>: the compiler's own modules with
// their Node imports turned to node.js, TypeScript, and the declarations the compiler reads.
// build.rs runs it for the window, the lessons' test for itself.
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, posix, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../../../..');
const typescript = dirname(createRequire(join(here, '../package.json')).resolve('typescript'));

export function packCompiler(out) {
  rmSync(out, { recursive: true, force: true });
  const seen = new Set();
  const pack = (path) => {
    if (seen.has(path)) return;
    seen.add(path);
    const name = relative(repo, path).replaceAll('\\', '/');
    const shim = posix.relative(posix.dirname(name), 'node.js');
    const text = readFileSync(path, 'utf8').replace(
      /(\bfrom\s+|\bimport\s+)(['"])([^'"]+)\2/g,
      (whole, keyword, quote, specifier) => {
        if (specifier.startsWith('node:')) return `${keyword}${quote}${shim.startsWith('.') ? shim : `./${shim}`}${quote}`;
        if (!specifier.startsWith('.')) return whole;
        const target = resolve(dirname(path), specifier);
        if (!target.endsWith('node.js')) pack(target);
        return `${keyword}${quote}${specifier.replace(/\.mjs$/, '.js')}${quote}`;
      },
    );
    const target = join(out, name.replace(/\.mjs$/, '.js'));
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  };
  pack(join(repo, 'tools/gtts/compiler/web.mjs'));
  copyFileSync(join(here, 'node-shim.js'), join(out, 'node.js'));
  copyFileSync(join(typescript, 'typescript.js'), join(out, 'typescript.js'));
  // The lessons' TypeScript messages in the launcher's other languages.
  mkdirSync(join(out, 'locales'));
  for (const [lang, folder] of [['fr', 'fr'], ['es', 'es'], ['zh-cn', 'zh-cn']]) {
    copyFileSync(join(typescript, folder, 'diagnosticMessages.generated.json'), join(out, 'locales', `${lang}.json`));
  }
  const files = {};
  for (const file of readdirSync(typescript)) {
    if (/^lib\.(es5|es20(1\d|20)(\..*)?|decorators(\.legacy)?)\.d\.ts$/.test(file)) {
      files[`lib/${file}`] = readFileSync(join(typescript, file), 'utf8');
    }
  }
  for (const file of ['tools/adhoc/lib/builtins.d.ts', 'api/gtts-lib.d.ts', 'api/gtts.d.ts', 'api/gtts-manifest.json']) {
    files[file] = readFileSync(join(repo, file), 'utf8');
  }
  writeFileSync(join(out, 'files.json'), JSON.stringify(files));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) packCompiler(resolve(process.argv[2]));
