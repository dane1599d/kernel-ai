#!/usr/bin/env bash
# Runs landed.sh on a small repository and a stub gh that answers from files:
# a landed batch as GitHub records it, with its jobs read from ci.yml, then the
# same with one thing wrong at a time.
# Usage: bash scripts/batch/test/landed.sh   (needs git, jq and bash; seconds)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
RULE="$HERE/../landed.sh"
CI="$HERE/../../../.github/workflows/ci.yml"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
export GITHUB_REPOSITORY=o/r STUB_T="$T/api" PATH="$T/bin:$PATH"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
fails=0

mkdir -p "$T/bin" "$T/api" "$T/work/scripts/batch" "$T/work/docs"
cat > "$T/bin/gh" <<'STUB'
#!/usr/bin/env bash
# Only what landed.sh asks, for repository o/r, run 7 and its lint job 70.
case "$1 $2" in
  "api repos/o/r/actions/workflows/ci.yml/runs?head_sha="*) f=runs;;
  "api repos/o/r/actions/runs/7/jobs?per_page=100") f=jobs;;
  "api repos/o/r/actions/jobs/70/logs") f=log;;
  "api repos/o/r/git/commits/7538b97d530d649580111b126e398a94a7846542") f=commit;;
  *) exit 1;;
esac
# A log's colour codes: gh gives them only for the flag, or is too old to know it.
if [ "$f" = log ]; then
  case "${STUB_GH:-new} ${3:-}" in "new --allow-escape-sequences"|"old ") ;; *) exit 1;; esac
fi
[ -f "$STUB_T/$f" ] || { echo "stub gh: no $f, asked with ${3:-no flag}" >&2; exit 1; }
cat "$STUB_T/$f"
STUB
chmod +x "$T/bin/gh"

# main, then a commit that changes a doc and one that changes code.
cd "$T/work" && git init -q . || exit 1
cp "$HERE/../noboot.sh" scripts/batch/; echo a > docs/a.md; echo a > code.rs
git add -A && git commit -qm main && MAIN=$(git rev-parse HEAD)
echo b > docs/a.md; git commit -qam doc && DOC=$(git rev-parse HEAD)
echo b > code.rs; git commit -qam code && CODE=$(git rev-parse HEAD)

# ci.yml's job names as a full batch's run lists them: the matrices dealt out,
# every job passed but those a batch skips.
names() {
  sed -n 's/^    name: //p' "$CI" | while IFS= read -r n; do
    case "$n" in
      "Boot test ("*) grep -oE "'\[\{\"accel\"[^']*\]'" "$CI" | tail -1 | tr -d "'" \
        | jq -r '.[] | "Boot test (\(.accel), shard \(.shard)/\(.of))"';;
      "Observe determinism (\${{"*) echo "Observe determinism (first)"; echo "Observe determinism (second)";;
      *) echo "$n";;
    esac
  done
}

record() {  # $1 the landed commit: GitHub's answers about its batch
  local tree; tree=$(git rev-parse "$1^{tree}")
  jq -n --arg sha "$1" --arg tree "$tree" '{workflow_runs: [{id: 7, path: ".github/workflows/ci.yml",
    event: "pull_request", status: "completed", conclusion: "success", head_sha: $sha,
    head_commit: {tree_id: $tree}, repository: {full_name: "o/r"}, head_repository: {full_name: "o/r"}}]}' > "$T/api/runs"
  names | jq -Rn '[inputs | {name: ., id: 71, steps: [],
      conclusion: (if test("^(No-boot|Already passed|Perf marks)") then "skipped" else "success" end)}
      | if .name | startswith("Format, lint") then .id = 70 | .steps = [{conclusion: "success"}, {conclusion: "success"}] else . end]
    | {total_count: length, jobs: .}' > "$T/api/jobs"
  printf '%s\n' "2026-12-30T05:40:26.9590261Z HEAD is now at 7538b97d Merge $1 into $MAIN" \
    "2026-12-30T05:40:26.9669189Z [command]/usr/bin/git log -1 --format=%H" \
    "2026-12-30T05:40:26.9690000Z 7538b97d530d649580111b126e398a94a7846542" > "$T/api/log"
  jq -n --arg tree "$tree" '{tree: {sha: $tree}}' > "$T/api/commit"
}
edit() { jq "$2" "$T/api/$1" > "$T/new" && mv "$T/new" "$T/api/$1"; }  # $1 answer, $2 jq filter
# What a no-boot batch's run lists: lint and the no-boot check, all else skipped.
noboot() {
  edit jobs '.jobs |= map(if .name | test("^(Format, lint|No-boot)") then .conclusion = "success" else .conclusion = "skipped" end)'
}

want() {  # $1 yes or no, $2 description, $3 the landed commit
  local got=no
  bash "$RULE" "$MAIN" "$3" > "$T/out" 2>&1 && got=yes
  if [ "$got" = "$1" ]; then echo "ok   $2: $1"; else
    echo "FAIL $2: $got, wanted $1"; sed 's/^/     /' "$T/out"; fails=$((fails+1)); fi
}
spoilt() {  # $1 description, $2 answer, $3 jq filter: a full batch with that change proves nothing
  record "$CODE"; edit "$2" "$3"; want no "$1" "$CODE"
}

record "$CODE"
want yes "a full batch at the same tree" "$CODE"
STUB_GH=old want yes "the same, read by an older gh" "$CODE"
edit jobs '.jobs |= map(if .name | startswith("Build the boot") then .conclusion = "failure" else . end)'
want yes "its shared build failed, which is no gate" "$CODE"
record "$DOC"; noboot
want yes "a no-boot batch main's rule agrees with" "$DOC"

record "$CODE"; noboot
want no "a no-boot batch main's rule refuses" "$CODE"
record "$DOC"; noboot; edit jobs '.jobs |= map(if .name | startswith("No-boot") then .conclusion = "skipped" else . end)'
want no "boots skipped with no no-boot check" "$DOC"

echo '{"workflow_runs": []}' > "$T/api/runs"
want no "a direct push, with no run" "$CODE"
spoilt "a run that failed"               runs '.workflow_runs[0].conclusion = "failure"'
spoilt "a run not finished"              runs '.workflow_runs[0] |= (.status = "in_progress" | .conclusion = null)'
spoilt "another workflow's run"          runs '.workflow_runs[0].path = ".github/workflows/kaifs.yml"'
spoilt "a fork's run"                    runs '.workflow_runs[0].head_repository.full_name = "x/r"'
spoilt "a run at another commit"         runs '.workflow_runs[0].head_sha = "0"'
spoilt "a run at another tree"           runs '.workflow_runs[0].head_commit.tree_id = "0"'
spoilt "a KVM-only pull request's run"   jobs '.jobs |= map(select(.name | contains("tcg") | not)) | .total_count = (.jobs | length)'
spoilt "a shard that failed"             jobs '.jobs |= map(if .name | contains("tcg, shard 2") then .conclusion = "failure" else . end)'
spoilt "an observe job skipped"          jobs '.jobs |= map(if .name | contains("across runners") then .conclusion = "skipped" else . end)'
spoilt "a job the rule does not know, skipped" jobs '.jobs += [{name: "New gate", conclusion: "skipped"}] | .total_count += 1'
spoilt "a job list cut short"            jobs '.total_count += 1'
spoilt "a docs-only lint job"            jobs '.jobs |= map(if .id == 70 then .steps[1].conclusion = "skipped" else . end)'
spoilt "a merge into a stale main"       commit '.tree.sha = "0"'
record "$CODE"; echo "no checkout here" > "$T/api/log"
want no "a log that names no commit" "$CODE"
for f in runs jobs commit log; do
  record "$CODE"; rm "$T/api/$f"
  want no "GitHub gives no $f" "$CODE"
done
# The log was the last: both ways of asking failed, and the first one's error shows too.
if grep -q "no log, asked with --allow-escape-sequences" "$T/out"; then echo "ok   the first log read's error is shown"; else
  echo "FAIL the first log read's error is lost"; fails=$((fails+1)); fi

[ "$fails" = 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
