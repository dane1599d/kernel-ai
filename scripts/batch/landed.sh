#!/usr/bin/env bash
# Did a merge batch's CI run already pass the tree this push brings to main?
# Usage: landed.sh <before> <sha>, in a full checkout, with gh signed in and
# GITHUB_REPOSITORY set. Exit 0 names the run, and ci.yml then skips the lint,
# unit and boot jobs. Exit 1, for any doubt or error, runs everything.
#
# batch-ff.sh fast-forwards main to the commit whose CI it waited for, so the
# run is looked up by commit. A branch name, title or label proves nothing;
# GitHub's record of the run has to show, all of it:
# - a finished, successful pull_request run of ci.yml in this repository, at
#   <sha> and its tree;
# - every job in $GATES passed, the lint job with no step skipped (a docs-only
#   pull request skips most), and no job but $NOT_GATES did anything else;
# - what it checked out, GitHub's merge of <sha> into its base, has <sha>'s
#   tree: on a base with commits <sha> lacks, it tested something else;
# - if the boot jobs were skipped, main's own noboot.sh (<before>'s copy) finds
#   that nothing in <before>..<sha> needs them.
set -u
before=$1 sha=$2 R=${GITHUB_REPOSITORY:?}
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

LINT="Format, lint, host unit tests"
NOBOOT="No-boot check (scripts/batch/noboot.sh)"
GATES="$LINT
Boot test (kvm, shard 1/3)
Boot test (kvm, shard 2/3)
Boot test (kvm, shard 3/3)
Boot test (tcg, shard 1/4)
Boot test (tcg, shard 2/4)
Boot test (tcg, shard 3/4)
Boot test (tcg, shard 4/4)
Observe determinism (first)
Observe determinism (second)
Observe determinism across runners"
NOT_GATES="$NOBOOT
Already passed in a merge batch (scripts/batch/landed.sh)
Build the boot artifacts once
Perf marks (release kernel)"

api() { gh api "repos/$R/$1" > "$T/$2"; }  # $1 path, $2 file

proves() {  # $1 run id; 0 when the run passed $tree
  local kind lint merge
  api "actions/runs/$1/jobs?per_page=100" jobs || return 1
  # Prints `full` or `noboot` and the lint job's id, or nothing.
  read -r kind lint < <(jq -r --arg lint "$LINT" --arg noboot "$NOBOOT" --arg gates "$GATES" --arg not "$NOT_GATES" '
    [.jobs[] | select(.conclusion == "success") | .name] as $passed
    | [.jobs[] | select(.conclusion != "success")] as $rest
    | select(.total_count == (.jobs | length))
    | (.jobs[] | select(.name == $lint and .conclusion == "success")
        | select((.steps | length) > 0 and all(.steps[]; .conclusion == "success")) | .id) as $id
    | if ($gates / "\n") - $passed == [] and [$rest[].name] - ($not / "\n") == [] then "full \($id)"
      elif ($passed | index([$noboot])) and all($rest[]; .conclusion == "skipped") then "noboot \($id)"
      else empty end' "$T/jobs")
  [ -n "${lint:-}" ] || { echo "landed: run $1 did not pass every gate"; return 1; }

  # actions/checkout prints the commit it left checked out. A log has colour
  # codes, which newer gh withholds without this flag and older gh has no flag for.
  gh api "repos/$R/actions/jobs/$lint/logs" --allow-escape-sequences > "$T/log" 2> "$T/err" \
    || api "actions/jobs/$lint/logs" log || { cat "$T/err" >&2; return 1; }
  merge=$(awk '/git log -1 --format=%H\r?$/ { getline; print $2; exit }' "$T/log" | tr -d '\r')
  [[ $merge =~ ^[0-9a-f]{40}$ ]] || { echo "landed: run $1 does not say what it checked out"; return 1; }
  api "git/commits/$merge" commit || return 1
  [ "$(jq -r .tree.sha "$T/commit")" = "$tree" ] || { echo "landed: run $1 tested $merge, another tree"; return 1; }

  [ "$kind" = full ] && return 0
  git show "$before:scripts/batch/noboot.sh" > "$T/noboot.sh" && bash "$T/noboot.sh" "$before" "$sha"
}

tree=$(git rev-parse --verify "$sha^{tree}") || exit 1
api "actions/workflows/ci.yml/runs?head_sha=$sha&event=pull_request&per_page=100" runs || exit 1
ids=$(jq -r --arg r "$R" --arg sha "$sha" --arg tree "$tree" '.workflow_runs[]
  | select(.path == ".github/workflows/ci.yml" and .event == "pull_request")
  | select(.status == "completed" and .conclusion == "success")
  | select(.head_sha == $sha and .head_commit.tree_id == $tree)
  | select(.repository.full_name == $r and .head_repository.full_name == $r) | .id' "$T/runs") || exit 1
for id in $ids; do
  proves "$id" && { echo "landed: CI run $id passed tree $tree"; exit 0; }
done
echo "landed: no CI run proves tree $tree passed"
exit 1
