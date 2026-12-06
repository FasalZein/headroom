#!/usr/bin/env bash
# Runs the end-to-end scripts in CI instead of on this Mac's screen (AGENTS.md, "Never on the
# owner's screen"): pushes the current HEAD to e2e/<branch>, waits for .github/workflows/e2e.yml and
# downloads its artifacts (screenshots, logs, results.txt) to
# ~/.pi/artifacts/headroom/ci-e2e/<branch>/<run id>/.
#
#   scripts/ci-e2e.sh <branch> [selection]
#
# Without a selection the push run tests every script. With one (scripts/e2e-select.sh: globs with
# braces or short names, e.g. 'popup, restart' or 'e2e-{popup,feed}-macos.sh'), the script
# dispatches a run with it, which cancels the push run (same concurrency group). A selection that
# names no script stops here, before any push. Exit status: the run's conclusion (0 = success).
# Needs gh logged in with push access. Force-pushes only the e2e/<branch> ref.
set -euo pipefail
[[ $# -ge 1 && $# -le 2 ]] || { echo 'usage: scripts/ci-e2e.sh <branch> [selection]' >&2; exit 2; }
branch=e2e/$1 glob=${2:-}
cd "$(dirname "$0")/.."
if [[ -n $glob ]]; then
  selected=$(scripts/e2e-select.sh "$glob")  # set -e: no match ends the script here
  echo "ci-e2e: selected: $(tr '\n' ' ' <<<"$selected")"
fi
sha=$(git rev-parse HEAD)
dest="$HOME/.pi/artifacts/headroom/ci-e2e/$1"

# The newest e2e.yml run on the branch for this commit and event, waiting until it shows up.
find_run() { # <event>
  local id
  for _ in $(seq 60); do
    id=$(gh run list --workflow e2e.yml --branch "$branch" --commit "$sha" --event "$1" -L 1 --json databaseId -q '.[0].databaseId' || true)
    [[ -n $id && $id != "$2" ]] && { echo "$id"; return; }
    sleep 5
  done
  echo "ci-e2e: no $1 run of e2e.yml for $sha on $branch after 5 minutes" >&2
  exit 1
}

git push --force origin "HEAD:refs/heads/$branch"
if [[ -n $glob ]]; then
  # A dispatch run started before this one (an earlier call on the same commit) is not ours.
  before=$(gh run list --workflow e2e.yml --branch "$branch" --commit "$sha" --event workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId')
  find_run push "" >/dev/null # the push run exists, so the dispatch below cancels it, not the reverse
  gh workflow run e2e.yml --ref "$branch" -f scripts="$glob"
  run=$(find_run workflow_dispatch "$before")
else
  run=$(find_run push "")
fi
echo "ci-e2e: run $run: $(gh run view "$run" --json url -q .url)"
status=0
gh run watch "$run" --exit-status --interval 30 >/dev/null || status=$?
mkdir -p "$dest/$run"
gh run download "$run" --dir "$dest/$run" || echo "ci-e2e: run $run has no artifacts" >&2
gh run view "$run" --json jobs -q '.jobs[] | "\(.name): \(.conclusion)"'
find "$dest/$run" -name results.txt -exec cat {} \; 2>/dev/null || true
echo "ci-e2e: artifacts in $dest/$run"
exit "$status"
