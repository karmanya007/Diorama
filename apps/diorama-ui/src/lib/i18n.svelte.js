// The interface's language: what the user chose (dioramad keeps it, for the
// tray menu too), else the system's.
import { matchLanguage, translate, translateCount } from './i18n.js';

export { msg } from './i18n.js';

const files = import.meta.glob('../../locales/*.json', { eager: true, import: 'default' });
const catalogs = Object.fromEntries(
  Object.entries(files)
    .map(([path, catalog]) => [path.split('/').pop().replace(/\.json$/, ''), catalog])
    .filter(([language]) => language !== 'template'),
);

/** The languages there are: `[tag, its own name]`. */
export const LANGUAGES = [['en', 'English'], ...Object.entries(catalogs).map(([tag, c]) => [tag, c.$language || tag])];

const KEY = 'language';
const remembered = () => {
  try {
    return localStorage.getItem(KEY);
  } catch {
    return null;
  }
};
const pick = (chosen) => matchLanguage(chosen, Object.keys(catalogs)) ?? navigator.languages?.map((l) => matchLanguage(l, Object.keys(catalogs))).find(Boolean) ?? 'en';

// What was chosen last, until dioramad has answered.
let language = $state(pick(remembered()));
document.documentElement.lang = language;

/** `chosen`: a tag, or null for the system's language. */
export function useLanguage(chosen) {
  const next = pick(chosen);
  try {
    if (chosen) localStorage.setItem(KEY, chosen);
    else localStorage.removeItem(KEY);
  } catch {
    // Remembered by dioramad only.
  }
  if (next === language) return;
  language = next;
  document.documentElement.lang = next;
}

export const tr = (text, values) => translate(catalogs[language], text, values);
export const trn = (n, one, many, values) => translateCount(catalogs[language], language, n, one, many, values);
