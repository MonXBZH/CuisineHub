#!/bin/sh
# Garde-fou après `trunk build` : la CSP refuse tout script et tout style en ligne (aucun
# 'unsafe-inline'), et
# start.js a besoin des deux préchargements de trunk (module wasm-bindgen et wasm).
#   Usage : crates/web/check-dist.sh [chemin de index.html, défaut dist/index.html]
set -eu
index="${1:-dist/index.html}"
fail() { echo "check-dist: $1 ($index)" >&2; exit 1; }
[ -f "$index" ] || fail "fichier absent"
html=$(tr '\n\r' '  ' < "$index")
count() { printf '%s' "$html" | grep -oiE "$1" | wc -l; }

scripts=$(count '<script')
external=$(count '<script [^>]*src="[^"]+"[^>]*>[[:space:]]*</script>')
[ "$scripts" -ge 1 ] || fail "aucun <script>"
[ "$scripts" -eq "$external" ] || fail "script en ligne ou sans src ($scripts <script>, $external externes vides)"
[ "$(count '<[^>]+[[:space:]]on[a-z]+[[:space:]]*=')" -eq 0 ] || fail "gestionnaire d'événement en ligne (on…=)"
[ "$(count 'javascript:')" -eq 0 ] || fail "URL javascript:"
[ "$(count '<style')" -eq 0 ] || fail "style en ligne (<style>)"
[ "$(count '<[^>]+[[:space:]]style[[:space:]]*=')" -eq 0 ] || fail "attribut style en ligne"
[ "$(count '<link rel="modulepreload" href="/cuisine-web-[0-9a-f]+\.js"')" -eq 1 ] \
  || fail "préchargement du module cuisine-web-<empreinte>.js absent"
[ "$(count '<link rel="preload" href="/cuisine-web-[0-9a-f]+_bg\.wasm"')" -eq 1 ] \
  || fail "préchargement de cuisine-web-<empreinte>_bg.wasm absent"
echo "check-dist: OK ($scripts script externe)"
