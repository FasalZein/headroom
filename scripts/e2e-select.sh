#!/usr/bin/env bash
# Prints the end-to-end scripts a selection names, one path per line; exits 1 when it names none.
# Used by .github/workflows/e2e.yml and scripts/ci-e2e.sh (pure file matching: safe anywhere).
#
#   scripts/e2e-select.sh '<spec>'
#
# <spec>: entries separated by commas or spaces. Each entry is a glob in scripts/ with brace
# expansion ('e2e-*', 'e2e-{popup,feed}-macos.sh') or a short name ('popup' means
# e2e-popup-macos.sh, and e2e-popup-linux.sh when that exists; 'tray-linux' means e2e-tray-linux.sh). An entry that matches nothing is an
# error: a typo must not turn into a green run with zero scripts (run 47637985662).
set -euo pipefail
[[ $# -eq 1 ]] || { echo "usage: scripts/e2e-select.sh '<spec>'" >&2; exit 2; }
cd "$(dirname "$0")"
# Commas inside braces belong to the brace; other commas and spaces separate entries.
entries=() cur="" depth=0
spec=$1
for ((i = 0; i < ${#spec}; i++)); do
  c=${spec:i:1}
  case $c in
    "{") depth=$((depth + 1)); cur+=$c ;;
    "}") depth=$((depth - 1)); cur+=$c ;;
    ,|" ") if [ $depth -gt 0 ] && [ "$c" = , ]; then cur+=$c; else [ -n "$cur" ] && entries+=("$cur"); cur=""; fi ;;
    *) cur+=$c ;;
  esac
done
[ -n "$cur" ] && entries+=("$cur")
[ ${#entries[@]} -gt 0 ] || { echo "e2e-select: empty selection" >&2; exit 1; }
shopt -s nullglob
found=() bad=()
for e in "${entries[@]}"; do
  [[ $e =~ ^[A-Za-z0-9_.*?{},-]+$ ]] || { echo "e2e-select: bad entry '$e'" >&2; exit 2; }
  matches=()
  # Brace expansion, then globbing; the entry holds only the characters checked above.
  for p in $(eval "echo $e"); do [ -f "$p" ] && matches+=("$p"); done
  if [ ${#matches[@]} -eq 0 ]; then
    for p in "e2e-$e-macos.sh" "e2e-$e-linux.sh" "e2e-$e.sh"; do [ -f "$p" ] && matches+=("$p"); done
  fi
  keep=()
  for m in ${matches[@]+"${matches[@]}"}; do
    case $m in e2e-env.sh | e2e-select.sh) ;; e2e-*.sh) keep+=("$m") ;; esac
  done
  [ ${#keep[@]} -gt 0 ] || bad+=("$e")
  found+=(${keep[@]+"${keep[@]}"})
done
[ ${#bad[@]} -eq 0 ] || { echo "e2e-select: no e2e script matches: ${bad[*]}" >&2; exit 1; }
printf 'scripts/%s\n' "${found[@]}" | awk '!seen[$0]++'
