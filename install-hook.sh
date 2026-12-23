#!/usr/bin/env bash
# install-hook.sh — install the commitward commit-msg hook into a git repo.
#
# Usage: install-hook.sh [--strict] [hooks-dir]
#
# --strict installs a hook that blocks the commit unless commitward runs and allows it.
#
# Idempotent: re-running in the same mode is a no-op (the hook is rewritten to the same bytes).
# Safe: EVERY pre-existing FOREIGN commit-msg hook is backed up before being replaced —
# to `commit-msg.pre-commitward`, or to `commit-msg.pre-commitward.<n>` when that name is
# taken. The message names the file actually written.
#
# Hooks dir resolution (in order): first non-option arg, then $COMMITWARD_HOOKS_DIR,
# then the repo-local hooks dir `$(git rev-parse --git-dir)/hooks`. It deliberately
# does NOT resolve `core.hooksPath` (which `git rev-parse --git-path hooks` would),
# so running it inside a repo that inherits a *global* hooks path can never clobber
# that global hook — a non-local target must be named explicitly.
set -euo pipefail

MARKER="managed-by: commitward"

strict=0
dir_arg=""
for arg in "$@"; do
    case "$arg" in
        --strict) strict=1 ;;
        -*)
            echo "commitward: unknown option '$arg' (usage: install-hook.sh [--strict] [hooks-dir])" >&2
            exit 64
            ;;
        *) dir_arg="${dir_arg:-$arg}" ;;
    esac
done

hooks_dir="${dir_arg:-${COMMITWARD_HOOKS_DIR:-}}"
warn_hooks_path=0
if [ -z "$hooks_dir" ]; then
    hooks_dir="$(git rev-parse --git-dir)/hooks"
    warn_hooks_path=1
fi
mkdir -p "$hooks_dir"
hook="$hooks_dir/commit-msg"

# If core.hooksPath points SOMEWHERE ELSE, git ignores the dir we install into — warn so
# the operator is not surprised by an inert hook, and name the real dir.
#
# SET is not DIFFERENT (commitward#23). The condition was `[ -n "$configured" ]`, so a repo
# whose core.hooksPath is `.git/hooks` — the very directory being installed into — got
# "git will NOT run the repo-local hook being installed" about a hook git does run, and a
# remedy prescribing the path already in use. Both paths are resolved before comparing, so
# it is directories being compared and not spellings; git resolves a relative hooksPath
# from the top level, and so does this.
if [ "$warn_hooks_path" = 1 ]; then
    configured="$(git config --get core.hooksPath || true)"
    if [ -n "$configured" ]; then
        case "$configured" in
            /*) configured_abs="$configured" ;;
            *)  configured_abs="$(git rev-parse --show-toplevel)/$configured" ;;
        esac
        configured_real="$(cd "$configured_abs" 2>/dev/null && pwd -P || printf '%s' "$configured_abs")"
        hooks_real="$(cd "$hooks_dir" && pwd -P)"
        if [ "$configured_real" != "$hooks_real" ]; then
            echo "commitward: WARNING core.hooksPath is set to '$configured'; git will NOT run" >&2
            echo "commitward: the repo-local hook being installed. To install into that path" >&2
            flag=""
            if [ "$strict" = 1 ]; then flag="--strict "; fi
            echo "commitward: instead, re-run: install-hook.sh $flag'$configured'" >&2
        fi
    fi
fi

# Back up EVERY pre-existing foreign hook (never our own marker file, and never over an
# existing backup — rotate instead).
#
# This used to be `[ -e "$hook.pre-commitward" ] || cp …`, which skipped the copy once a
# backup existed while still setting `replaced_foreign`, still overwriting the hook, and
# still reporting success. So the SECOND foreign hook the installer ever replaced in a repo
# was destroyed with no copy kept, and the message named a path holding the FIRST one —
# the single thing that would have stopped the operator noticing (commitward#31).
#
# `.git/hooks/` is not under version control. There is nothing to recover it from.
#
# Reached by any ordinary sequence where something writes `commit-msg` after commitward has
# been installed once and the installer is re-run: husky, pre-commit, lefthook, commitlint,
# or a person.
replaced_foreign=0
backup=""
if [ -e "$hook" ] && ! grep -q "$MARKER" "$hook" 2>/dev/null; then
    backup="$hook.pre-commitward"
    if [ -e "$backup" ]; then
        # Rotate rather than refuse: an installer that stops working because a backup exists
        # is one people work around with `rm`, which is the loss this prevents.
        n=1
        while [ -e "$hook.pre-commitward.$n" ]; do
            n=$((n + 1))
        done
        backup="$hook.pre-commitward.$n"
    fi
    cp "$hook" "$backup"
    replaced_foreign=1
fi

# Write atomically (temp file + mv) so an interrupted install can never leave a
# half-written, unparseable hook — git would treat that as a blocking failure,
# violating the default hook's fail-open guarantee.
tmp="$(mktemp "$hooks_dir/.commit-msg.XXXXXX")"
if [ "$strict" = 1 ]; then
    cat > "$tmp" <<'HOOK'
#!/usr/bin/env bash
# managed-by: commitward
# commitward HITL commit-msg hook, strict mode. The commit proceeds only when commitward
# exits 0 or 1; a missing binary or any other status blocks it. Disable with
# COMMITWARD_HITL=off. Acknowledge a fire with a `HITL-ACK: <name> <reason>`
# trailer in the commit message.
[ "${COMMITWARD_HITL:-on}" = "off" ] && exit 0
bin="$(command -v commitward 2>/dev/null || true)"
if [ -z "$bin" ]; then
    echo "commitward: BLOCKED (--strict): commitward is not on PATH — install it, or set COMMITWARD_HITL=off for one commit" >&2
    exit 2
fi
status=0
"$bin" --strict --cached --commit-msg-file "$1" || status=$?
case "$status" in
    0 | 1) exit 0 ;;
    2) exit 2 ;;
esac
echo "commitward: BLOCKED (--strict): commitward exited $status — fix or upgrade it, or set COMMITWARD_HITL=off for one commit" >&2
exit 2
HOOK
else
    cat > "$tmp" <<'HOOK'
#!/usr/bin/env bash
# managed-by: commitward
# commitward HITL commit-msg hook. Fail-open by design: any problem (missing
# binary, git error, unreadable registry) allows the commit; it blocks only on a
# deliberate exit 2 — a fired, unacknowledged checkpoint. Disable with
# COMMITWARD_HITL=off. Acknowledge a fire with a `HITL-ACK: <name> <reason>`
# trailer in the commit message.
[ "${COMMITWARD_HITL:-on}" = "off" ] && exit 0
bin="$(command -v commitward 2>/dev/null || true)"
[ -z "$bin" ] && exit 0
"$bin" --cached --commit-msg-file "$1"
[ "$?" = "2" ] && exit 2
exit 0
HOOK
fi
chmod +x "$tmp"
mv "$tmp" "$hook"
echo "commitward: installed commit-msg hook at $hook"

# Say what just happened, at the one moment the operator can act on it (commitward#23).
# Both facts were known here and neither was reported: the install printed one
# unconditional success line while the repo went from one enforced commit-msg policy to
# none.

# The backup is a file, not a chain — nothing ever executes it again. Chaining a foreign
# hook is its own hazard and is deliberately not done; what is not deliberate is the
# operator finding out from a dot-file in .git/hooks.
if [ "$replaced_foreign" = 1 ]; then
    # `$backup`, not a hard-coded `.pre-commitward`: after a rotation those are different
    # files, and naming the wrong one is worse than naming none.
    echo "commitward: replaced an existing commit-msg hook; the previous one is saved at" >&2
    echo "commitward: $backup and will NO LONGER RUN — re-wire it yourself if" >&2
    echo "commitward: its policy still applies" >&2
fi

# The hook's own lookup, evaluated at install time. Exit stays 0: the installer must not
# require the binary, only say what the hook does without it.
if ! command -v commitward >/dev/null 2>&1; then
    effect="ALLOW"
    if [ "$strict" = 1 ]; then effect="BLOCK"; fi
    echo "commitward: NOTE commitward is not on PATH, so this hook will $effect EVERY COMMIT" >&2
    echo "commitward: until you install it:  brew install Barnett-Studios/tap/commitward  |  cargo install commitward" >&2
fi
