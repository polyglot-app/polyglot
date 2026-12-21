## Guide de syntaxe Project Fluent (.ftl) (format source Polyglot)
- Les messages utilisent `message-id = Value` avec des lignes de continuation indentées pour les motifs multilignes ; les commentaires `#`, `##`, `###` documentent les messages ou les groupes.
- Les placeables référencent les variables sous la forme `{ $name }` ou appellent des fonctions intégrées comme `{ NUMBER($count) }`.
- Les attributs s'attachent à un message via `.attr = Value` (indentés sous le message).
- Les termes commencent par `-` (par ex. `-brand-name = Polyglot`) et sont référencés sous la forme `{ -brand-name }`.
- Les expressions de sélection gèrent les pluriels/variantes et DOIVENT marquer exactement une variante par défaut avec `*` :
  ```ftl
  items-count =
      { $count ->
          [one] You have { $count } item.
         *[other] You have { $count } items.
      }
  ```
- Utilisez les catégories de pluriel CLDR appropriées à chaque langue cible (`zero`, `one`, `two`, `few`, `many`, `other`) et préservez exactement les ID de message, les attributs, les références de termes et les noms de `$variable`.
