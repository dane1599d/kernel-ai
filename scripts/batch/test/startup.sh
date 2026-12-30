# Sourced by run.sh: the batcher against GitHub's startup_failure runs (2026-12-07).
# Needs run.sh's check, has, ff, mkpr, setup and auto_wait, and the stub gh's
# $T/ci-runs, $T/ci-after-reopen and $T/others-after-dispatch.

reopens() { grep -c "^gh pr reopen 999 " "$T/gh.log"; }
# A bare close (not cleanup's, which comments) before the first reopen.
closed_first() {
  local cl ro
  cl=$(grep -n "^gh pr close 999 --repo [^ ]*$" "$T/gh.log" | head -1 | cut -d: -f1)
  ro=$(grep -n "^gh pr reopen 999 " "$T/gh.log" | head -1 | cut -d: -f1)
  [ -n "$cl" ] && [ -n "$ro" ] && [ "$cl" -lt "$ro" ]
}
dispatches() { grep -c "^gh workflow run $1 " "$T/gh.log"; }

echo "== startup_failure: each workflow is judged by its newest run that started"
setup
# Batch #2043's sha on 2026-12-07, as gh listed it (CI left out, as others_ok
# asks): kaifs failed to start after its green run, and a hand re-run of the
# first event's runs sat queued.
printf '%s\n' "kaifs=startup_failure" "Oracle (appabi against Wasmtime)=success" "kaifs=success" \
  "pkgrepo=success" "pkgrepo=startup_failure" "kaifs=queued" > "$T/others"
: > "$T/gh.log"; ff 1
check "the day's listing is green, nothing re-run" 'has "  #1: MERGED" && ! has "did not finish" && [ "$(reopens)" = 0 ] && ! grep -q "^gh workflow run kaifs" "$T/gh.log"'
setup
printf '%s\n' kaifs=success kaifs=failure DCO=success > "$T/others"
ff 1
check "an older failure behind a success is ignored" 'has "  #1: MERGED"'
setup
printf '%s\n' kaifs=startup_failure kaifs=failure > "$T/others"
ff 1
check "a failure that did start is red"        'has "another workflow failed" && ! has "#1: MERGED"'
setup
printf '%s\n' kaifs=queued kaifs=success > "$T/others"
ff 1
check "a newest run still queued is unfinished" 'has "a workflow did not finish" && ! has "#1: MERGED"'
setup
printf '%s\n' kaifs=startup_failure pkgrepo=failure > "$T/others"
printf '%s\n' kaifs=success pkgrepo=success > "$T/others-after-dispatch"
: > "$T/gh.log"; ff 1
check "a failure is read before anything is re-run" 'has "another workflow failed" && has "pkgrepo=failure" && [ "$(dispatches kaifs)" = 0 ] && [ "$(reopens)" = 0 ]'

echo "== startup_failure: ci.yml's newest run that started is the one read"
setup
printf '%s\n' "124 completed startup_failure" "123 completed success" > "$T/ci-runs"
: > "$T/gh.log"; ff 1
check "the run with jobs is read, no reopen"   'has "  run 123" && has "  #1: MERGED" && [ "$(reopens)" = 0 ]'
setup
# Startup-only, then a queued run, then startup-only again: the queued run
# resets the count, so two startup-only polls apart are not "in a row".
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
echo "printf '%s\n' '125 queued ' '124 completed startup_failure' > '$T/ci-runs'" > "$T/on-ci-wait-2"
echo "printf '%s\n' '124 completed startup_failure' > '$T/ci-runs'" > "$T/on-ci-wait-3"
echo "printf '%s\n' '125 completed success' '124 completed startup_failure' > '$T/ci-runs'" > "$T/on-ci-wait-4"
: > "$T/gh.log"; ff 1
check "a started run in between resets the count" 'has "  run 125" && has "  #1: MERGED" && [ "$(reopens)" = 0 ]'

echo "== startup_failure: ci.yml never started, the batch PR is reopened once"
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" "124 completed startup_failure" > "$T/ci-after-reopen"
: > "$T/gh.log"; ff 1
check "closed bare, reopened once, the new run read" 'has "  run 125" && has "  #1: MERGED" && [ "$(reopens)" = 1 ] && closed_first'
check "the state says closing during the reopen" 'grep -q "^reopened=closing" "$T/state-at-reopen"'
setup
# #2043: the opened event gave other workflows runs, and ci.yml none at all.
: > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
: > "$T/gh.log"; ff 1
check "no ci.yml run at all: reopened after 10 polls" 'has "  run 125" && has "  #1: MERGED" && [ "$(reopens)" = 1 ] && [ "$(cat "$T/ci-waits")" -ge 11 ]'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
: > "$T/gh.log"; ff 1
check "still not started: stops as a wait, one reopen" 'has "CI did not finish (GitHub did not start ci.yml: startup_failure); STOPPING" && has "ci.yml=startup_failure" && ! has "#1: MERGED" && [ "$(reopens)" = 1 ]'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
touch "$T/reopen-fails"
: > "$T/gh.log"; ff 1
check "a reopen that fails: stops as a wait"   'has "could not reopen batch PR #999" && has "CI did not finish (GitHub did not start ci.yml" && ! has "#1: MERGED" && [ "$(reopens)" = 2 ]'
setup
mkpr 8 feat/wf main .github/workflows/x.yml
git -C "$T/work" checkout -q --detach origin/main
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
ff 8
check "it changes a workflow file: red, not a wait" 'has "batch NOT green: GitHub did not start ci.yml, and the batch changes .github/workflows/" && ! has "CI did not finish"'

echo "== startup_failure: a gate that already failed is not given a second chance by the reopen"
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
printf '%s\n' kaifs=failure DCO=success > "$T/others"
printf '%s\n' kaifs=success DCO=success > "$T/others-after-dispatch"
: > "$T/gh.log"; ff 1
check "ci.yml unstarted, kaifs failed: red, no reopen, no dispatch" 'has "batch NOT green: GitHub did not start ci.yml, and kaifs=failure already failed" && ! has "#1: MERGED" && [ "$(reopens)" = 0 ] && [ "$(dispatches kaifs)" = 0 ] && ! has "CI did not finish"'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
printf '%s\n' kaifs=startup_failure kaifs=failure pkgrepo=cancelled > "$T/others"
: > "$T/gh.log"; ff 1
check "the deciding run counts: an older failure behind a startup_failure is red, a cancelled one too" 'has "kaifs=failure" && has "pkgrepo=cancelled" && has "batch NOT green" && [ "$(reopens)" = 0 ]'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
printf '%s\n' kaifs=success kaifs=failure pkgrepo=in_progress DCO=queued > "$T/others"
: > "$T/gh.log"; ff 1
check "the others green or in progress: reopened as before" 'has "closing and reopening batch PR #999" && [ "$(reopens)" = 1 ] && closed_first && has "  run 125"'
setup
: > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
printf '%s\n' kaifs=failure > "$T/others"
: > "$T/gh.log"; ff 1
check "no ci.yml run at all and a failed gate: red, no reopen" 'has "batch NOT green: GitHub did not start ci.yml, and kaifs=failure already failed" && [ "$(reopens)" = 0 ]'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' kaifs=failure > "$T/others"
auto_wait "failed alone"
check "batch-auto splits it down to a PR, no reopen" 'grep -q "#1 failed alone: .*kaifs=failure" "$L" && [ ! -s "$T/prs/1/labels" ] && [ "$(reopens)" = 0 ] && ! grep -q "in a row" "$L"'

echo "== startup_failure: a stop mid-reopen, then a resume"
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
touch "$T/kill-on-reopen"
ff 1
check "stopped with the PR closed, state closing" '! has "#1: MERGED" && grep -q "^reopened=closing" "$T/state/current-batch"'
: > "$T/gh.log"; ff --resume
check "the resume reopens it, once, and lands"  'has "left closed by a reopen that did not finish" && has "  run 125" && has "  #1: MERGED" && [ "$(reopens)" = 1 ] && ! grep -q "^gh pr close 999 --repo [^ ]*$" "$T/gh.log"'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
touch "$T/kill-on-reopen"
ff 1
sed 's/^reopened=closing$/reopened=1/' "$T/state/current-batch" > "$T/state/cb.tmp" && mv "$T/state/cb.tmp" "$T/state/current-batch"
: > "$T/gh.log"; ff --resume
check "a resume after a reopen does not reopen again" 'has "CI did not finish (GitHub did not start ci.yml" && [ "$(reopens)" = 0 ] && ! grep -q "^gh pr close 999 --repo [^ ]*$" "$T/gh.log"'

echo "== startup_failure: another workflow that never started is run again by itself"
setup
printf '%s\n' kaifs=startup_failure DCO=success > "$T/others"
printf '%s\n' kaifs=success kaifs=startup_failure DCO=success > "$T/others-after-dispatch"
: > "$T/gh.log"; ff 1
check "dispatched once on the batch branch, then green" 'has "no run of kaifs started" && has "  #1: MERGED" && [ "$(dispatches kaifs)" = 1 ] && grep -q "^gh workflow run kaifs .*--ref batch/" "$T/gh.log" && [ "$(reopens)" = 0 ]'
setup
printf '%s\n' kaifs=startup_failure pkgrepo=startup_failure DCO=success > "$T/others"
: > "$T/gh.log"; ff 1
check "still not started: a wait, both named"  'has "did not start (only startup_failure runs): kaifs,pkgrepo" && has "CI did not finish (another workflow); STOPPING" && ! has "#1: MERGED" && [ "$(dispatches kaifs)" = 1 ] && [ "$(dispatches pkgrepo)" = 1 ]'
setup
mkpr 8 feat/wf main .github/workflows/kaifs.yml
git -C "$T/work" checkout -q --detach origin/main
printf '%s\n' kaifs=startup_failure DCO=success > "$T/others"
ff 8
check "it changes a workflow file: red"         'has "kaifs=startup_failure" && has "batch NOT green: another workflow failed" && ! has "CI did not finish"'

echo "== batch-auto.sh: a ci.yml GitHub never starts stops the batcher after two"
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
auto_wait "two in a row: stopping the batcher"
check "counted as waits that ran out, then stopped" 'grep -q "(1 in a row)" "$L" && grep -q "two in a row: stopping the batcher" "$L" && [ -s "$T/prs/1/labels" ] && [ "$(reopens)" = 2 ]'
true
