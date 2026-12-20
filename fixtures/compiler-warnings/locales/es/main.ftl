### Compiler Warnings Fixture (Spanish)

-brand = Polyglot Studio
    .short = Polyglot

broken_term_ref = Bienvenido a {-nonexistent-brand}!
parameterized_term = Impulsado por {-brand(case: "nominative")}.
broken_msg_ref = Consulta {missing_section} para más detalles.
cycle_alpha = Alfa -> {cycle_beta}
cycle_beta = Beta -> {cycle_alpha}

save_button = Guardar
    .tooltip = Guardar cambios en disco

pronoun_greeting = {$gender ->
    [female] Ella actualizó el archivo.
    [male] Él actualizó el archivo.
   *[other] Actualizaron el archivo.
}

cart_items = {$count ->
    [0] Tu carrito está vacío.
    [one] Tienes 1 artículo.
   *[other] Tienes {$count} artículos.
}

nested_summary = {$count ->
    [one] 1 artículo
   *[other] {$count} artículos
}

price_tag = Total: {NUMBER($amount, style: "currency", currency: "USD")}
bidi_label = Usuario: ⁨{$username}⁩
user-name = Nombre visible
user_name = Nombre de cuenta
