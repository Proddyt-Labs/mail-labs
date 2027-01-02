#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Tries secret-scan.sh on repositories made here, with a made-up key: a secret a change adds is
# found whatever git takes the file for, and one that was there before is a warning.
#
#   packaging/ci/secret-scan-tests.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
# (In two pieces, so that this file has no key in it.)
key="ghp""_a8Kd03mZq7Lw2Xc9Vb4Nt6Rj1Hs5Fy0GpUeT"

commit() { git add -A && git commit -qm "$1"; }
plain() { echo "token = $key" >"$1"; }

# What a case has before the change, or what its change does.
make() {
  case "$1" in
    clean) ;;
    more) echo more >>readme ;;
    binary) echo '*.dat binary' >.gitattributes ;;
    leaked) plain old.txt ;;
    leaked-binary) make binary; plain old.dat ;;
    text) plain new.txt ;;
    data) plain new.dat ;;
    attribute) make binary; plain new.dat ;;
    no-diff) echo '*.txt -diff' >.gitattributes; plain new.txt ;;
    nul) printf 'token = %s\n\0\n' "$key" >new.txt ;;
    *) echo "no case $1" >&2; exit 2 ;;
  esac
}

failed=0
# try <passes|warns|fails> <before> <change>: as on a pull request, whose merge commit is looked at.
try() {
  local want="$1" at="$work/$2-$3" mode got out
  mkdir "$at"
  cd "$at"
  git init -q -b main .
  cp "$here/../../.gitleaks.toml" .
  echo hello >readme
  make "$2"
  commit before
  git switch -qc change
  make "$3"
  commit change
  git switch -q main
  git merge -q --no-ff -m merge change
  for mode in dir git; do
    got=fails
    if out="$("$here/secret-scan.sh" "$mode" HEAD^1 2>&1)"; then
      got=passes
      [[ "$out" != *"a secret that was there before this change"* ]] || got=warns
    fi
    if [[ "$got" == "$want" ]]; then
      echo "ok $mode: before $2, change $3: $got"
    else
      echo "::error::secret-scan.sh $mode: before $2, change $3: $got, not $want"
      failed=1
    fi
  done
}

try passes clean more
try warns leaked more
try warns leaked-binary more
try fails clean text
try fails binary data
try fails clean attribute
try fails clean no-diff
try fails clean nul
try fails leaked nul

# The whole history (the weekly run): a secret that was in a binary file and is gone from the tree.
cd "$work/binary-data"
git rm -q new.dat
commit gone
if "$here/secret-scan.sh" git >/dev/null 2>&1; then
  echo "::error::secret-scan.sh git: a secret in the history of a binary file wasn't found"
  failed=1
else
  echo "ok git, no base: a secret in the history of a binary file"
fi
exit "$failed"
