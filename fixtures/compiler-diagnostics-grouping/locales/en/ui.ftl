### Compiler Diagnostics Grouping Fixture (English Source)

# Standalone term (triggers W001 across all 5 locales per non-Fluent target)
-brand = Polyglot

# Message with attribute (triggers W006 flattened attribute across all 5 locales per target)
login-button = Sign in
    .tooltip = Sign in to { -brand }

# Exact numeric selector (triggers W008 across all 5 locales on android and i18next)
cart-items = { $count ->
    [0] Your cart is empty
    [one] { $count } item in your cart
   *[other] { $count } items in your cart
}

# Lossy function call (triggers W010 across all 5 locales per target)
order-total = Total: { NUMBER($amount, style: "currency", currency: "USD") }

# Single unresolved term typo in English only (triggers W002 once — deduplicated across all targets)
promo-banner = Save 20% with { -missing-promo-term }

# Missing in 4 target locales (fr, de, es, ja -> grouped W013 with "4 locales" badge)
checkout-coupon-hint = Enter a coupon code before paying.

# Missing in 2 target locales (de, ja -> grouped W013 with inline "de, ja" badge)
checkout-express-shipping = Arrives tomorrow if ordered before noon.

# Missing in 1 target locale (ja only -> standalone non-grouped W013 row)
checkout-gift-wrap = Include complimentary gift wrap.

# Colliding Rust identifiers (triggers W014 across locales on rust-keys target)
user-name = User name
user_name = Account handle
