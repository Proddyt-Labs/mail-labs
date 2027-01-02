#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Looks for secrets with gitleaks: in the files here (`dir`) or in every commit (`git`).
#
#   packaging/ci/secret-scan.sh dir|git [<base>]
#
# With a base, only a secret the change adds fails it; one that was there before is a warning.
# (Without one, as in the weekly run, any secret fails.)
#
# With a base, a change is held to the base's exceptions as well as its own: an exception is merged
# first, and what needs it comes in a later change. That holds for .gitleaks.toml alone. A pull request
# runs its own copy of this script and of the workflow, so one that edits those (or the list) can still
# pass what it shouldn't: whoever reviews it has to look.
#
# secret-scan-tests.sh tries this script.
set -euo pipefail

mode="${1:-}"
base="${2:-}"
[[ "$mode" == dir || "$mode" == git ]] || { echo "usage: secret-scan.sh dir|git [<base>]" >&2; exit 2; }

# Exceptions live in .gitleaks.toml alone: not in a comment beside a secret, nor in a list of
# findings to skip.
if [[ -e .gitleaksignore ]]; then
  echo "::error::.gitleaksignore: use .gitleaks.toml"
  exit 1
fi

# 3 is a secret found; anything else that isn't 0 is the scan going wrong.
leaks() { gitleaks "$1" . --config "$2" --ignore-gitleaks-allow --redact --no-banner --exit-code 3 "${@:3}"; }

scan() {
  local rules="$1" found=0
  # (--text: git shows no content for a file it takes for binary, by .gitattributes or a NUL byte.)
  local all=()
  [[ "$mode" == dir ]] || all=(--log-opts="--text --full-history --all")
  leaks "$mode" "$rules" "${all[@]}" || found=$?
  [[ "$found" == 3 && -n "$base" ]] || return "$found"
  # Is it this change's? What isn't committed can't be told apart, so it counts as the change's.
  [[ -z "$(git status --porcelain)" ]] || return 3
  echo "looking at what the change adds alone:"
  # The change as a whole (of a pull request's merge commit, what it brings to the base).
  leaks git "$rules" --log-opts="--text -m --first-parent $base..HEAD" || return $?
  # And each of its commits, where the history is looked at.
  [[ "$mode" == dir ]] || leaks git "$rules" --log-opts="--text $base..HEAD" || return $?
  echo "::warning::a secret that was there before this change (above): it doesn't block it, but has to be dealt with"
}

if [[ -n "$base" ]]; then
  git rev-parse --quiet --verify "$base^{commit}" >/dev/null || { echo "::error::no commit $base to compare with"; exit 1; }
fi

failed=0
scan .gitleaks.toml || failed=1

if [[ -n "$base" ]]; then
  if [[ -z "$(git ls-tree "$base" -- .gitleaks.toml)" ]]; then
    echo "::warning file=.gitleaks.toml::the base has no list of exceptions: check each one before merging"
  elif ! git diff --quiet "$base" -- .gitleaks.toml; then
    echo "::warning file=.gitleaks.toml::this change edits what the secret scan passes over: check each exception before merging"
    rules="$(mktemp)"
    trap 'rm -f "$rules"' EXIT
    git show "$base:.gitleaks.toml" >"$rules"
    scan "$rules" || { echo "::error::a secret by the base's exceptions: merge a new exception before what needs it"; failed=1; }
  fi
fi
exit "$failed"
