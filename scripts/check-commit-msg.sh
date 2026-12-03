#!/usr/bin/env bash
# Checks that a commit message (or PR title) follows Conventional Commits:
#   <type>[(<scope>)][!]: <description>
# Usage: check-commit-msg.sh <file>      (as a commit-msg hook)
#        check-commit-msg.sh -m "<text>" (for a single message, e.g. a PR title)
# Only the first line is checked. Git's own "Merge …" and "Revert …" subjects are allowed;
# fixup!/squash! commits are allowed locally but not in CI, where they must be squashed.
set -euo pipefail

if [ "${1:-}" = "-m" ]; then
  msg="${2:-}"
else
  msg="$(cat "${1:?usage: check-commit-msg.sh <file> | -m <message>}")"
fi
# First line that is not a comment (git adds "#" lines to the editor template).
subject="$(printf '%s\n' "$msg" | grep -v '^#' | head -n1)"

types='feat|fix|perf|refactor|docs|test|build|ci|chore|style|revert'
pattern="^(${types})(\([a-z0-9._/-]+\))?!?: [^ ].*$"

if [[ "$subject" =~ ^(Merge|Revert)\  ]]; then
  exit 0
fi
if [[ -z "${CI:-}" && "$subject" =~ ^(fixup|squash|amend)!\  ]]; then
  exit 0
fi
if [[ "$subject" =~ $pattern ]]; then
  if [ "${#subject}" -gt 100 ]; then
    echo "error: the subject is ${#subject} characters long; keep it at 100 or less:" >&2
    echo "  $subject" >&2
    exit 1
  fi
  exit 0
fi

cat >&2 <<MSG
error: not a Conventional Commit:
  $subject

Expected: <type>[(<scope>)][!]: <description>
  types: ${types//|/, }
  e.g.   feat(editor): add a highlighter tool
         fix(upload): retry Imgur uploads after a token refresh
         docs: explain the release process
See CONTRIBUTING.md.
MSG
exit 1
