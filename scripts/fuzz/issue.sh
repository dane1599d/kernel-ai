#!/usr/bin/env bash
# Says in one GitHub issue which fuzz targets failed in this run: a comment on
# the issue an earlier run opened if it is still open, else a new one. The
# repository is public and a crash may be a security hole, so the issue names
# the targets and links the run, and never holds an input or a report.
# fuzz.yml's `report` job runs it on Actions, with GH_TOKEN and GH_REPO.
# scripts/fuzz/test.sh checks it in CI.   (needs gh, whose --jq needs no jq)
set -euo pipefail
title="Fuzz: a target failed"

# Only a target's own characters leave a job's name.
targets=$(gh api --paginate \
  "repos/$GH_REPO/actions/runs/$GITHUB_RUN_ID/attempts/$GITHUB_RUN_ATTEMPT/jobs?per_page=100" \
  --jq '.jobs[] | select(.conclusion == "failure") | .name
        | capture("^libFuzzer (?<t>[a-z0-9_]+) \\(").t | "- `\(.)`"')
# Anyone may open an issue here, so only the bot's own counts as an earlier run's.
open=$(gh api "repos/$GH_REPO/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100" \
  --jq "[.[] | select(.title == \"$title\")][0].number // empty")

body="Failed in $GITHUB_SERVER_URL/$GH_REPO/actions/runs/$GITHUB_RUN_ID:

${targets:-- no target: the run failed before they started}

The input and the report are in that run's \`fuzz-crashes-\` artifacts for 14 days. A crash may be a security hole and this repository is public: write neither of them here."

if [ -n "$open" ]; then
  gh issue comment "$open" --body-file - <<<"$body"
else
  gh issue create --title "$title" --body-file - <<<"$body"
fi
