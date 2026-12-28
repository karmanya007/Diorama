# Translating Diorama

One JSON file per language, named by its tag: `zh-CN.json`, `de.json`, `pt-BR.json`. Each English text is a key; its value is the translation:

```json
{
  "$language": "Deutsch",
  "Rescan": "Neu suchen",
  "Added {title}": "{title} hinzugefügt"
}
```

`$language` is the language's own name, as the settings list it. A text that is missing or `""` stays English, so a file can be finished later.

## A new language

In `apps/diorama-ui`, with Node.js installed (no `npm install` needed):

```
npm run strings -- zh-CN
```

This makes `locales/zh-CN.json` with every text and an empty translation. Fill it in and open a pull request. Without Node.js, copy `template.json` to `zh-CN.json` instead. No code has to change: the window and the tray menu find the file by themselves.

The same command adds new texts to a file that is there already. `npm run strings` alone says how many are missing, and names mistakes; `npm test` checks the same in the pull request.

## Texts

- Keep what is in braces as it is (`{title}`, `{n}`), wherever it belongs in the sentence.
- Keep what is between backticks: it is code.
- What follows `|` says which meaning is meant and is not shown: `"Copy|a layer"` is the button that duplicates a layer. Leave it out of the translation.
- Counted texts (`"{n} keys"`) may have one translation, or one for each form of the language, named as in [Unicode's plural rules](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html): `{ "one": "{n} klucz", "few": "{n} klucze", "other": "{n} kluczy" }`. `other` is always needed.
- Do not translate names: Diorama, Wallpaper Engine, Workshop, dioramad.

To see it: `npm install` and `npx tauri dev` in `apps/diorama-ui` (see [CONTRIBUTING.md](../../../CONTRIBUTING.md) for the rest), then Settings → Language.

Error messages from the wallpaper service, the command line, and the wallpapers' own settings are not translated.
