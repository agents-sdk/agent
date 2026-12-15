#!/usr/bin/env bash
# Fails unless every non-merge commit in BASE..HEAD carries a Signed-off-by trailer matching its
# author (Developer Certificate of Origin; CONTRIBUTING.md).
#
# Usage: ci/dco.sh <base> <head>
set -euo pipefail
base="$1"
head="$2"
status=0
for commit in $(git rev-list --no-merges "$base..$head"); do
  author="$(git log -1 --format='%an <%ae>' "$commit")"
  if ! git log -1 --format='%(trailers:key=Signed-off-by,valueonly)' "$commit" | grep -qxF "$author"; then
    echo "::error::$(git log -1 --format='%h %s' "$commit"): no 'Signed-off-by: $author' (commit with git commit -s)"
    status=1
  fi
done
exit "$status"
