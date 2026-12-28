// Translating the interface. The English text is the key: `tr('Rescan')`
// looks it up in the language's catalog (locales/<language>.json) and shows
// the English where there is nothing. See locales/README.md.

/** Leaves `text` as it is, but tells scripts/strings.mjs to list it: for
 * text in constants, translated where it is shown (`tr(label)`). */
export const msg = (text) => text;

/** Fills `{name}`s in. */
export const fill = (text, values = {}) => text.replace(/\{(\w+)\}/g, (whole, name) => (name in values ? String(values[name]) : whole));

/** The English of a key: what follows `|` tells translators which sense it has. */
const english = (text) => text.split('|')[0];

/** `text` in the language of `catalog`. */
export function translate(catalog, text, values) {
  const found = catalog?.[text];
  return fill(typeof found === 'string' && found ? found : english(text), values);
}

/** `one` or `many` by the number `n` (`{n}` in the text). The key is `many`;
 * a catalog has one text for it, or one for each of its language's forms
 * (`{"one": …, "few": …, "other": …}`, as in Intl.PluralRules). */
export function translateCount(catalog, language, n, one, many, values = {}) {
  const found = catalog?.[many];
  const all = { n, ...values };
  if (found && typeof found === 'object') {
    const form = found[new Intl.PluralRules(language).select(n)] ?? found.other;
    if (form) return fill(form, all);
  }
  if (typeof found === 'string' && found) return fill(found, all);
  return fill(n === 1 ? one : many, all);
}

/** Of the languages `known` (`zh-CN`, `pt-BR`, …), the one for `wanted`; null
 * if there is none. English is always known. */
export function matchLanguage(wanted, known) {
  const tag = String(wanted ?? '').replaceAll('_', '-').replace(/[.@].*$/, '').toLowerCase();
  if (!tag) return null;
  const all = ['en', ...known];
  const exact = all.find((k) => k.toLowerCase() === tag);
  if (exact) return exact;
  const [base, ...rest] = tag.split('-');
  if (base === 'zh') {
    // By script: Hong Kong, Macau and Taiwan write traditional characters.
    const traditional = rest.includes('hant') || (!rest.includes('hans') && ['tw', 'hk', 'mo'].some((r) => rest.includes(r)));
    const same = traditional ? ['zh-tw', 'zh-hant', 'zh-hk'] : ['zh-cn', 'zh-hans', 'zh'];
    return all.find((k) => same.includes(k.toLowerCase())) ?? null;
  }
  return all.find((k) => k.toLowerCase() === base) ?? all.find((k) => k.toLowerCase().split('-')[0] === base) ?? null;
}

/** Text with `code` between backticks, in parts: `{ code, text }`. */
export const parts = (text) => text.split('`').map((part, i) => ({ code: i % 2 === 1, text: part })).filter((p) => p.text);
