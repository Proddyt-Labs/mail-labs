#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# The release gate (docs/releasing.md): the first step of every job that holds signing material,
# and of release.yml's `version` job. It stops the job unless the run is a release started by hand
# (workflow_dispatch, kind=release) on main by someone on the allow-list below, and was not re-run
# by anyone else. `cargo xtask workflows` checks that every such job runs it first, with no `if:`.
#
#   SIGN=false   the job signs nothing (an unsigned test build): it goes on, and says so. Anything
#                else, or nothing, means the run is checked.
#   KIND         the run's `kind` input (github.event.inputs.kind).
#
# The runner gives GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_ACTOR (who started the run) and
# GITHUB_TRIGGERING_ACTOR (who started this attempt: a re-run's).
set -euo pipefail

# Who may start a release run, in lower case: GitHub logins are compared without regard to case
# (GITHUB_ACTOR carries the account's own spelling, `Jeremy8776`). A change here is a change to who
# can sign: it is reviewed as one, and the `release` environment's required reviewers (the
# boundary GitHub itself enforces, docs/releasing.md) are changed to match.
allowed=(benandez james-chapman jeremy8776)

die() {
  echo "::error::$*" >&2
  exit 1
}

if [[ "${SIGN-}" == false ]]; then
  echo "not signing: an unsigned build, nothing to gate"
  exit 0
fi

[[ "${GITHUB_EVENT_NAME-}" == workflow_dispatch ]] ||
  die "a release is started by hand (workflow_dispatch), not by ${GITHUB_EVENT_NAME:-nothing}"
[[ "${GITHUB_REF-}" == refs/heads/main ]] ||
  die "a release is built from main, not ${GITHUB_REF:-nothing}"
[[ "${KIND-}" == release ]] ||
  die "this run's kind is '${KIND-}': only kind=release signs"

on_list() {
  # Not ${1,,}: the macOS runner's bash is 3.2 (`cargo xtask workflows` checks).
  local who a
  who="$(printf '%s' "$1" | LC_ALL=C tr '[:upper:]' '[:lower:]')"
  for a in "${allowed[@]}"; do
    [[ "$who" == "$a" ]] && return 0
  done
  return 1
}
on_list "${GITHUB_ACTOR-}" ||
  die "'${GITHUB_ACTOR-}' started this run and is not on the release allow-list (packaging/ci/release-gate.sh)"
on_list "${GITHUB_TRIGGERING_ACTOR-}" ||
  die "'${GITHUB_TRIGGERING_ACTOR-}' re-ran this run and is not on the release allow-list (packaging/ci/release-gate.sh)"

echo "a release run on main, started by $GITHUB_ACTOR (this attempt by $GITHUB_TRIGGERING_ACTOR)"
