#!/bin/bash
# gen.sh check|update: node.def -> src/node_*.rs (the Makefile GEN list).
#   update: regenerate into a temp dir, copy only the files whose content differs (keeps mtimes, so cargo does not rebuild)
#   check : same generation, never touches src/; exit 1 listing files that differ from the committed ones
set -eu
mode=${1:?usage: gen.sh check|update}
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT
ruby saruby_gen.rb --input=node.def --output-dir="$tmp" > /dev/null
bad=0
for f in "$tmp"/*.rs; do
  b=$(basename "$f")
  if ! cmp -s "$f" "src/$b"; then
    if [ "$mode" = update ]; then
      cp "$f" "src/$b"
    else
      echo "gen-check: src/$b differs from the generated output"
      bad=1
    fi
  fi
done
if [ "$bad" = 1 ]; then
  echo "gen-check: a generated file was edited by hand, or node.def / saruby_gen.rb / lib/astrustgen.rb changed without regenerating (run make)"
  exit 1
fi
