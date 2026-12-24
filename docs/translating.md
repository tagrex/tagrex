# Translating TagRex

The interface strings are in `app/ui/js/i18n`. There is one JSON file for each
language, for example `de.json`. English (`en.json`) is the source: all other
files have the same keys. If a key is missing in a language, the interface shows
the English text.

## Where to translate

Use [Hosted Weblate](https://hosted.weblate.org/projects/tagrex/). You translate
in the browser and need no Git. Weblate sends the changes to this repository as a
pull request. The changes come into TagRex after a maintainer merges it.

You can also change the JSON file yourself and send a pull request.

The English texts are part of the code, so you cannot change them in Weblate. To
propose a different English text, open an
[issue](https://github.com/tagrex/tagrex/issues).

The sections below are for both ways. Weblate takes care of the layout of the
file.

## New languages

Start a new language in Weblate. You do not have to translate all texts at once.
The test looks only at the texts that you translated.

The language comes into the list in **Settings** when all texts are translated.
Then a maintainer adds its code to `LANGUAGES` and `LANG_MODES` in
`app/ui/js/prefs.js`, its name to the list `set-lang` in `app/ui/index.html`, and
the key `settings.language.<code>` to all catalogues. From that time the test asks
for all texts.

## What to change

Change only the text on the right side of a key:

```json
"dedup.criterion.size": "File size"
```

A text that depends on a number has one form for each plural category of the
language. Keep the names of the categories:

```json
"unit.track": {
  "one": "{n} track",
  "other": "{n} tracks"
}
```

- German uses `one` and `other`.
- Spanish, French and Italian use `one`, `many` and `other`. Their `many` is for
  round millions, where a noun has a preposition: `{n} de pistas`,
  `{n} d'images`, `{n} di file`.
- Russian and Ukrainian use `one`, `few` and `many`. Their `one` is also for 21,
  31 and so on, so keep `{n}` in it.

## What to keep

- Placeholders in braces, for example `{files}` and `{n}`. You can move them in
  the sentence.
- Mask tokens and functions, for example `%artist%`, `%track:2%` and `$upper(`.
- Markup, for example `<b>`, `<code>` and `<br>`.
- The mode names TAGGER, RENAMER, GENERATOR, DEDUPLICATOR and EXPORTER. They stay
  in English in all languages.
- The layout of the file: an indent of 2 spaces and a line end after the last
  brace.

A test finds a text that breaks these rules. It needs only Node.js:

```bash
node --test tests/unit/catalogues.test.js
```

## How to see the result

The interface also runs in a browser, with sample data:

```bash
python3 -m http.server 8000 --directory app/ui
```

Open <http://localhost:8000>. Select the language in **Settings**, **Display**.

## Agreed words

Use the same word for the same thing in all texts. If your community uses a
different word, propose it in an issue, and we change all texts together.

| English | German | Spanish | French | Italian |
| --- | --- | --- | --- | --- |
| mask | Maske | máscara | masque | maschera |
| placeholder | Platzhalter | marcador | variable | segnaposto |
| rule | Regel | regla | règle | regola |
| preview | Vorschau | vista previa | aperçu | anteprima |
| preset | Preset | preajuste | préréglage | preset |
| release | Release | lanzamiento | parution | release |
| folder | Ordner | carpeta | dossier | cartella |
| track | Track | pista | piste | traccia |
| tag | Tag | etiqueta | tag | |
| staged | vorgemerkt | preparado | en attente | |

| English | Russian | Ukrainian |
| --- | --- | --- |
| stage | подготовить | підготувати |
| tag block | блок тегов | блок тегів |
| placeholder | подстановка | підстановка |
| library | библиотека | бібліотека |
| tag | тег | тег |
| mask | маска | маска |
| folder | папка | папка |
| cover | обложка | обкладинка |
| duplicate | дубликат | дублікат |
| release | релиз | реліз |
| rule | правило | правило |
| chain | цепочка | ланцюжок |

- **Form of address:** German uses *du*, Spanish uses *tú*, French uses *vous*.
- **French typography:** put a no-break space (U+00A0) before `:`, `;`, `?` and
  `!`, and inside « ».

## State of the translations

The German, Spanish and French texts are drafts by the maintainers, not by
native speakers. A review is welcome
([#430](https://github.com/tagrex/tagrex/issues/430)). The Italian translation is
a contribution of [@giallorosso84](https://github.com/giallorosso84)
([#279](https://github.com/tagrex/tagrex/issues/279)). The maintainers
translated the Italian texts that came after it.
