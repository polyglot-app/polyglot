## ICU MessageFormat 2 (.mf2) Syntax Guide (Polyglot Source Format)
- Each entry has the form `message-id = <MF2 message>` (multiline values are indented on continuation lines; `#`, `##`, `###` comments describe keys or sections).
- Simple messages contain text and expressions such as `{$name}` or `{$count :number}`:
  `greeting = Hello, {$name}!`
- Complex messages use declarations (`.input`, `.local`) and/or `.match` selectors, with every variant body wrapped in double braces `{{...}}`:
  ```mf2
  items-count =
      .input {$count :number}
      .match $count
      one {{You have {$count} item.}}
      *   {{You have {$count} items.}}
  ```
- Every `.match` MUST include a `*` default fallback variant.
- Use CLDR plural categories appropriate for each target language (e.g., `one`/`other` for English/German/Spanish; `one`/`few`/`many`/`other` for Polish/Russian/Ukrainian; `zero`/`one`/`two`/`few`/`many`/`other` for Arabic; `*` only for Japanese/Chinese/Korean).
- Escape literal `{`, `}`, and `|` inside quoted/text spans as `\{`, `\}`, `\|`.
- Preserve inline markup tags (`{#b}...{/b}`, `{#link}...{/link}`) and exact variable names (`{$var}`).
