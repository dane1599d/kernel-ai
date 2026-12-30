# Sourced by run.sh: batch-auto.sh callers whose label edit fails. Each keeps
# the label, says so instead of claiming it was removed, and the second failure
# in a row for the PR stops the batcher.

echo "== batch-auto.sh: a conflict leaves the label on when the edit fails"
setup
for n in 1 2 3 4 5 7; do : > "$T/prs/$n/labels"; done
mkpr 9 feat/z main base.txt
git -C "$T/work" checkout -q -B gone origin/main && git -C "$T/work" rm -q base.txt && git -C "$T/work" commit -qm "rm base" && git -C "$T/work" push -q origin HEAD:main
git -C "$T/work" fetch -q origin && git -C "$T/work" checkout -q --detach origin/main
: > "$T/edit-fails"
auto_until "stopping the batcher"
L="$T/state/batch-auto.log"; rm -f "$T/edit-fails"
check "label kept, not claimed removed"       'grep -q "#9: label kept" "$L" && ! grep -q "#9 left out: conflicts" "$L" && [ -s "$T/prs/9/labels" ]'
check "the second in a row stops the batcher" 'grep -q "#9: the label stays on twice in a row" "$L"'

echo "== batch-auto.sh: a fluency failure leaves the label on when the edit fails"
setup
printf 'fluency: 40/50 first try (80%%), 42/50 after one repair (84%%)\nthe fluency gate fails\n' > "$T/fluency.log"
: > "$T/edit-fails"
auto_until "#2: the label stays on twice in a row"
L="$T/state/batch-auto.log"; rm -f "$T/edit-fails"
check "label kept, not claimed removed"       'grep -q "#2: label kept" "$L" && ! grep -q "#2 failed the fluency gate" "$L" && [ -s "$T/prs/2/labels" ]'

echo "== batch-auto.sh: a failure alone leaves the label on when the edit fails"
setup
: > "$T/edit-fails"
CI_RESULT=cancelled auto_wait "#1: the label stays on twice in a row"
rm -f "$T/edit-fails"
check "label kept, not claimed removed"       'grep -q "#1: label kept" "$L" && ! grep -q "#1 failed alone: " "$L" && [ -s "$T/prs/1/labels" ]'
check "the second in a row stops the batcher" 'grep -q "#1: the label stays on twice in a row" "$L"'

echo "== batch-auto.sh: a removed label clears the count"
setup
CI_RESULT=cancelled auto_wait "failed alone"
check "unlabelled, the count file gone"       '[ ! -s "$T/prs/1/labels" ] && [ ! -e "$T/state/unlabel-fail-1" ]'

echo "== batch-auto.sh: a head already on main leaves the label on when the edit fails"
setup; carried
for n in 2 3 4 5 7; do : > "$T/prs/$n/labels"; done
: > "$T/edit-fails"
auto_wait "#8: the label stays on twice in a row"
rm -f "$T/edit-fails"
check "label kept, not claimed removed"       'grep -q "#8: label kept" "$L" && ! grep -q "#8 left out: its head" "$L" && [ -s "$T/prs/8/labels" ]'

echo "== batch-auto.sh: a no-op batch leaves the label on when the edit fails"
setup; twin
: > "$T/edit-fails"
auto_wait "#8: the label stays on twice in a row"
rm -f "$T/edit-fails"
check "label kept, not claimed removed"       'grep -q "#8: label kept" "$L" && ! grep -q "#8 left out: its batch adds nothing" "$L" && [ -s "$T/prs/8/labels" ]'

echo "== batch-auto.sh: a merge clears the PR's count of failed unlabels"
setup; carried
for n in 2 3 4 5 7 8; do : > "$T/prs/$n/labels"; done
mkdir -p "$T/state"; echo 1 > "$T/state/unlabel-fail-1"
auto_wait "#1 merged"
check "the marker is gone"                    '[ ! -e "$T/state/unlabel-fail-1" ]'
