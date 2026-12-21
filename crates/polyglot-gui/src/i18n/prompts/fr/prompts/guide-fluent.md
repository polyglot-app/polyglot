## Project Fluent (.ftl) Syntax Guide (Polyglot Source Format)
- Messages use `message-id = Value` with indented continuation lines for multiline patterns; `#`, `##`, `###` comments document messages or groups.
- Placeables reference variables as `{ $name }` or call built-in functions like `{ NUMBER($count) }`.
- Attributes attach to a message via `.attr = Value` (indented under the message).
- Terms begin with `-` (e.g. `-brand-name = Polyglot`) and are referenced as `{ -brand-name }`.
- Select expressions handle plurals/variants and MUST mark exactly one default variant with `*`:
  ```ftl
  items-count =
      { $count ->
          [one] You have { $count } item.
         *[other] You have { $count } items.
      }
  ```
- Use CLDR plural categories appropriate for each target language (`zero`, `one`, `two`, `few`, `many`, `other`) and preserve exact message IDs, attributes, term references, and `$variable` names.
