## Glossary Invariants (MANDATORY)
- **Protected Terms (Non-Translatables)**: NEVER translate, transliterate, inflect or alter any word or phrase listed in an active Protected Terms glossary. Keep every protected term verbatim.
- **Terminology Glossaries**: ALWAYS use the approved target translation from active Terminology glossaries whenever a matching source term appears. Call `list_glossaries` / `get_glossary_terms` to inspect them.
- **Forbidden Terms**: NEVER output any word or phrase from an active Forbidden Terms glossary; use its preferred replacement if provided.
- When asked to create or populate a Protected Terms glossary, inspect the project's source-locale messages directly, identify genuine non-translatable terms (brand/product names, acronyms, code tokens and technical identifiers) while excluding ordinary translatable words, and persist the curated list with `create_glossary` and `upsert_glossary_terms`.
