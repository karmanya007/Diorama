// The interface's text, for translators (locales/README.md):
//   npm run strings            updates locales/template.json, checks catalogs
//   npm run strings -- zh-CN   also makes locales/zh-CN.json, or adds to it
//                              what is new (untranslated texts are "")
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = new URL('../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const LOCALES = new URL('locales/', root);

const files = (dir) =>
  readdirSync(new URL(dir, root), { withFileTypes: true })
    .sort((a, b) => a.name.localeCompare(b.name, 'en'))
    .flatMap((e) => (e.isDirectory() ? files(`${dir}${e.name}/`) : [`${dir}${e.name}`]))
    .filter((f) => /\.(svelte|js)$/.test(f) && !/\.test\.js$|\/i18n(\.svelte)?\.js$/.test(f));

const LITERAL = String.raw`'((?:[^'\\]|\\.)*)'`;
const unquote = (s) => s.replace(/\\(.)/g, '$1');

/** Every text there is, in the order of the sources. */
export function strings() {
  const found = new Set();
  for (const file of files('src/')) {
    const calls = new RegExp(String.raw`\b(?:tr|msg)\(\s*${LITERAL}|\btrn\([^']*?,\s*${LITERAL},\s*${LITERAL}`, 'g');
    // Of counted texts the one for many is the key.
    for (const [, one, , many] of read(file).matchAll(calls)) found.add(unquote(one ?? many));
  }
  for (const effect of JSON.parse(read('../../crates/diorama-project/src/effects/effects.json'))) {
    found.add(effect.label).add(effect.about);
    for (const s of effect.settings) {
      found.add(s.label);
      for (const [, label] of s.choices ?? []) found.add(label);
    }
  }
  const rust = (path, pattern) => {
    for (const [, text] of read(path).matchAll(pattern)) found.add(text);
  };
  rust('../../crates/diorama-project/src/particles.rs', /^ {8}(?:label|about): "([^"]+)",$/gm);
  rust('../dioramad/src/language.rs', /\btext\("([^"]+)"\)/g);
  return [...found];
}

const holes = (text) => [...new Set(text.match(/\{\w+\}/g) ?? [])].sort().join(' ');

/** What is wrong with a catalog; untranslated texts are not. */
export function problems(catalog, all) {
  const found = [];
  if (typeof catalog.$language !== 'string' || !catalog.$language) found.push('$language: the language’s own name is missing');
  const known = new Set(all);
  for (const [key, value] of Object.entries(catalog)) {
    if (key === '$language') continue;
    if (!known.has(key)) {
      found.push(`“${key}” is not a text of the interface (any more)`);
      continue;
    }
    const forms = value && typeof value === 'object' ? Object.values(value) : [value];
    if (value && typeof value === 'object' && !value.other) found.push(`“${key}”: the form “other” is missing`);
    for (const form of forms) {
      if (typeof form !== 'string') found.push(`“${key}”: not text`);
      // A form for one thing may leave the number out.
      else if (form && holes(form) !== holes(key) && !(forms.length > 1 && holes(form) === holes(key.replace('{n}', '')))) found.push(`“${key}”: needs ${holes(key) || 'no {…}'}, has ${holes(form) || 'none'}`);
    }
  }
  return found;
}

export const template = (all) => `${JSON.stringify(Object.fromEntries([['$language', ''], ...all.map((s) => [s, ''])]), null, 2)}\n`;

export const catalogs = () =>
  readdirSync(LOCALES)
    .filter((f) => f.endsWith('.json') && f !== 'template.json')
    .map((f) => [f.replace(/\.json$/, ''), JSON.parse(readFileSync(new URL(f, LOCALES), 'utf8'))]);

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const all = strings();
  writeFileSync(new URL('template.json', LOCALES), template(all));
  const wanted = process.argv[2];
  if (wanted) {
    if (!/^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$/.test(wanted)) throw new Error(`${wanted}: a language tag such as zh-CN, please`);
    const file = new URL(`${wanted}.json`, LOCALES);
    const now = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {};
    const next = Object.fromEntries([['$language', now.$language ?? ''], ...all.map((s) => [s, now[s] ?? ''])]);
    writeFileSync(file, `${JSON.stringify(next, null, 2)}\n`);
  }
  console.log(`${all.length} texts`);
  for (const [language, catalog] of catalogs()) {
    const missing = all.filter((s) => !catalog[s]).length;
    console.log(`${language}: ${missing} not translated yet`);
    for (const p of problems(catalog, all)) console.log(`  ${p}`);
  }
}
