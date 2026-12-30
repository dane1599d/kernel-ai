#!/usr/bin/env bash
# Merges a batch of ready PRs at once, under the founder's 2026-10-26 OK for
# batched merging:
#   1. Combines the PRs, in the order given, on one test branch made from
#      current main with `git merge-tree` (no checkout), stopping on any conflict.
#      At most one PR that changes what the model sees (MODEL_PATHS) goes in a
#      batch; a second one is left out, keeps its label, and goes in the next.
#   2. Opens a draft "batch CI" PR for that branch so ci.yml runs once on the
#      combination, and requires lint, the 7 boot shards (3 KVM, 4 TCG) and the 3 observe jobs
#      green.
#   3. If a PR touches what the model sees, runs the fluency gate on the batch
#      head and requires it to pass at >= FLUENCY_MIN% after repair.
#   4. Fast-forwards main to the tested batch commit itself, provided main has
#      not moved and no PR's head changed during the run. Each PR's head is then
#      in main, so GitHub marks it merged; stacked PRs are retargeted to main
#      first. What lands on main is exactly the tree CI tested.
#   5. Deletes each landed PR's head branch (see delete_heads).
# Combining honours .gitattributes.
# A failed batch merges nothing: fall back to merge-chain.sh, one at a time.
#
# No-boot: `batch-ff.sh --noboot <PRs>` takes only PRs that noboot.sh finds
# change nothing the boot jobs see, on a `batch/noboot-...` branch. ci.yml's
# `noboot` job runs main's copy of noboot.sh on the batch's diff and skips the
# boot jobs only when it agrees; otherwise they all run, and the batch lands on
# them as a full one would. Agreed, it lands on lint and the other workflows
# alone (2026-11-19, to spend fewer runners).
#
# Resume: from the push of the batch branch on, the batch is recorded in
# $S/current-batch. If the PC stops, `batch-ff.sh --resume` (batch-auto.sh runs
# it first thing) picks the batch up: it waits for CI if CI had not passed yet,
# and lands it only if main and every PR head are still what was tested.
# Settings: config.sh.
. "$(dirname "$0")/config.sh"
STATE="$S/current-batch"

field() { gh pr view "$1" --repo "$R" --json "$2" --jq ".$2"; }

# Three hours: on 11-10 a full runner queue took a batch with nothing red past
# the old 90-minute cap, and the batcher split it as if it had failed.
# A run that ended in startup_failure (GitHub never started it, 12-07) is
# "completed" with no jobs, so it is never the run to read. This returns 3 when
# GitHub did not start ci.yml: its runs at the sha are all startup_failure for
# $3 polls in a row (default 2), or there is none at all for 10 polls while
# other workflows have runs there (#2043 on 12-07: its opened event gave kaifs
# and pkgrepo runs and no CI run; ci.yml has no path filter, so that is never a
# skip). The caller reopens the batch PR once (await_ci).
wait_ci() {  # $1 branch, $2 sha, $3 polls -> prints run id when completed
  local i l c sf=0 nr=0
  for i in $(seq 1 180); do
    if l=$(gh run list --repo "$R" --branch "$1" --workflow ci.yml --limit 8 --json headSha,status,databaseId,conclusion \
        --jq ".[] | select(.headSha==\"$2\") | (.databaseId|tostring)+\" \"+.status+\" \"+(.conclusion // \"\")"); then
      c=$(echo "$l" | awk 'NF && $3 != "startup_failure"' | head -1)
      case "$c" in
        *" completed"*) echo "${c%% *}"; return 0;;
      esac
      if [ -n "$c" ]; then
        sf=0; nr=0
      elif [ -n "$l" ]; then
        nr=0; sf=$((sf+1))
        [ "$sf" -ge "${3:-2}" ] && return 3
      else
        sf=0
        if [ -n "$(gh run list --repo "$R" --branch "$1" --limit 30 --json headSha \
              --jq ".[] | select(.headSha==\"$2\") | .headSha" 2>/dev/null)" ]; then
          nr=$((nr+1))
          [ "$nr" -ge 10 ] && return 3
        fi
      fi
    fi
    sleep 60
  done
  return 1
}

# Closes and reopens the batch PR, once per batch: the `reopened` event runs the
# pull_request workflows again, which is how the batch of 12-07 got its CI after
# GitHub's startup_failure. The resume state says `closing` until the reopen is
# done and `1` after, so a resume reopens a PR a stop left closed, and never
# closes it twice. Returns 1 when it was done before or the reopen failed.
reopen_batch_pr() {  # $1 why
  [ -z "$reopened" ] && [ -n "$bpr" ] || return 1
  echo "    $1: closing and reopening batch PR #$bpr once"
  reopened=closing; save_state pushed
  gh pr close "$bpr" --repo "$R" >/dev/null 2>&1
  if gh pr reopen "$bpr" --repo "$R" >/dev/null 2>&1 || { sleep 30; gh pr reopen "$bpr" --repo "$R" >/dev/null 2>&1; }; then
    reopened=1; save_state pushed
  else
    echo "    could not reopen batch PR #$bpr"
    return 1
  fi
}

# Whether the batch changes a workflow file: GitHub also gives startup_failure
# for a workflow file it cannot read, so then the batch is red, and batch-auto
# splits it down to the PR, instead of a wait that ran out.
changes_workflows() {
  git -C "$G" diff --name-only "$base" "$c" -- .github/workflows | grep -q .
}

# Sets $id to the batch's CI run. Returns 0 with it, 1 when CI did not finish,
# 2 when GitHub did not start it (startup_failure or no run, before and after
# one reopen), 4 for that when the batch changes a workflow file, and 5 when it
# did not start and another workflow already failed ($red_wfs), with no reopen.
await_ci() {
  local polls=2
  # A resumed batch that was reopened gets the window after a reopen.
  [ -n "$reopened" ] && polls=8
  id=$(wait_ci "$name" "$c" $polls); rc=$?
  # The reopen re-runs the path-filtered gates too, so one that already failed
  # at the sha would get a second chance, and a passing re-run would hide it:
  # read them first, by others_ok's rule, and stop red (5) without reopening.
  if [ $rc = 3 ] && [ -z "$reopened" ]; then
    red_wfs=$(others_red "$name" "$c")
    [ -n "$red_wfs" ] && return 5
  fi
  if [ $rc = 3 ] && reopen_batch_pr "GitHub did not start ci.yml at ${c:0:7}"; then
    sleep 60
    id=$(wait_ci "$name" "$c" 8); rc=$?
  fi
  if [ $rc = 3 ]; then
    echo "    ci.yml=startup_failure (GitHub did not start it, after a reopen)"
    changes_workflows && return 4
    return 2
  fi
  return $rc
}

# Returns 0 when the gates are green, 1 when one is not, and 2 when the job
# listing is still empty after its retries (12-04: an empty second read of a
# green batch failed the ">= 11 jobs" test and the PR was unlabelled with no
# reason): the batch is not judged, it is stopped as a CI that did not finish.
gates_green() {  # $1 run id
  # A GitHub 5xx returns nothing; retry, so a green batch isn't read as red
  # and split (10-30: a 502 split a fully green batch of #473 and #460).
  local try
  for try in 1 2 3 4; do
    g=$(gh run view "$1" --repo "$R" --json jobs --jq '.jobs[] | select(.name|test("^(Format, lint|Boot test|Observe determinism)")) | .name+"="+(.conclusion//.status)' 2>/dev/null)
    [ -n "$g" ] && break
    sleep 30
  done
  [ -n "$g" ] || { echo "    the job listing failed"; return 2; }
  echo "$g" | sed 's/^/    /'
  # A no-boot batch needs lint, and every boot job that ran green: ci.yml skips
  # them only when its `noboot` job finds that nothing the batch changes
  # reaches them; if it disagrees they run, and must pass.
  if [ -n "$noboot" ]; then
    echo "$g" | grep -q "^Format, lint[^=]*=success$" && ! echo "$g" | grep -qvE "=(success|skipped)$"
    return
  fi
  [ "$(echo "$g" | grep -c "=")" -ge 11 ] && [ "$(echo "$g" | grep -vc "=success$")" = 0 ]
}

# Observe determinism flips on plain main about 1 boot in 5 (lane K, 2026-10-27),
# so a run whose only red gates are observe jobs gets one re-run, not a split.
# TCG boot shards get the same single re-run (timing deadlines, e.g. c-prompt 10-30).
# So does a KVM shard GitHub cancelled (the job time limit, #591 on 11-03) or one
# that failed before its boot step ran (the QEMU cache download timed out, #592).
observe_only() {  # $1 run id
  bad=$(gh run view "$1" --repo "$R" --json jobs --jq '.jobs[] | select(.name|test("^(Format, lint|Boot test|Observe determinism)")) | select(.conclusion!="success") | .name+"|"+(.conclusion//.status)+"|"+([.steps[]|select(.name|test("^Boot kernel"))|.conclusion][0]//"none")')
  [ -n "$bad" ] && ! echo "$bad" | grep -vE "^(Observe determinism|Boot test \(tcg)" | grep -vE "^Boot test \(kvm.*(\|cancelled\||\|skipped$)" | grep -q .
}

# The path-filtered workflows (kaifs, kaituf, pkgrepo, Release, DCO, Token
# counts) run on the batch head too: every one must finish without a failure.
# #256 merged on 2026-10-27 with pkgrepo red, since only ci.yml was checked.
# The other workflows' runs at the sha, newest first, as `name=state` lines
# (CI and the fluency gate left out).
others_listing() {  # $1 branch, $2 sha
  gh run list --repo "$R" --branch "$1" --limit 30 --json headSha,workflowName,status,conclusion \
    --jq ".[] | select(.headSha==\"$2\" and .workflowName!=\"CI\" and (.workflowName|test(\"Fluency\")|not)) | .workflowName+\"=\"+(if (.conclusion // \"\") == \"\" then .status else .conclusion end)"
}

# Each workflow's deciding run: its newest at the sha that did not end in
# startup_failure (stdin: others_listing's lines).
others_decided() {
  grep -v '=startup_failure$' | awk -F= 'NF && !seen[$1]++'
}

RED_RE="=(failure|cancelled|timed_out|action_required)$"

# The other workflows that already failed at the sha, by the rule others_ok
# judges them with. Nothing is printed when none did, or the listing failed.
others_red() {  # $1 branch, $2 sha
  others_listing "$1" "$2" 2>/dev/null | others_decided | grep -E "$RED_RE"
}

# Each workflow is judged by its newest run at the sha that did not end in
# startup_failure (GitHub never started it; gh lists newest first); its older
# runs, a queued one a hand re-run left behind included, are ignored (12-07: a
# green kaifs sat behind a startup_failure and in front of a queued run, and the
# batch stopped). A failure in a run that started is read first, and decides.
# A workflow with only startup_failure runs is run again once by its own
# workflow_dispatch on the batch branch (not a reopen, which would re-run all of
# ci.yml and cancel the other gates' runs), and is not green if it still has
# none: red when the batch changes a workflow file, else unfinished.
# Returns 1 when one failed, and 2 when one is still queued or running after
# the wait, never started, or the listing itself failed: a no-boot batch gets
# here after lint alone, so an unfinished gate must not read as green (#1108's
# review). gh gives a queued or running run an empty conclusion, so its status
# is shown then.
others_ok() {  # $1 branch, $2 sha
  local listed="" so_polls=0 all so="" wf red_re="$RED_RE" \
    done_re="=(success|skipped|neutral|failure|cancelled|timed_out|action_required)$"
  for i in $(seq 1 60); do
    if all=$(others_listing "$1" "$2"); then
      listed=1
      o=$(echo "$all" | others_decided)
      so=$(echo "$all" | grep '=startup_failure$' | sed 's/=startup_failure$//' | sort -u | grep -vxFf <(echo "$o" | sed 's/=.*//') )
      echo "$o" | grep -qE "$red_re" && break
      if [ -n "$so" ]; then
        while IFS= read -r wf; do
          case "$rerun_wfs" in *"|$wf|"*) continue;; esac
          echo "    no run of $wf started (startup_failure): running it again on $1"
          rerun_wfs="$rerun_wfs|$wf|"; save_state pushed
          gh workflow run "$wf" --repo "$R" --ref "$1" >/dev/null 2>&1 || echo "    could not run $wf again"
          so_polls=0
        done <<< "$so"
        # The new run takes a minute or more to appear.
        so_polls=$((so_polls+1)); [ "$so_polls" -ge 8 ] && break
      elif { [ -z "$o" ] || ! echo "$o" | grep -qvE "$done_re"; }; then
        break
      fi
    else
      listed=""; o=""; so=""
    fi
    sleep 60
  done
  [ -n "$o" ] && echo "$o" | sed 's/^/    /'
  [ -n "$listed" ] || { echo "    the workflow listing failed"; return 2; }
  echo "$o" | grep -qE "$red_re" && return 1
  if [ -n "$so" ]; then
    echo "$so" | sed 's/^/    /; s/$/=startup_failure/'
    if changes_workflows; then
      echo "    the batch changes .github/workflows/, and GitHub did not start $(echo "$so" | paste -sd, -)"
      return 1
    fi
    echo "    did not start (only startup_failure runs): $(echo "$so" | paste -sd, -)"
    return 2
  fi
  if [ -n "$o" ] && echo "$o" | grep -qvE "$done_re"; then
    echo "    a workflow did not finish"
    return 2
  fi
  return 0
}

fluency_ok() {  # $1 branch, $2 sha; dispatches the run unless $fluency is set (a resume)
  if [ -z "$fluency" ]; then
    gh workflow run fluency-model.yml --repo "$R" --ref "$1" >/dev/null || return 1
    fluency=dispatched; save_state pushed
    sleep 45
  fi
  for i in $(seq 1 150); do
    f=$(gh run list --repo "$R" --workflow fluency-model.yml --branch "$1" --limit 3 --json headSha,status,databaseId \
        --jq ".[] | select(.headSha==\"$2\") | (.databaseId|tostring)+\" \"+.status" | head -1)
    case "$f" in *completed) break;; esac
    sleep 60
  done
  case "$f" in *completed) ;; *) echo "    the fluency run did not finish"; return 2;; esac
  id=${f%% *}
  local log="$S/fluency-$id.log"
  # The log can be incomplete right after the run ends: read until the verdict is in.
  for i in 1 2 3 4 5 6; do
    gh run view "$id" --repo "$R" --log > "$log" 2>/dev/null
    grep -qE "the fluency gate (passes|fails)" "$log" && break
    sleep 30
  done
  line=$(grep -oE "fluency: [0-9]+/50 first try \([0-9]+%\), [0-9]+/50 after one repair \([0-9]+%\)" "$log" | head -1)
  echo "    fluency run $id: $line"
  pct=$(echo "$line" | sed -nE 's/.*after one repair \(([0-9]+)%\).*/\1/p')
  [ -n "$pct" ] && [ "$pct" -ge "$FLUENCY_MIN" ] && grep -q "the fluency gate passes" "$log"
}

cleanup() {  # $1 batch branch, $2 batch PR number
  # Only a batch branch: `--branch ""` would list, and cancel, the newest runs
  # on every branch, and `push --delete ""` is no better.
  case "$1" in batch/?*) ;; *) return 0;; esac
  # Closing a PR leaves its queued runs in the queue: cancel them first.
  for id in $(gh run list --repo "$R" --branch "$1" --limit 10 --json databaseId,status \
              --jq '.[] | select(.status!="completed") | .databaseId'); do
    gh run cancel "$id" --repo "$R" >/dev/null 2>&1
  done
  [ -n "$2" ] && gh pr close "$2" --repo "$R" --comment "Batch CI done; closing (not for merge)." >/dev/null 2>&1
  git -C "$G" push -q origin --delete "$1" >/dev/null 2>&1
}

# The batch so far, for a resume. Written whole and renamed, so a stop mid-write
# leaves the previous version.
save_state() {  # $1 phase: pushed (CI not yet passed) or green
  {
    printf 'phase=%q\n' "$1"
    printf 'name=%q\nbase=%q\nc=%q\nbpr=%q\n' "$name" "$base" "$c" "$bpr"
    printf 'model=%q\nrerun=%q\nfluency=%q\n' "$model" "$rerun" "$fluency"
    printf 'prs=%q\nheads_s=%q\nbrs_s=%q\n' "${batch[*]}" "${heads[*]}" "${brs[*]}"
    printf 'noboot=%q\nreopened=%q\nrerun_wfs=%q\n' "$noboot" "$reopened" "$rerun_wfs"
  } > "$STATE.tmp" && mv -f "$STATE.tmp" "$STATE"
}

# Ends a batch that will not land: nothing is merged, and there is nothing left
# to resume.
stop() {  # $1 message
  echo "  $1"
  rm -f "$STATE"
  cleanup "$name" "$bpr"
  exit 0
}

# Deletes the head branch of each landed PR. Kept: main and the landing branch,
# release/*, parked/*, a fork's branch (the name is not ours), a branch that is
# the base or head of any open PR, and a branch that moved since it was tested
# (the delete is leased on the tested head).
delete_heads() {  # PR numbers, index-aligned with heads[] and brs[]
  [ "$DELETE_BRANCHES" = 1 ] || return 0
  local open i=0 p br head info
  # A failed listing must not read as "no open PRs": then no branch is deleted.
  open=$(gh pr list --repo "$R" --state open --limit 1000 --json baseRefName,headRefName \
         --jq '.[] | .baseRefName, .headRefName') || { echo "  could not list open PRs; no head branch deleted"; return 0; }
  for p in "$@"; do
    br=${brs[$i]}; head=${heads[$i]}; i=$((i+1))
    case "$br" in ""|main|"$MAIN"|release/*|parked/*) echo "  kept $br (protected)"; continue;; esac
    if grep -qxF "$br" <<< "$open"; then echo "  kept $br (an open PR's base or head)"; continue; fi
    info=$(gh pr view "$p" --repo "$R" --json state,isCrossRepository --jq '.state+" "+(.isCrossRepository|tostring)')
    [ "$info" = "MERGED false" ] || { echo "  kept $br (#$p: ${info:-no answer})"; continue; }
    if git -C "$G" push -q --force-with-lease="refs/heads/$br:$head" origin ":refs/heads/$br" >/dev/null 2>&1; then
      echo "  deleted $br"
    else
      echo "  kept $br (moved since it was tested, or already gone)"
    fi
  done
}

# Waits for GitHub to mark each PR merged, then tidies up. Safe to run twice.
finish() {  # PR numbers, index-aligned with heads[]
  local s i=0
  for p in "$@"; do
    for k in $(seq 1 12); do
      [ "$(field $p state)" = MERGED ] && break
      sleep 10
    done
    s=$(field $p state)
    echo "  #$p: $s"
    # Its tested head is on main, yet GitHub has not marked it merged (#1188:
    # its retarget to main failed): batch-auto.sh unlabels it on this line. A
    # PR pushed to since is left alone, as its new commits are still to land.
    # The ref on origin, not headRefOid, which can lag a push by seconds.
    [ "$s" = OPEN ] && [ "$(git -C "$G" ls-remote origin "refs/heads/$(field $p headRefName)" | cut -f1)" = "${heads[$i]}" ] \
      && echo "  #$p landed but GitHub still shows it open"
    i=$((i+1))
  done
  cleanup "$name" "$bpr"
  delete_heads "$@"
  rm -f "$STATE"
  echo "batch done"
}

# The boot cases a run failed, from its failed jobs' logs: each shard's
# "xtask: failed test cases: ..." and "xtask: test case NAME: FAIL: ..." lines,
# so batch-auto.log names the cause without opening a job's log.
failed_cases() {  # $1 run id
  gh run view "$1" --repo "$R" --log-failed 2>/dev/null \
    | grep -oE "xtask: (failed test cases: .*|test case .*: FAIL.*)" \
    | sort -u | head -20 | sed 's/^/    failed case: /'
}

# The rustc errors in a run's failed jobs, one line each: the `--> file:line`
# an error points at, then the error. batch-auto.sh takes the PRs that touch
# those files out of the batch first, before halving it (11-23: two semantic
# clashes in kainet, E0592 and E0609, cost hours of bisecting).
compile_errors() {  # $1 run id
  # Each log line is "job<TAB>step<TAB>time text", the text in ANSI colour,
  # whose escape character newer gh writes as the two characters `^[`.
  # `cut` and a literal escape, not `\t` and `\x1b`, which only GNU sed reads:
  # macOS sed would print nothing and the batch would just be halved.
  # An error's `-->` comes within a few lines of it (after a wrapped message
  # or a note); a blank line, a warning, the next error or a note, help or
  # "Caused by" at column 0 ends the wait (an error with no span would be
  # credited to a later note's file), and "could not compile" starts none, so
  # a stray `-->` is never paired with it.
  local esc=$'\033'
  gh run view "$1" --repo "$R" --log-failed 2>/dev/null | cut -f3- \
    | sed -E "s/(${esc}|\^\[)\[[0-9;]*m//g; s/^[0-9]{4}-[0-9-]+T[0-9:.]+Z //" \
    | awk '/^error: could not compile/ { want = 0; next }
           /^error(\[E[0-9]+\])?: / { msg = $0; want = 4; next }
           want && /^ *--> / { sub(/^ *--> /, ""); print $0 "  " msg; want = 0; next }
           /^ *$/ || /^warning/ || /^(note|help|Caused by):/ { want = 0; next }
           want { want-- }' \
    | sed -E 's#^/home/runner/work/[^/]+/[^/]+/##' \
    | sort -u | head -20 | sed 's/^/    compile error: /'
}

# Stops on await_ci's verdict unless it found the run. "CI did not finish" is
# the text batch-auto counts: two in a row stop the batcher, so a ci.yml GitHub
# never starts cannot have it compose the same batch forever.
ci_stop() {  # $1 await_ci's status
  case $1 in
    0) ;;
    2) stop "CI did not finish (GitHub did not start ci.yml: startup_failure); STOPPING";;
    5) echo "$red_wfs" | sed 's/^/    /'
       stop "batch NOT green: GitHub did not start ci.yml, and $(echo "$red_wfs" | paste -sd, -) already failed; STOPPING (fall back to merge-chain.sh)";;
    4) stop "batch NOT green: GitHub did not start ci.yml, and the batch changes .github/workflows/; STOPPING (fall back to merge-chain.sh)";;
    *) stop "CI did not finish; STOPPING";;
  esac
}

verify() {
  echo "  batch PR #$bpr, head ${c:0:7}, waiting for CI"
  await_ci; rc=$?
  ci_stop $rc
  echo "  run $id"
  gates_green "$id"; rc=$?
  [ $rc = 2 ] && stop "CI did not finish (the job listing failed); STOPPING"
  if [ $rc != 0 ] && observe_only "$id"; then
    if [ -n "$rerun" ]; then
      echo "  the known-flake re-run was used before a resume; not re-running again"
    else
      echo "  only known flakes failed (observe, tcg, a cancelled or never-booted kvm shard): re-running the failed jobs once"
      rerun=1; save_state pushed
      gh run rerun "$id" --repo "$R" --failed >/dev/null 2>&1
      sleep 90
      await_ci; rc=$?
      ci_stop $rc
      echo "  re-run $id"
      gates_green "$id"; rc=$?
      [ $rc = 2 ] && stop "CI did not finish (the job listing failed); STOPPING"
    fi
  fi
  [ $rc = 0 ] || { failed_cases "$id"; compile_errors "$id"; stop "batch NOT green; STOPPING (fall back to merge-chain.sh)"; }
  others_ok "$name" "$c"; rc=$?
  [ $rc = 2 ] && stop "CI did not finish (another workflow); STOPPING"
  [ $rc = 0 ] || stop "batch NOT green: another workflow failed; STOPPING"
  if [ -n "$model" ]; then
    echo "  changes what the model sees ($model): running the fluency gate"
    fluency_ok "$name" "$c"; rc=$?
    [ $rc = 2 ] && stop "CI did not finish (the fluency run); STOPPING"
    [ $rc = 0 ] || stop "fluency below ${FLUENCY_MIN}% or not passing; STOPPING"
  fi
  save_state green
}

# Whether the batch commit has main's tree: landing it would only put an empty
# commit on main and leave its PRs open (11-24: four empty "batch: #1188"
# commits, one per loop). batch-auto.sh unlabels the PRs of such a batch.
adds_nothing() {
  [ "$(git -C "$G" rev-parse "$c^{tree}")" = "$(git -C "$G" rev-parse "$base^{tree}")" ]
}

land() {  # PR numbers
  git -C "$G" fetch -q origin "$MAIN"
  [ "$(git -C "$G" rev-parse "origin/$MAIN")" = "$base" ] || stop "main moved during the batch; STOPPING"
  local i=0
  for p in "$@"; do
    [ "$(field $p headRefOid)" = "${heads[$i]}" ] || stop "#$p was pushed to during the batch; STOPPING"
    # A resume may come hours later: a PR closed or unlabelled since does not land.
    [ "$(field $p state)" = OPEN ] || stop "#$p is no longer open; STOPPING"
    gh pr view "$p" --repo "$R" --json labels --jq '.labels[].name' | grep -qx batch-ready \
      || stop "#$p is no longer batch-ready; STOPPING"
    i=$((i+1))
  done
  # compose() checks this too; here it is for a state saved before it did.
  # After the head checks: a PR pushed to since it was a no-op keeps its label.
  adds_nothing && stop "the batch adds nothing to main (its tree is main's); STOPPING"
  for p in "$@"; do
    pbase=$(field $p baseRefName)
    if [ "$pbase" != "$MAIN" ]; then
      gh pr edit $p --repo "$R" --base "$MAIN" >/dev/null && echo "  retargeted #$p from $pbase to $MAIN"
    fi
    gh pr ready $p --repo "$R" >/dev/null 2>&1
  done
  # A plain push only fast-forwards: it is refused if main moved.
  git -C "$G" push -q origin "$c:refs/heads/$MAIN" || stop "fast-forward of main refused; STOPPING"
  echo "  main fast-forwarded to the tested batch ${c:0:7}"
  finish "$@"
}

# Picks up the batch in $STATE after a stop. Prints the batch's PRs as "+ #N"
# lines with their heads, as a fresh run does, so batch-auto.sh reads the
# outcome the same way.
resume() {
  name=""; bpr=""
  [ -f "$STATE" ] || { echo "  no batch to resume; nothing to merge; STOPPING"; exit 0; }
  . "$STATE"
  # Checked before anything acts on them: stop's cleanup takes `name`.
  case "$name" in batch/?*) ;; *) name=""; stop "the resume state names no batch branch; STOPPING";; esac
  # The gate follows the branch CI ran on, whatever the state says.
  case "$name" in batch/noboot-*) noboot=1;; *) noboot="";; esac
  [[ "$c" =~ ^[0-9a-f]{40}$ && "$base" =~ ^[0-9a-f]{40}$ ]] || stop "the resume state is damaged; STOPPING"
  read -ra batch <<< "$prs"; read -ra heads <<< "$heads_s"; read -ra brs <<< "$brs_s"
  echo "== resuming batch $name ($phase) on main ${base:0:7}: ${batch[*]}"
  local i=0
  for p in "${batch[@]}"; do echo "  + #$p (${brs[$i]}) at ${heads[$i]}"; i=$((i+1)); done
  [ ${#batch[@]} -gt 0 ] && [ ${#heads[@]} = ${#batch[@]} ] || stop "the resume state is damaged; STOPPING"
  set -- "${batch[@]}"
  git -C "$G" fetch -q origin "$MAIN"
  # Stopped after the fast-forward: only the tidying is left.
  if git -C "$G" merge-base --is-ancestor "$c" "origin/$MAIN" 2>/dev/null; then
    echo "  main already fast-forwarded to the tested batch ${c:0:7}"
    finish "$@"; exit 0
  fi
  if [ "$phase" != green ]; then
    [ "$(git -C "$G" ls-remote origin "refs/heads/$name" | cut -f1)" = "$c" ] || stop "the batch branch $name is gone; STOPPING"
    [ -n "$bpr" ] || bpr=$(gh pr list --repo "$R" --head "$name" --state open --json number --jq '.[0].number // empty' 2>/dev/null)
    [ -n "$bpr" ] || stop "batch PR could not be created; STOPPING"
    # Stopped between the close and the reopen: the PR is still closed.
    if [ "$reopened" = closing ] || [ "$(field "$bpr" state)" = CLOSED ]; then
      echo "  batch PR #$bpr was left closed by a reopen that did not finish: reopening it"
      gh pr reopen "$bpr" --repo "$R" >/dev/null 2>&1 || stop "batch PR #$bpr could not be reopened; STOPPING"
      reopened=1; save_state pushed
    fi
    verify
  fi
  land "$@"
  exit 0
}

# A fresh batch: the PRs combined on main, the batch branch pushed and its
# draft PR open, recorded for a resume.
compose() {
  git -C "$G" fetch -q origin "$MAIN"
  base=$(git -C "$G" rev-parse "origin/$MAIN")
  name="batch/${noboot:+noboot-}$(date +%m%d-%H%M)"
  c=$base
  bpr=""
  skipped=" "
  model_heads=""
  echo "== batch $name on main ${base:0:7}: $*"
  for p in "$@"; do
    [ "$(field $p state)" = OPEN ] || { echo "  - #$p is not open; left out"; continue; }
    # A split re-runs halves from a list taken earlier; drop a PR unlabelled
    # since (11-05: #696 was unlabelled for a failing pkgrepo check mid-split).
    gh pr view "$p" --repo "$R" --json labels --jq '.labels[].name' | grep -qx batch-ready \
      || { echo "  - #$p is no longer batch-ready; left out"; continue; }
    br=$(field $p headRefName)
    pbase=$(field $p baseRefName)
    case "$skipped" in *" $pbase "*) echo "  - #$p is stacked on a left-out PR; left out"; skipped="$skipped$br "; continue;; esac
    git -C "$G" fetch -q origin "$br"
    head=$(git -C "$G" rev-parse "origin/$br")
    # A no-boot batch takes only a PR whose whole change from main is one the
    # boot jobs cannot see (noboot.sh); the rest keep their labels for a full one.
    if [ -n "$noboot" ] && ! (cd "$G" && bash "$KAI_SCRIPTS/noboot.sh" "origin/$MAIN" "$head" >/dev/null); then
      echo "  - #$p changes what the boot jobs check; left out of a no-boot batch"; skipped="$skipped$br "; continue
    fi
    # A PR that carries a model PR left out of this batch would land it unchecked.
    for mh in $model_heads; do
      if git -C "$G" merge-base --is-ancestor "$mh" "$head" 2>/dev/null; then
        echo "  - #$p contains a model PR left out of this batch; left out"; skipped="$skipped$br "; continue 2
      fi
    done
    # One PR that changes what the model sees per batch, so a fluency miss names
    # its PR without a split.
    if gh pr diff $p --repo "$R" --name-only | grep -qE "$MODEL_PATHS"; then
      if [ -n "$model" ]; then
        echo "  - #$p changes what the model sees, and so does$model; left out until the next batch"
        skipped="$skipped$br "; model_heads="$model_heads $head"
        continue
      fi
      is_model=1
    else
      is_model=""
    fi
    out=$(git -C "$G" -c attr.tree="$c" merge-tree --write-tree "$c" "$head")
    if [ $? -ne 0 ]; then
      echo "  - #$p conflicts with main or the batch so far; left out (needs a hand rebase):"
      echo "$out" | grep -E "^CONFLICT" | sed 's/^/      /'
      skipped="$skipped$br "
      continue
    fi
    t=$(echo "$out" | head -1)
    c=$(git -C "$G" commit-tree "$t" -p "$c" -p "$head" -m "batch: #$p ($br)")
    [ -n "$is_model" ] && model="$model #$p"
    batch+=("$p")
    heads+=("$head")
    brs+=("$br")
    # The head goes in the line: batch-auto.sh keeps the label of a PR that
    # fails alone if the lane pushed to it since.
    echo "  + #$p ($br) at $head"
  done
  [ ${#batch[@]} -gt 0 ] || { echo "  nothing to merge; STOPPING"; exit 0; }
  set -- "${batch[@]}"
  # Before the push: a no-op batch costs no CI or fluency run.
  adds_nothing && { echo "  the batch adds nothing to main (its tree is main's); STOPPING"; exit 0; }
  # Each PR was judged on its own tree; the combined commit is what CI judges.
  # One that needs the boot jobs (main gained an include_str! of a PR's doc
  # since it branched) goes as a full batch rather than failing CI's check.
  if [ -n "$noboot" ] && ! (cd "$G" && bash "$KAI_SCRIPTS/noboot.sh" "$base" "$c" >/dev/null); then
    echo "  the combined commit needs the boot jobs: running as a full batch"
    noboot=""
    name="batch/$(date +%m%d-%H%M)"
  fi

  git -C "$G" push -q origin "$c:refs/heads/$name" || { echo "  push failed; STOPPING"; exit 0; }
  save_state pushed
  # CI runs only on the PR, so a failed create (GitHub 5xx, 10-30) must not leave
  # wait_ci polling for three hours: retry, then stop.
  for try in 1 2 3; do
    bpr=$(gh pr create --repo "$R" --draft --base "$MAIN" --head "$name" \
          --title "batch CI: $* (not for merge)" \
          --body "CI for a merge batch: the listed PRs combined on current main. It is closed once the batch is merged or fails." \
          | grep -oE '[0-9]+$')
    [ -n "$bpr" ] && break
    bpr=$(gh pr list --repo "$R" --head "$name" --state open --json number --jq '.[0].number // empty' 2>/dev/null)
    [ -n "$bpr" ] && break
    sleep 60
  done
  [ -n "$bpr" ] || stop "batch PR could not be created; STOPPING"
  save_state pushed
  # The fluency gate starts with CI, not after it (27 minutes saved on the
  # 12-PR batch of 11-19), and is read after the gates as before. It runs on
  # this batch's own branch, so a stop's cleanup cancels it with CI's runs;
  # a lane's runs are never touched. If the dispatch fails, fluency_ok
  # dispatches it after the gates, as it used to.
  if [ -n "$model" ] && gh workflow run fluency-model.yml --repo "$R" --ref "$name" >/dev/null; then
    fluency=dispatched; save_state pushed
    # Not "changes what the model sees (...)": batch-auto counts that line.
    echo "  fluency gate dispatched with CI, for$model"
  fi
}

# Everything runs from here, once bash has read the whole file: a pull that
# rewrites this script while a batch waits on CI cannot change what runs.
main() {
  # batch-auto.sh waits while this names a live process.
  echo $$ > "$S/batch-ff.pid"
  trap 'rm -f "$S/batch-ff.pid"' EXIT
  batch=(); heads=(); brs=()
  model=""; rerun=""; fluency=""; noboot=""; reopened=""; rerun_wfs=""; red_wfs=""
  [ "$1" = --resume ] && resume
  # `--noboot`: a batch of PRs the boot jobs cannot see, gated on lint alone.
  [ "$1" = --noboot ] && { noboot=1; shift; }
  compose "$@"
  set -- "${batch[@]}"
  verify
  land "$@"
}

main "$@"; exit
