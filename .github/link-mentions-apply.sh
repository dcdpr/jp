#!/usr/bin/env bash
#
# Link the mentions in one issue or pull request description on GitHub.
#
#   gh api repos/dcdpr/jp/pulls/1290 | jq -j '.body // ""' |
#     bash .github/link-mentions-apply.sh repos/dcdpr/jp/pulls/1290
#
# Reads the description, as last fetched from ENDPOINT, from stdin and runs
# `link-mentions.sh` on it. When that changes the text, writes the result back to
# ENDPOINT (`repos/OWNER/REPO/issues/N` or `repos/OWNER/REPO/pulls/N`) with
# `gh api`, which needs `GH_TOKEN`.
#
# GitHub's API has no conditional PATCH for issue and pull request bodies, so the
# description is re-fetched before writing. If it differs from stdin, someone
# edited it in the meantime, and the write is skipped to avoid overwriting their
# edit; a later run of `.github/workflows/link-mentions.yml` links the new text.

set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: link-mentions-apply.sh ENDPOINT < DESCRIPTION" >&2
  exit 2
fi
endpoint=$1

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

cat > "$dir/before.md"
bash "$(dirname "$0")/link-mentions.sh" < "$dir/before.md" > "$dir/after.md"
if cmp -s "$dir/before.md" "$dir/after.md"; then
  echo "$endpoint: nothing to link."
  exit 0
fi

gh api "$endpoint" | jq -j '.body // ""' > "$dir/now.md"
if ! cmp -s "$dir/before.md" "$dir/now.md"; then
  echo "$endpoint: the description changed meanwhile; a later run links it."
  exit 0
fi

jq -Rs '{body: .}' < "$dir/after.md" | gh api --method PATCH "$endpoint" --input - > /dev/null
echo "$endpoint: linked."
