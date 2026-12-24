# commitward — Contract

commitward is a **Policy Gate** component: it turns a high-stakes action (a commit
touching a guarded change) into an allow / human-sign-off decision. This document is the
stable interface. Three front doors wrap **one** core library; all three obey the same
fail-open guarantee.

## The fail-open guarantee (non-negotiable)

> By default, an absent, broken, or misconfigured commitward **degrades**, it never blocks. The
> only outcome that blocks a commit is a *deliberate* fired-and-unacknowledged checkpoint
> (exit 2). Every infrastructure failure — missing binary, missing/unreadable/malformed
> registry, git not present, unknown base ref, malformed diff — resolves to **exit 0**
> (allow), emitting a diagnostic to stderr rather than failing silently.

This is deliberate: correctness never depends on the gate being present or healthy.

**One opt-in exception: `--strict`.** With the flag, a check that could not run blocks: exit 2 and
one stderr line, `commitward: BLOCKED (--strict): <reason>`. It blocks on exactly these:

1. a global or repo registry file that exists but cannot be read or parsed (a dangling symlink
   counts);
2. a registry named with `--registry`, `$COMMITWARD_REGISTRY` or `--repo-registry` that does not
   exist;
3. a merged registry that does not compile;
4. a failed `git diff --name-status` (not a repository, unknown base ref, git missing);
5. added lines that could not be read: a failed `git diff --unified=0`, or files git treats as
   binary beyond the 32 MiB that are read;
6. a compiled `checkpoint_removed` guard whose base ref does not resolve to a commit;
7. an empty `--base`.

It still allows: an absent registry at a default location (the compiled-in baseline, or no repo
rules); `--cached` in a repository with no commits yet; and everything under
`COMMITWARD_HITL=off`. The `gate` subcommand takes no flags and is unaffected. A `HITL-ACK:` line
never lifts a strict block, because the check did not run.

`install-hook.sh --strict` adds one rule in the hook itself: it also blocks (exit 2) when the
binary is missing or ends with anything other than 0 or 1, a signal included.

**Fail-open is not fail-silent.** A gate that cannot evaluate must say so; a check that did not run
must never be reported as a check that passed. Concretely (commitward#7):

- The **CLI** keeps exit 0 on a malformed registry, with a stderr diagnostic — unchanged.
- The **`gate` envelope** returns `status: "error"` and a non-zero exit when a *supplied* registry
  will not parse. Under ADR-0052 that tells the consumer "do not trust this result, fall back to
  your in-process path", so the system still fails open — audibly at both layers rather than
  silently at one. An **absent** registry remains an empty set: supplying nothing is a
  configuration choice, supplying something unparseable is a defect.
- Every `ok` envelope carries `body.warnings`, naming the guards that could not run — for the
  **change** inputs as well as the registry ones (commitward#20). A request that omits `diff`
  cannot fire any content-mode checkpoint, and one that omits `name_status` cannot fire **any
  checkpoint at all** — content and semantic modes both read the changed-file list before they
  read anything else. Both used to return `fired: []`, `exit_class: 0` and warn only about the
  registry, which is a clean pass for a change the gate never saw. A request carrying neither
  gets its own line, because "nothing was evaluated" is a different statement from "guard X could
  not run".

  Each warning names the checkpoints the **missing input** actually silences, derived from what
  each mode consumes rather than from the request field that shares the mode's name. The first
  implementation paired `diff`↔content and `name_status`↔path, so a request with `diff` and no
  `name_status` named one silenced checkpoint while omitting another that was equally silenced —
  a list authoritative enough to be trusted, and wrong. The checkpoints are **named**, not
  counted, and the warning is conditional on such a checkpoint actually being compiled, so a
  registry that declares no content checkpoints is not warned about added lines. Behaviour is
  unchanged: `exit_class` and the fail-open posture are exactly what they were.
- `checkpoint_removed` can only recognise a registry by its path — the `checkpoints.yaml`
  suffix, or a path the caller names. The `gate` envelope had no field for the latter at all
  (commitward#24): `detect_with_registry_paths`'s registry-path parameter, which the native
  CLI already feeds from `--registry`/`--repo-registry`, was unreachable from this front
  door, so a registry under any other name — `.commitward/checkpoints.yaml`'s own
  conventional alternate spelling included — defeated `checkpoint_removed`, `gate-self-mod`,
  and the compiled-in anchor alike, with `exit_class: 0` and no warning. `gate` now accepts
  `global_registry_path`/`repo_registry_path`.

  The warning for "this registry cannot be verified" is deliberately NOT diff-based. A first
  cut asked "did a changed path look like a registry" — true on every ordinary commit's
  *negation* (nothing looks like a registry, so the warning fired on every commit that was
  not about the registry at all) and false exactly when a decoy file matching the
  `checkpoints.yaml` suffix happened to be touched too, silencing the warning while a real
  deletion in the actually-named registry went unreported. `body.guard_unverified` instead
  asks a purely structural question with no diff involved — but the two front doors answer
  it differently, because they have different information available:

  - **`gate`** warns whenever a side the caller EXPLICITLY named a custom path for
    (`global_registry_path`/`repo_registry_path`) has no base content present
    (`base_global_registry_yaml`/`base_repo_registry_yaml`). The envelope has no way to
    fetch base content itself — the caller either supplies it or doesn't — so `gate`
    cannot tell "the caller omitted it by mistake" from "the registry genuinely has no
    base version"; it treats both as unverifiable, on the assumption that when nothing
    more can be asked, a gap is safer treated as a possible caller bug than waved through.
  - **The native CLI's `run()`** always attempts to fetch base content itself
    (`git show <ref>:<path>`) once the base ref resolves, so it can tell the two states
    apart and does: an ABSENT file at a resolving ref is a determined answer (zero
    checkpoints there, the ordinary state of a commit that first adopts a registry), not
    an unverifiable one — `checkpoint_removed`'s own correctness is unaffected either way
    (removal detection is a name-set diff, independent of this warning). A path OUTSIDE
    the repo tree (an installed `$COMMITWARD_REGISTRY` baseline, say) is not flagged
    either: `git show` can never address it at any ref, but that is a property of the
    registry's LOCATION, not of any one commit — no commit's diff could ever make it
    checkable, so there is nothing a per-commit warning would be telling the operator to
    go fix. `run()`'s `guard_unverified` is consequently always `false` today; it is
    computed and exposed via `--format json` for parity with `gate`'s structured field,
    and so a future state that genuinely cannot be verified has somewhere to report it.

  An ordinary commit that never names a custom path never reaches either check at all.
  Both front doors share one function, `unverifiable_registry_warning`, for the actual
  named-and-not-found decision, so a future change to ITS logic cannot drift between them
  — but each front door answers "not found" from its own, different notion of what that
  means, as above.

**The default registry carries self-protection, with a documented residual.** The shipped
`checkpoints.yaml` carries `gate-self-mod` (path) and `checkpoint-removed` (semantic), so removing
*a* checkpoint and exercising what it guarded in the same commit fires two independent guards rather
than nothing.

Those two entries do not survive removal of themselves — they live in the file they guard, and
`checkpoint-removed` additionally needs base checkpoint names, so with no resolvable base ref it
cannot fire at all. A registry cannot be the sole thing that protects the registry.

**It now says so instead of passing quietly (commitward#4, PR #12, released in v0.3.1).** Two states were being conflated. An
unresolvable base ref — a shallow clone, an unknown base, a repository with no commits — means the
guard *did not run*; a base ref that resolves to a commit with no registry means it ran and found
nothing to have been removed. Only the first is `base_checkpoint_names: None`, and only the first
warns. The CLI used to turn a failed lookup into an empty set and pass `Some(&[])`, so an
un-runnable guard was indistinguishable from a clean one — the fail-*silent* direction, at the one
front door the `gate` envelope's `body.warnings` did not cover. The CLI's `--format json` now
carries the same `warnings` array, and the warning is conditional on a `checkpoint_removed` entry
actually being compiled: on a registry that declares none, nothing was disabled, and a warning on
the ordinary path is one operators learn to skip. **Both the unresolvable-base warning and the
`--format json` `warnings` array are PR #12 (commitward#4) — on `main`, not in published v0.3.0**;
`commitward --registry good.yaml --base no/such/ref --format json` on v0.3.0 returns
`{"acked": [], "fired": [], "unacked": []}` with empty stderr and exit 0 — a genuinely silent
fail-open, the one shape this guarantee says must not happen (commitward#33).

**A registry is recognised by the paths in play, not only by its filename.** `checkpoint-removed`
requires the change to touch a registry, and the library's default test is the `checkpoints.yaml`
suffix. A registry located by `$COMMITWARD_REGISTRY` or `--registry` may be named anything, so
editing it to delete a checkpoint used to be invisible — the same blind spot recorded below for
`gate-self-mod`, but with no operator escape because the test was hard-coded. The CLI now names its
registries via `detect_with_registry_paths`, additively to the suffix rule. The CLI also unions base
names from **both** registries; it previously read only the repo one, so a checkpoint removed from
the global registry was caught by the `gate` envelope and not by the CLI.

**So one checkpoint is not in the registry.** `compile()` merges `anchor_checkpoints()` —
`anchor-gate-integrity`, compiled into the binary — into *every* registry, including an empty one,
and applies it last so a same-named on-disk entry cannot shadow it. It watches the gate's own files
(`checkpoints.yaml` at any depth, `.commitward/checkpoints.yaml`, any file named `commit-msg` at
any depth, `install-hook.sh`).

The hook pattern is deliberately not a list of hook-directory conventions (**PR #16, commitward#14 — released in v0.3.1**). `install-hook.sh` takes
the hooks directory as its first argument (else `$COMMITWARD_HOOKS_DIR`, else the repo-local hooks
dir), so the set of installable locations is open and no enumeration can be complete — the previous
list named `.git-hooks/` and `.git/hooks/`, the second of which git can never show in a diff because
nothing under `.git/` is tracked, while `.githooks/`, `.husky/` and dotclaude's own
`scripts/git-hooks/` fired nothing (commitward#14). `commit-msg` names exactly one thing in a git
repo; `commit-msg.sample` and the installer's `commit-msg.pre-commitward` backup do not match. There is no edit to a YAML file that removes it, and no registry at all is still
not an unguarded gate.

Consequences worth stating: a commit that touches a registry or the hook now **always** fires at
least one checkpoint, including the commit that first adopts a registry — acknowledge it with a
`HITL-ACK` line like any other. And the anchor is deliberately narrow: it covers the gate's own
integrity, not policy. An anchor that grew to cover policy would be a second registry that no repo
could declare or amend, which is the thing this design exists to avoid.

Still open: `residual_gap_adr0010_checkpoint_removed_itself_removed` — a removed
`checkpoint_removed` entry still produces no *semantic* fire. The anchor covers the act (the file
changed), not the semantics of what was removed from it.

This remains an honest-operator control, not an adversarial one — the acknowledgement protocol below
is self-acknowledgeable by the committing agent, by design.

## Front door 1 — CLI

```
commitward [OPTIONS]
```

| Option | Default | Meaning |
|---|---|---|
| `--base <ref>` | `origin/main` | diff `<ref>..HEAD` |
| `--cached` | off | diff the staged index against HEAD (used by the commit-msg hook) |
| `--commit-msg-file <path>` | — | file holding the commit message to scan for `HITL-ACK:` trailers |
| `--registry <path>` | `$COMMITWARD_REGISTRY`, else `checkpoints.yaml` beside the binary, else the compiled-in shipped baseline if neither is reachable | global checkpoint baseline |
| `--repo-registry <path>` | `.commitward/checkpoints.yaml` | repo-local overrides (override global by name) |
| `--strict` | off | exit 2 when the gate cannot check (see [the fail-open guarantee](#the-fail-open-guarantee-non-negotiable)) |

The compiled-in fallback (commitward#30) applies ONLY when neither `--registry` nor
`$COMMITWARD_REGISTRY` was given at all — an explicit path that happens to be missing still
fails open with the old "global baseline INACTIVE" warning, not the fallback, because an
operator who named a specific file asked for that file. It exists because `cargo install`
places only the `[[bin]]` target: nothing puts `checkpoints.yaml` beside the installed
binary, so the documented crates.io install route left every shipped checkpoint inactive
with no way to reach them short of a container (which bakes the file in and sets
`COMMITWARD_REGISTRY`, see below) or a manually-placed file.

Both registry paths, plus the installed `commit-msg` hook and `install-hook.sh`, are guarded by the
default `gate-self-mod` checkpoint. A registry located via `$COMMITWARD_REGISTRY` cannot be matched
by a static pattern — add its path to `gate-self-mod` yourself if you use that variable.
| `--format <text\|json\|markdown>` | `text` | output format. `json` is `{fired, acked, unacked, warnings, guard_unverified}` — `warnings` names the guards that could not run, matching the `gate` envelope's `body.warnings`; `guard_unverified` matches `body.guard_unverified` (commitward#24). A `--strict` block prints the same object with empty values plus `blocked`, the reason; `blocked` appears in no other report |
| `-h`, `--help` | — | usage |
| `-V`, `--version` | — | first argument only: print `commitward <version>` and exit 0 |

**Diff semantics:** commitward shells `git diff -c core.quotePath=false --<mode>
--diff-filter=ACDMRT --no-renames`. `core.quotePath=false` stops git escaping bytes ≥ 0x80 and **only**
those — a path containing `"`, `\`, a tab or a newline is C-quoted whatever that flag says.
Both parsers decode that quoting (`gitdiff::unquote_c_style`) so the two views of the diff key
on the same string. They did not, and the content join `added_lines[path]` missed: the file's
added lines were never scanned against the denylist and the run exited 0 like any clean commit
(commitward#3). A `+++` header's trailing tab is git's own path delimiter and exactly one is
stripped — trimming all trailing whitespace ate a space belonging to the path itself. `--no-renames` is deliberate — a rename of a guarded
file surfaces as delete-old + add-new, so a guard on the *old* path still fires.
Color, prefix, external diff, textconv and submodule settings, and the attributes that mark a file
as binary, do not hide a change from the checkpoints. The file's own bytes are what is matched:
text that only a textconv filter would produce, such as decoded UTF-16, is not. Files git treats as binary are read as text
too, smallest first, up to 32 MiB per run (old and new content together). Whatever is not read,
because it is over that limit or because `git diff` failed, is named in a warning on stderr and in
`warnings`; path checkpoints still see every file. A caller that builds the `diff` of a `gate` request itself should pass the same
options: `--no-color --no-ext-diff --no-textconv --text --ignore-submodules=none --dst-prefix=b/`.

**Off switch:** `COMMITWARD_HITL=off` → exit 0 unconditionally. Also honoured by the `gate`
envelope below (commitward#21) — same variable, same binary, so one switch disables both front
doors. The envelope stays `status: "ok"` with `exit_class: 0`, carrying a `body.warnings` entry
naming the override, rather than exiting non-zero: fail-open is not fail-silent, so a disabled
gate must say it did not evaluate rather than exit in a way a caller could mistake for the
infrastructure-error path. `body.bypassed` is the machine-readable form of the same fact —
`true` only when the off switch short-circuited this call, `false` on every other path
(never absent): `exit_class: 0` with `fired: []` is otherwise indistinguishable from an
ordinary clean pass unless a consumer parses the English in `warnings`. Only the exact value
`off` triggers it — `OFF`, `0`, `true`, and any other spelling evaluate normally.

**Exit codes:** `0` none-fired-or-fail-open · `1` fired+all-acked · `2` fired+unacked, or a
`--strict` block · `64` usage error.

## Front door 2 — Library crate

```rust
pub fn load_checkpoints(path: &Path) -> Result<Vec<Checkpoint>, CheckpointError>;
pub fn merge(global: Vec<Checkpoint>, repo: Vec<Checkpoint>) -> Vec<Checkpoint>;
pub fn compile(cps: Vec<Checkpoint>) -> Result<Vec<CompiledCheckpoint>, CheckpointError>;
pub fn detect(
    checkpoints: &[CompiledCheckpoint],
    files: &[FileEntry],
    added_lines: &HashMap<String, Vec<String>>,
    base_checkpoint_names: Option<&[String]>,   // None = could not find out; Some(&[]) = base held nothing
) -> Vec<Fired>;
pub fn detect_with_registry_paths(                // as `detect`, plus the repo-relative
    checkpoints: &[CompiledCheckpoint],           // registry paths in play, so a registry
    files: &[FileEntry],                          // named anything else is still recognised
    added_lines: &HashMap<String, Vec<String>>,   // (additive to the `checkpoints.yaml` rule)
    base_checkpoint_names: Option<&[String]>,
    registry_paths: &[String],
) -> Vec<Fired>;
pub fn checkpoint_removed_is_compiled(checkpoints: &[CompiledCheckpoint]) -> bool;
pub fn registry_touched(files: &[FileEntry], registry_paths: &[String]) -> bool;  // did any
    // changed path look like a registry — the `checkpoints.yaml` suffix or a caller-named
    // path (normalized: a leading `./` is stripped from both sides, and whichever of the
    // two — the changed path or the registry_paths entry — is ABSOLUTE matches when the
    // other, relative one is its suffix)? Used by `detect_with_registry_paths` itself —
    // the actual firing decision — not by `guard_unverified` (commitward#24), which both
    // the `gate` envelope and the native CLI's `run()` compute structurally rather than
    // from the diff: a named registry path with no base content found for it, never
    // whether anything in the diff looked like a registry at all.
pub fn extract_acks(commit_msg: &str) -> Vec<Ack>;
pub fn partition_ack<'a>(fired: &'a [Fired], acks: &[Ack]) -> (Vec<&'a Fired>, Vec<&'a Fired>);
pub fn exit_class(fired_len: usize, unacked_len: usize) -> i32; // 0 | 1 | 2, self-contained
pub fn extract_checkpoint_names(yaml_text: &str) -> Vec<String>;

pub mod gitdiff {
    pub fn parse_name_status(out: &str) -> Vec<crate::FileEntry>;
    pub fn parse_added_lines(diff: &str) -> HashMap<String, Vec<String>>;
}
```

The caller supplies `files` and `added_lines` (pure inputs) — the library never shells git
itself, so it is trivially testable and host-agnostic. Types `Checkpoint`, `Mode`,
`SemanticKind`, `CompiledCheckpoint`, `CheckpointError`, `FileEntry`, `Fired`, `Ack` are
public. Every fallible entry point returns `Result`; nothing panics on hostile input.

## Front door 3 — Container image

`ghcr.io/barnett-studios/commitward`. `ENTRYPOINT ["commitward"]`; the default checkpoint
baseline is baked at `/etc/commitward/checkpoints.yaml` (`COMMITWARD_REGISTRY` points at
it). Mount a repo at `/repo` to gate it. Same flags, same exit codes, same fail-open
guarantee as the CLI.

Three things the image must carry for that to be true, and it is one contract for **both**
Dockerfiles — the source build and the published `Dockerfile.dist`. Measured on the images
themselves (commitward#13), staging a `checkpoints.yaml` — the change the anchor guarantees
fires:

| missing | result |
|---|---|
| `git` (the CLI shells `git diff`) | fail-open, exit 0, **empty stdout** — no verdict, any diff |
| `git config --system safe.directory '*'` | same silence: the mount belongs to the host user, not uid 10001, and git answers `fatal: detected dubious ownership`. Installing git is **not** sufficient on its own |
| the baked baseline at `/etc/commitward/checkpoints.yaml` | not silent — the compiled-in anchor still fires (exit 2), but every checkpoint in the shipped registry is inactive, because the CLI's default is "beside the binary", a path no container populates |

The published image shipped without git and without the baseline for its whole life, because
the only container path under test was `gate`, which takes the diff and the registry on stdin
and needs neither. `tests/container_documented_path.sh` now runs the documented form against
both images in CI, and asserts non-empty stdout separately from the verdict — the failure mode
of this path is silence, not a wrong answer.

## Checkpoint registry format

```yaml
version: "1"
checkpoints:
  - name: <unique-id>
    summary: <human description>
    standards_doc: <optional path>       # governing doc, informational
    # exactly one mode:
    paths:    ["<regex over changed paths>"]
    content:  ["<regex over added lines>"]
    content_exempt_paths: ["<regex>"]     # only with `content`
    semantic: checkpoint_removed          # code-driven check
```

Regex is the Rust `regex` crate (linear-time; no look-around / back-references). A repo
checkpoint with the same `name` as a global one replaces it (`merge`).

## Acknowledgement protocol

A `HITL-ACK: <checkpoint-name> <free-text reason>` line anywhere in the commit message
acknowledges that checkpoint's fire. Machine-greppable, auditable, one per fired
checkpoint. An acknowledged fire lifts the block (exit 2 → exit 1); it does not erase the
fire from the report.

## Compatibility

Semver on the crate. The CLI flags, exit codes, registry schema, and the `HITL-ACK`
trailer are the stable public surface; breaking any is a major version bump.
