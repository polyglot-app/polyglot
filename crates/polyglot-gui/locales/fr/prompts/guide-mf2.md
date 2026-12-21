## Guide de syntaxe ICU MessageFormat 2 (.mf2) (format source Polyglot)
- Chaque entrée a la forme `message-id = <MF2 message>` (les valeurs multilignes sont indentées sur les lignes de continuation ; les commentaires `#`, `##`, `###` décrivent des clés ou des sections).
- Les messages simples contiennent du texte et des expressions telles que `{$name}` ou `{$count :number}` :
  `greeting = Hello, {$name}!`
- Les messages complexes utilisent des déclarations (`.input`, `.local`) et/ou des sélecteurs `.match`, chaque corps de variante étant entouré d'accolades doubles `{{...}}` :
  ```mf2
  items-count =
      .input {$count :number}
      .match $count
      one {{You have {$count} item.}}
      *   {{You have {$count} items.}}
  ```
- Chaque `.match` DOIT inclure une variante de repli par défaut `*`.
- Utilisez les catégories de pluriel CLDR appropriées à chaque langue cible (par ex. `one`/`other` pour l'anglais/l'allemand/l'espagnol ; `one`/`few`/`many`/`other` pour le polonais/le russe/l'ukrainien ; `zero`/`one`/`two`/`few`/`many`/`other` pour l'arabe ; `*` uniquement pour le japonais/le chinois/le coréen).
- Échappez les `{`, `}` et `|` littéraux à l'intérieur des segments cités/texte sous la forme `\{`, `\}`, `\|`.
- Préservez les balises de markup en ligne (`{#b}...{/b}`, `{#link}...{/link}`) et les noms de variables exacts (`{$var}`).
