#!/usr/bin/env bash
# Check the commit behind the tag, including annotated tags.
set -euo pipefail
repo=${GITHUB_REPOSITORY:?set GITHUB_REPOSITORY}
sha=$(git rev-parse HEAD)
run=$(gh api "repos/$repo/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=$sha" \
  --jq '.workflow_runs | max_by(.id) | select(.conclusion == "success") | .id')
if [[ ! "$run" =~ ^[0-9]+$ ]]; then
  echo "No successful main CI run for $sha" >&2
  exit 1
fi
passed=$(gh api "repos/$repo/actions/runs/$run/jobs?filter=latest&per_page=100" \
  --jq '.jobs[] | select(.conclusion == "success") | .name')
for job in Format "Check, Clippy & Test ("{ubuntu,macos,windows}"-latest)"; do
  if ! grep -Fxq "$job" <<<"$passed"; then
    echo "Missing successful job $job in CI run $run" >&2
    exit 1
  fi
done
echo "Verified main CI run $run for $sha"
