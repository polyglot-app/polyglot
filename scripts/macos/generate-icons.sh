#!/usr/bin/env bash
# Builds the macOS app icon set (icons/macos/AppIcon.xcassets and icons/macos/Polyglot.icns)
# from the main 1024x1024 icon in icons/ (icon.png or logo.png).
set -euo pipefail

if ! command -v sips >/dev/null 2>&1; then
    echo "sips tool not found" >&2
    exit 1
fi

if ! command -v iconutil >/dev/null 2>&1; then
    echo "iconutil tool not found" >&2
    exit 1
fi

root="$(cd "$(dirname "$0")/../.." && pwd)"
icons_dir="$root/icons"

if [[ -n "${SRC_ICON:-}" ]]; then
    src="$SRC_ICON"
elif [[ -f "$icons_dir/icon.png" ]]; then
    src="$icons_dir/icon.png"
elif [[ -f "$icons_dir/logo.png" ]]; then
    src="$icons_dir/logo.png"
else
    echo "missing $icons_dir/icon.png or $icons_dir/logo.png" >&2
    exit 1
fi

if [[ ! -f "$src" ]]; then
    echo "missing $src" >&2
    exit 1
fi

width="$(sips -g pixelWidth "$src" | awk '/pixelWidth/{print $2}')"
height="$(sips -g pixelHeight "$src" | awk '/pixelHeight/{print $2}')"
if [[ "$width" != "1024" || "$height" != "1024" ]]; then
    echo "$(basename "$src") must be 1024x1024, got ${width}x${height}" >&2
    exit 1
fi

catalog_info='{
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}'

# points scale pixels idiom filename
images=()

resize() {
    local pixels="$1" dest="$2"
    sips -s format png -Z "$pixels" "$src" --out "$dest" >/dev/null
}

add() {
    local points="$1" scale="$2" pixels="$3" idiom="$4" filename="$5"
    resize "$pixels" "$set/$filename"
    images+=("$(printf '    {\n      "filename" : "%s",\n      "idiom" : "%s",\n      "scale" : "%sx",\n      "size" : "%sx%s"\n    }' \
        "$filename" "$idiom" "$scale" "$points" "$points")")
}

write_set() {
    local catalog="$1"
    set="$catalog/AppIcon.appiconset"
    rm -rf "$catalog"
    mkdir -p "$set"
    printf '%s\n' "$catalog_info" > "$catalog/Contents.json"
    images=()
}

finish_set() {
    local joined="" entry
    for entry in "${images[@]}"; do
        if [[ -n "$joined" ]]; then
            joined+=$',\n'
        fi
        joined+="$entry"
    done
    cat > "$set/Contents.json" <<EOF
{
  "images" : [
$joined
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
EOF
}

mac_dir="$icons_dir/macos"
mac="$mac_dir/AppIcon.xcassets"
write_set "$mac"
add 16 1 16 mac icon_16x16.png
add 16 2 32 mac icon_16x16@2x.png
add 32 1 32 mac icon_32x32.png
add 32 2 64 mac icon_32x32@2x.png
add 128 1 128 mac icon_128x128.png
add 128 2 256 mac icon_128x128@2x.png
add 256 1 256 mac icon_256x256.png
add 256 2 512 mac icon_256x256@2x.png
add 512 1 512 mac icon_512x512.png
add 512 2 1024 mac icon_512x512@2x.png
finish_set

iconset_tmp="$(mktemp -d -t polyglot-iconset)"
iconset_dir="$iconset_tmp/Polyglot.iconset"
mkdir -p "$iconset_dir"
cp "$mac/AppIcon.appiconset/"*.png "$iconset_dir/"
iconutil -c icns "$iconset_dir" -o "$mac_dir/Polyglot.icns"
rm -rf "$iconset_tmp"

echo "Wrote $mac"
echo "Wrote $mac_dir/Polyglot.icns"
