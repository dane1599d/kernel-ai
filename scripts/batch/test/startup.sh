# Sourced by run.sh: the batcher against GitHub's startup_failure runs (2026-12-07).
# Needs run.sh's check, has, ff and setup, and the stub gh's $T/ci-runs,
# $T/ci-after-reopen and $T/others-after-reopen.

echo "== startup_failure: each workflow is judged by its newest run that started"
setup
# 2026-12-07's listing of batch #2043's sha, newest first: kaifs started, failed
# to start, and was re-run by hand into a queue it never left.
printf '%s\n' kaifs=startup_failure kaifs=success kaifs=queued pkgrepo=success pkgrepo=startup_failure Oracle=success > "$T/others"
: > "$T/gh.log"; ff 1
check "the day's listing is green, no reopen"  'has "  #1: MERGED" && ! has "did not finish" && ! grep -q "pr reopen" "$T/gh.log"'
setup
printf '%s\n' kaifs=success kaifs=failure DCO=success > "$T/others"
ff 1
check "an older failure behind a success is ignored" 'has "  #1: MERGED"'
setup
printf '%s\n' kaifs=startup_failure kaifs=failure > "$T/others"
ff 1
check "a failure that did start is red"        'has "another workflow failed" && ! has "#1: MERGED" && [ -s "$T/prs/1/labels" ]'
setup
printf '%s\n' kaifs=queued kaifs=success > "$T/others"
ff 1
check "a newest run still queued is unfinished" 'has "a workflow did not finish" && ! has "#1: MERGED"'

echo "== startup_failure: ci.yml's newest run that started is the one read"
setup
printf '%s\n' "124 completed startup_failure" "123 completed success" > "$T/ci-runs"
: > "$T/gh.log"; ff 1
check "the run with jobs is read, no reopen"   'has "  run 123" && has "  #1: MERGED" && ! grep -q "pr reopen" "$T/gh.log"'

echo "== startup_failure: ci.yml never started, the batch PR is reopened once"
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" "124 completed startup_failure" > "$T/ci-after-reopen"
: > "$T/gh.log"; ff 1
check "closed, reopened once, the new run read" 'has "  run 125" && has "  #1: MERGED" && [ "$(grep -c "^gh pr reopen 999 " "$T/gh.log")" = 1 ] && [ "$(grep -c "^gh pr close 999 " "$T/gh.log")" -ge 1 ]'
check "the reopen is in the resume state"      'grep -q "^reopened=1" "$T/state-at-reopen"'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
: > "$T/gh.log"; ff 1
check "still not started: stops, one reopen"   'has "CI did not start (startup_failure); STOPPING" && ! has "#1: MERGED" && [ -s "$T/prs/1/labels" ] && [ "$(grep -c "^gh pr reopen 999 " "$T/gh.log")" = 1 ]'

echo "== startup_failure: a workflow that never started gets the same one reopen"
setup
printf '%s\n' kaifs=startup_failure DCO=success > "$T/others"
printf '%s\n' kaifs=success DCO=success > "$T/others-after-reopen"
: > "$T/gh.log"; ff 1
check "reopened once, then green"              'has "no run of kaifs started" && has "  #1: MERGED" && [ "$(grep -c "^gh pr reopen 999 " "$T/gh.log")" = 1 ]'
setup
printf '%s\n' kaifs=startup_failure pkgrepo=startup_failure DCO=success > "$T/others"
: > "$T/gh.log"; ff 1
check "still not started: stops, both named"   'has "did not start (only startup_failure runs): kaifs,pkgrepo" && has "CI did not finish (another workflow); STOPPING" && ! has "#1: MERGED" && [ "$(grep -c "^gh pr reopen 999 " "$T/gh.log")" = 1 ]'
setup
printf '%s\n' "124 completed startup_failure" > "$T/ci-runs"
printf '%s\n' "125 completed success" > "$T/ci-after-reopen"
printf '%s\n' kaifs=startup_failure > "$T/others"
: > "$T/gh.log"; ff 1
check "one reopen covers ci.yml, then kaifs still unstarted stops" 'has "  run 125" && has "did not start (only startup_failure runs): kaifs" && [ "$(grep -c "^gh pr reopen 999 " "$T/gh.log")" = 1 ]'

