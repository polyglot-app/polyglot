### Compiler Warnings Fixture (English)
### Exercises W001–W014 across Android XML, i18next and Rust keys targets.

# W001: Standalone term definition inlined for non-Fluent targets
-brand = Polyglot Studio
    .short = Polyglot

# W002: Unresolved term reference
broken_term_ref = Welcome to {-nonexistent-brand}!

# W003: Parameterized term reference
parameterized_term = Powered by {-brand(case: "nominative")}.

# W004: Unresolved message reference
broken_msg_ref = See {missing_section} for details.

# W005: Cyclic message references (includes related definition span)
cycle_alpha = Alpha -> {cycle_beta}
cycle_beta = Beta -> {cycle_alpha}

# W006: Message with attribute flattened for non-Fluent targets
save_button = Save
    .tooltip = Save changes to disk

# W007: Non-plural selector
pronoun_greeting = {$gender ->
    [female] She updated the file.
    [male] He updated the file.
   *[other] They updated the file.
}

# W008: Exact numeric variant key
cart_items = {$count ->
    [0] Your cart is empty.
    [one] You have 1 item.
   *[other] You have {$count} items.
}

# W009: Nested select expression
nested_summary = {$count ->
    [one] {$role ->
        [admin] 1 admin item
       *[other] 1 item
    }
   *[other] {$count} items
}

# W010: Function call with formatting options
price_tag = Total: {NUMBER($amount, style: "currency", currency: "USD")}

# W011: Explicit Unicode BiDi isolation marks
bidi_label = User: ⁨{$username}⁩

# W014: Colliding normalized Rust identifiers (includes related span)
user-name = Display Name
user_name = Account Handle

# W013: Missing in Spanish locale (includes related span pointing here)
only_in_english = This message has not been translated into Spanish yet.
