import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { catalogs, problems, strings, template } from '../../scripts/strings.mjs';
import { fill, matchLanguage, parts, translate, translateCount } from './i18n.js';

test('texts are looked up, filled in, or stay English', () => {
  const catalog = { 'Added {name}': '已添加 {name}', Save: '', 'Back|of the layers': '后面' };
  assert.equal(translate(catalog, 'Added {name}', { name: 'x' }), '已添加 x');
  assert.equal(translate(catalog, 'Save'), 'Save');
  assert.equal(translate(undefined, 'Back|of the layers'), 'Back');
  assert.equal(translate(catalog, 'Back|of the layers'), '后面');
  assert.equal(fill('{a} {b}', { a: '{b}', b: 1 }), '{b} 1', 'values are not filled in themselves');
});

test('counted texts', () => {
  const count = (catalog, language, n) => translateCount(catalog, language, n, '{n} key', '{n} keys');
  assert.deepEqual([1, 2].map((n) => count({}, 'en', n)), ['1 key', '2 keys']);
  assert.deepEqual([1, 2].map((n) => count({ '{n} keys': '{n} 个关键帧' }, 'zh-CN', n)), ['1 个关键帧', '2 个关键帧']);
  const polish = { '{n} keys': { one: '{n} klucz', few: '{n} klucze', other: '{n} kluczy' } };
  assert.deepEqual([1, 3, 5].map((n) => count(polish, 'pl', n)), ['1 klucz', '3 klucze', '5 kluczy']);
});

// The same cases as apps/dioramad/src/language.rs.
test('languages are matched', () => {
  const cases = JSON.parse(readFileSync(new URL('../../locales/tests/matching.json', import.meta.url)));
  for (const [wanted, known, match] of cases) assert.equal(matchLanguage(wanted, known), match, `${wanted} of ${known}`);
});

test('code in texts', () => {
  assert.deepEqual(parts('Use `a` or `b`.'), [
    { code: false, text: 'Use ' },
    { code: true, text: 'a' },
    { code: false, text: ' or ' },
    { code: true, text: 'b' },
    { code: false, text: '.' },
  ]);
});

test('template.json lists every text (npm run strings)', () => {
  const now = readFileSync(new URL('../../locales/template.json', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  assert.ok(now === template(strings()), 'locales/template.json is out of date: run npm run strings');
});

test('catalogs fit the texts', () => {
  for (const [language, catalog] of catalogs()) assert.deepEqual(problems(catalog, strings()), [], language);
});

test('mistakes in catalogs are found', () => {
  const all = ['Added {name}', 'Save', '{n} keys'];
  const wrong = { $language: 'x', 'Added {name}': 'hinzugefügt', Gone: 'weg', Save: 3, '{n} keys': { one: 'ein Key', other: '{n} Keys' } };
  assert.equal(problems(wrong, all).length, 3);
  assert.equal(problems({ '{n} keys': { one: '{n}' } }, all).length, 2, 'no name, no other form');
});
