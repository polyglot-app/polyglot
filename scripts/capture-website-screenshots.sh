#!/usr/bin/env bash
set -euo pipefail

# Automates capturing real website screenshots directly from the polyglot-gui desktop app.
# Run this script in a logged-in desktop session (macOS or Linux X11).
#
# Usage:
#   ./scripts/capture-website-screenshots.sh [options]
#
# Options:
#   --theme <both|dark|light>  Appearance mode(s) to capture (default: both)
#   --palette <slug>           Color palette slug (default: polyglot)
#   --out-dir <path>           Output directory (default: website/public/screenshots)
#   --scene <name>             Capture only one scene: overview|summary|editor|config|ai|themes
#   -h, --help                 Show this help message

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
THEME="both"
PALETTE="polyglot"
OUT_DIR="${ROOT_DIR}/website/public/screenshots"
ONLY_SCENE=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --theme)
      THEME="${2:-}"
      shift 2
      ;;
    --palette)
      PALETTE="${2:-}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    --scene)
      ONLY_SCENE="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '3,15p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

OS="$(uname -s)"
mkdir -p "$OUT_DIR"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/polyglot-screenshots.XXXXXX")"
CURRENT_PID=""
cleanup() {
  if [[ -n "$CURRENT_PID" ]] && kill -0 "$CURRENT_PID" 2>/dev/null; then
    kill "$CURRENT_PID" 2>/dev/null || true
    wait "$CURRENT_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

# 1. Build polyglot-gui (debug build — screenshot mode is compiled only with debug_assertions)
echo "==> Building polyglot-gui (debug)..."
(cd "$ROOT_DIR" && cargo build --locked -p polyglot-gui)
BIN="${ROOT_DIR}/target/debug/polyglot-gui"

if [[ ! -x "$BIN" ]]; then
  echo "Error: expected binary at ${BIN}" >&2
  exit 1
fi

# 2. Prepare platform window-lookup helper
FIND_WIN_BIN=""
if [[ "$OS" == "Darwin" ]]; then
  if ! command -v screencapture >/dev/null 2>&1; then
    echo "Error: macOS screencapture utility not found." >&2
    exit 1
  fi
  if ! command -v swiftc >/dev/null 2>&1; then
    echo "Error: swiftc is required on macOS to look up the polyglot-gui CGWindowID." >&2
    exit 1
  fi
  FIND_WIN_SRC="${TMP_DIR}/find_window.swift"
  FIND_WIN_BIN="${TMP_DIR}/find_window"
  cat >"$FIND_WIN_SRC" <<'SWIFT'
import AppKit
import CoreGraphics
import Foundation

guard CommandLine.arguments.count >= 2, let targetPid = Int32(CommandLine.arguments[1]) else {
    exit(2)
}
let debugMode = CommandLine.arguments.contains("--debug")

if let app = NSRunningApplication(processIdentifier: targetPid) {
    _ = app.activate(options: [.activateAllWindows])
}

func findWindow(options: CGWindowListOption, requireLayerZero: Bool) -> Int64? {
    guard let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else {
        return nil
    }
    var bestId: Int64?
    var bestArea: Double = -1.0

    for info in list {
        guard
            let pid = (info[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
            pid == targetPid,
            let winId = (info[kCGWindowNumber as String] as? NSNumber)?.int64Value,
            let layer = (info[kCGWindowLayer as String] as? NSNumber)?.int32Value,
            let boundsDict = info[kCGWindowBounds as String] as? NSDictionary,
            let rect = CGRect(dictionaryRepresentation: boundsDict)
        else {
            continue
        }
        if debugMode {
            let name = info[kCGWindowName as String] as? String ?? ""
            let onscreen = (info[kCGWindowIsOnscreen as String] as? NSNumber)?.boolValue ?? false
            fputs("  win=\(winId) layer=\(layer) onscreen=\(onscreen) bounds=\(Int(rect.width))x\(Int(rect.height)) name=\"\(name)\"\n", stderr)
        }
        if requireLayerZero && layer != 0 {
            continue
        }
        if rect.width < 300.0 || rect.height < 200.0 {
            continue
        }
        let area = Double(rect.width * rect.height)
        if area > bestArea {
            bestArea = area
            bestId = winId
        }
    }
    return bestId
}

if debugMode {
    fputs("Debug window scan for pid=\(targetPid):\n", stderr)
    _ = findWindow(options: [.optionAll], requireLayerZero: false)
    exit(0)
}

let searchPasses: [(CGWindowListOption, Bool)] = [
    ([.optionOnScreenOnly, .excludeDesktopElements], true),
    ([.optionAll, .excludeDesktopElements], true),
    ([.optionAll], false),
]

for (opts, layerZero) in searchPasses {
    if let winId = findWindow(options: opts, requireLayerZero: layerZero) {
        print(winId)
        exit(0)
    }
}
exit(1)
SWIFT
  swiftc -O -framework AppKit -framework CoreGraphics "$FIND_WIN_SRC" -o "$FIND_WIN_BIN"
elif [[ "$OS" == "Linux" ]]; then
  if ! command -v xdotool >/dev/null 2>&1 || ! command -v import >/dev/null 2>&1; then
    echo "Error: Linux capture requires 'xdotool' and ImageMagick 'import' in an X11 session." >&2
    exit 1
  fi
else
  echo "Error: unsupported OS '${OS}'. Run this script on macOS or Linux." >&2
  exit 1
fi

# 3. Create deterministic demo workspace (Acme -> ShopApp + Website)
DEMO_DIR="${TMP_DIR}/demo"
SHOP_DIR="${DEMO_DIR}/ShopApp"
SITE_DIR="${DEMO_DIR}/Website"

mkdir -p "${SHOP_DIR}/locales/en-US" "${SHOP_DIR}/locales/es" "${SHOP_DIR}/locales/fr" "${SHOP_DIR}/locales/de" "${SITE_DIR}/locales/en"

cat >"${DEMO_DIR}/polyglot.toml" <<'TOML'
version = 1

[workspace]
name = "Acme"
members = [
    "ShopApp",
    "Website",
]
TOML

cat >"${SHOP_DIR}/polyglot.toml" <<'TOML'
[project]
name = "ShopApp"
source_format = "icu_v2"
source_locale = "en-US"
locales = ["en-US", "es", "fr", "de"]
source_dir = "locales"
strict = false

[[targets]]
id = "apple"
format = "apple_xcstrings"
output = "build/apple/Localizable.xcstrings"

[[targets]]
id = "android"
format = "android_xml"
output = "build/android/res"
plural_style = "icu"

[[targets]]
id = "web"
format = "next_intl"
output = "build/next_intl"

[[targets]]
id = "i18next"
format = "i18next"
output = "build/i18next"

[[targets]]
id = "xliff"
format = "xliff_v2"
output = "build/xliff"

[[targets]]
id = "gettext"
format = "gettext_po"
output = "build/gettext"
TOML

cat >"${SHOP_DIR}/locales/en-US/checkout.mf2" <<'MF2'
### Checkout & Cart Strings (ICU MF2)

# Page heading shown above the cart summary
cart.title = Your bag

# Personalized checkout greeting
cart.greeting = Ready to check out, {$customer}?

# Item count with exact zero and plural forms
cart.items =
    .input {$count :number}
    .match $count
    0   {{Your bag is empty}}
    one {{{$count :number} item in your bag}}
    *   {{{$count :number} items in your bag}}

# Promotional banner with inline markup
cart.promo = Free shipping on orders over {#strong}{$limit}{/strong}

# Hint shown when an order qualifies for express delivery
cart.express_hint = Arrives tomorrow if ordered before {$cutoff}.
MF2

cat >"${SHOP_DIR}/locales/en-US/common.mf2" <<'MF2'
### Common UI Labels

nav.home = Home
nav.orders = Orders
nav.settings = Settings
action.save = Save changes
action.cancel = Cancel
MF2

cat >"${SHOP_DIR}/locales/es/checkout.mf2" <<'MF2'
### Cadenas de pago y carrito (ICU MF2)

cart.title = Tu bolsa
cart.greeting = ¿Listo para pagar, {$customer}?

cart.items =
    .input {$count :number}
    .match $count
    0   {{Tu bolsa está vacía}}
    one {{{$count :number} artículo en tu bolsa}}
    *   {{{$count :number} artículos en tu bolsa}}

cart.promo = Envío gratis en pedidos mayores a {#strong}{$limit}{/strong}
cart.legacy_coupon = Aplicar código promocional
MF2

cat >"${SHOP_DIR}/locales/es/common.mf2" <<'MF2'
### Etiquetas comunes

nav.home = Inicio
nav.orders = Pedidos
nav.settings = Ajustes
action.save = Guardar cambios
action.cancel = Cancelar
MF2

cat >"${SHOP_DIR}/locales/fr/checkout.mf2" <<'MF2'
### Chaînes de paiement et panier (ICU MF2)

cart.title = Votre panier
cart.greeting = Prêt à commander, {$customer} ?

cart.items =
    .input {$count :number}
    .match $count
    0   {{Votre panier est vide}}
    one {{{$count :number} article dans votre panier}}
    *   {{{$count :number} articles dans votre panier}}

cart.promo = Livraison gratuite dès {#strong}{$limit}{/strong} d'achat
cart.express_hint = Livré demain pour toute commande avant {$cutoff}.
MF2

cat >"${SHOP_DIR}/locales/fr/common.mf2" <<'MF2'
### Libellés communs

nav.home = Accueil
nav.orders = Commandes
nav.settings = Paramètres
action.save = Enregistrer
action.cancel = Annuler
MF2

cat >"${SHOP_DIR}/locales/de/checkout.mf2" <<'MF2'
### Kasse und Warenkorb (ICU MF2)

cart.title = Dein Warenkorb
cart.greeting = Bereit zur Kasse, {$customer}?

cart.items =
    .input {$count :number}
    .match $count
    0   {{Dein Warenkorb ist leer}}
    one {{{$count :number} Artikel im Warenkorb}}
    *   {{{$count :number} Artikel im Warenkorb}}

cart.promo = Free shipping on orders over {#strong}{$limit}{/strong}
cart.express_hint = Arrives tomorrow if ordered before {$cutoff}.
MF2

cat >"${SHOP_DIR}/locales/de/common.mf2" <<'MF2'
### Allgemeine Beschriftungen

nav.home = Startseite
nav.orders = Bestellungen
nav.settings = Einstellungen
action.save = Save changes
action.cancel = Abbrechen
MF2

cat >"${SITE_DIR}/polyglot.toml" <<'TOML'
[project]
name = "Website"
source_format = "icu_v2"
source_locale = "en"
locales = ["en"]
source_dir = "locales"
strict = false

[[targets]]
id = "web"
format = "next_intl"
output = "build/i18n"
TOML

cat >"${SITE_DIR}/locales/en/site.mf2" <<'MF2'
### Marketing Site Strings

hero.title = Write translations once. Build for every platform.
hero.cta = Download now
MF2

# 4. Capture helper
capture_scene() {
  local scene="$1"
  local filename="$2"
  local mode="$3"
  shift 3
  local projects=("$@")

  local out_png="${OUT_DIR}/${filename}-${mode}.png"
  local ready_file="${TMP_DIR}/ready-${scene}-${mode}"
  rm -f "$ready_file"

  echo "==> Capturing ${filename}-${mode}.png (scene=${scene}, palette=${PALETTE}, theme=${mode})..."
  "$BIN" \
    --screenshot-scene "$scene" \
    --theme "$mode" \
    --palette "$PALETTE" \
    --ready-file "$ready_file" \
    "${projects[@]}" \
    >"${TMP_DIR}/${scene}-${mode}.log" 2>&1 &
  CURRENT_PID=$!

  # Wait up to 25 seconds for the app to finish compiling and painting.
  local waited=0
  while [[ ! -f "$ready_file" ]]; do
    if ! kill -0 "$CURRENT_PID" 2>/dev/null; then
      echo "Error: polyglot-gui exited early while preparing scene '${scene}' (${mode})." >&2
      cat "${TMP_DIR}/${scene}-${mode}.log" >&2 || true
      exit 1
    fi
    if (( waited >= 250 )); then
      echo "Error: timed out waiting for scene '${scene}' (${mode}) to become ready." >&2
      cat "${TMP_DIR}/${scene}-${mode}.log" >&2 || true
      exit 1
    fi
    sleep 0.1
    waited=$((waited + 1))
  done

  # Small extra settle delay for macOS WindowServer / compositor frame flush.
  sleep 0.35

  if [[ "$OS" == "Darwin" ]]; then
    local win_id=""
    for _ in {1..30}; do
      if win_id="$("$FIND_WIN_BIN" "$CURRENT_PID" 2>/dev/null)" && [[ -n "$win_id" ]]; then
        break
      fi
      sleep 0.1
    done
    if [[ -z "$win_id" ]]; then
      echo "Error: could not find an on-screen macOS window for polyglot-gui (pid=${CURRENT_PID})." >&2
      "$FIND_WIN_BIN" "$CURRENT_PID" --debug || true
      echo "--- polyglot-gui log ---" >&2
      cat "${TMP_DIR}/${scene}-${mode}.log" >&2 || true
      exit 1
    fi

    if ! screencapture -x -o -l "$win_id" "$out_png" || [[ ! -s "$out_png" ]]; then
      echo "Error: screencapture failed for window ${win_id}." >&2
      echo "Grant Screen Recording permission to your terminal in:" >&2
      echo "  System Settings -> Privacy & Security -> Screen & System Audio Recording" >&2
      exit 1
    fi
  else
    local win_id=""
    win_id="$(xdotool search --sync --onlyvisible --pid "$CURRENT_PID" 2>/dev/null | head -n 1 || true)"
    if [[ -z "$win_id" ]]; then
      echo "Error: could not find an X11 window for polyglot-gui (pid=${CURRENT_PID})." >&2
      exit 1
    fi
    import -window "$win_id" "$out_png"
  fi

  kill "$CURRENT_PID" 2>/dev/null || true
  wait "$CURRENT_PID" 2>/dev/null || true
  CURRENT_PID=""

  if [[ "$OS" == "Darwin" ]] && command -v sips >/dev/null 2>&1; then
    local dims
    dims="$(sips -g pixelWidth -g pixelHeight "$out_png" 2>/dev/null | awk '/pixelWidth|pixelHeight/{printf "%s ", $2}')"
    echo "    Saved ${out_png} (${dims% }px)"
  else
    echo "    Saved ${out_png}"
  fi
}

should_capture() {
  [[ -z "$ONLY_SCENE" || "$ONLY_SCENE" == "$1" ]]
}

MODES=()
case "$THEME" in
  both)
    MODES=(dark light)
    ;;
  dark|light)
    MODES=("$THEME")
    ;;
  *)
    echo "Error: --theme must be 'both', 'dark', or 'light' (got '${THEME}')." >&2
    exit 2
    ;;
esac

WORKSPACE_CFG="${DEMO_DIR}/polyglot.toml"

for mode in "${MODES[@]}"; do
  if should_capture "overview"; then
    capture_scene "overview" "studio-overview" "$mode" "$WORKSPACE_CFG"
  fi
  if should_capture "summary"; then
    capture_scene "summary" "feature-summary" "$mode" "$WORKSPACE_CFG"
  fi
  if should_capture "editor"; then
    capture_scene "editor" "feature-editor" "$mode" "$WORKSPACE_CFG"
  fi
  if should_capture "config"; then
    capture_scene "config" "feature-config" "$mode" "$WORKSPACE_CFG"
  fi
  if should_capture "ai"; then
    capture_scene "ai" "feature-ai" "$mode" "$WORKSPACE_CFG"
  fi
  if should_capture "themes"; then
    capture_scene "themes" "feature-themes" "$mode" "$WORKSPACE_CFG"
  fi
done

# Remove legacy unsuffixed .png files once both dark and light variants exist for a scene.
for name in studio-overview feature-summary feature-editor feature-config feature-ai feature-themes; do
  if [[ -f "${OUT_DIR}/${name}-dark.png" && -f "${OUT_DIR}/${name}-light.png" && -f "${OUT_DIR}/${name}.png" ]]; then
    rm -f "${OUT_DIR}/${name}.png"
    echo "    Removed legacy ${OUT_DIR}/${name}.png"
  fi
done

echo "==> Done! Captured website screenshots into ${OUT_DIR}."
echo "    Rebuild the website with: cd website && npm run build"
