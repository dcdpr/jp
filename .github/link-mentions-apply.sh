#!/usr/bin/env bash
#
# Link mentions in a GitHub issue or pull request description.
#
#   gh api repos/dcdpr/jp/pulls/1290 | jq -j '.body // ""' |
#     bash .github/link-mentions-apply.sh repos/dcdpr/jp/pulls/1290
#
# Reads the previously fetched description for ENDPOINT from stdin and passes it
# through `link-mentions.sh`. If `link-mentions.sh` changes the text, this
# script writes the updated description back to ENDPOINT
# (`repos/OWNER/REPO/issues/N` or `repos/OWNER/REPO/pulls/N`) via `gh api`
# (requires `GH_TOKEN`).
#
# GitHub's API has no conditional PATCH for issue and pull request bodies, so
# this script re-fetches the description before writing. If it differs from
# stdin, someone edited it in the meantime and the script skips the write to
# avoid overwriting their edit; a later run of
# `.github/workflows/link-mentions.yml` links the new text.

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

gh api "$endpoint" | jq -j '.body // ""' > "$dir/current.md"
if ! cmp -s "$dir/before.md" "$dir/current.md"; then
  echo "$endpoint: description changed since fetch; skipping update."
  exit 0
fi

jq -Rs '{body: .}' < "$dir/after.md" | gh api --method PATCH "$endpoint" --input - > /dev/null
echo "$endpoint: linked."
