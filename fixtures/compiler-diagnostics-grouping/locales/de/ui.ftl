### German translations

# Markenbegriff
-brand = Polyglot

# Anmelde-Schaltfläche mit Attribut
login-button = Anmelden
    .tooltip = Bei { -brand } anmelden

# Artikelanzahl mit exakter Null
cart-items = { $count ->
    [0] Ihr Warenkorb ist leer
    [one] { $count } Artikel im Warenkorb
   *[other] { $count } Artikel im Warenkorb
}

# Gesamtbetrag
order-total = Gesamt: { NUMBER($amount, style: "currency", currency: "EUR") }

promo-banner = Heute 20 % sparen

checkout-gift-wrap = Kostenlose Geschenkverpackung beilegen.

user-name = Benutzername
user_name = Kontoname
