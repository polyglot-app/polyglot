### French translations

# Terme de marque
-brand = Polyglot

# Bouton de connexion avec attribut
login-button = Se connecter
    .tooltip = Se connecter à { -brand }

# Nombre d'articles avec zéro exact
cart-items = { $count ->
    [0] Votre panier est vide
    [one] { $count } article dans votre panier
   *[other] { $count } articles dans votre panier
}

# Total de commande
order-total = Total : { NUMBER($amount, style: "currency", currency: "EUR") }

promo-banner = Économisez 20 % aujourd'hui

checkout-express-shipping = Livré demain si commandé avant midi.
checkout-gift-wrap = Inclure un emballage cadeau gratuit.

user-name = Nom d'utilisateur
user_name = Identifiant du compte
