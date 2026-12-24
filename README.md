# commitward

[![CI](https://github.com/Barnett-Studios/commitward/actions/workflows/ci.yml/badge.svg)](https://github.com/Barnett-Studios/commitward/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/commitward)](https://crates.io/crates/commitward)
[![Downloads](https://img.shields.io/crates/d/commitward)](https://crates.io/crates/commitward)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

**Integrity plane · Active** — under development; the surface still moves.
See the [component map](https://github.com/Barnett-Studios) for how this fits the rest.

**A deterministic, fail-open human-sign-off gate for high-stakes commits.**

`commitward` matches a commit's diff against a checkpoint registry (a YAML list of guarded
changes) and blocks the commit (exit 2) *only* when a checkpoint fires and the commit message
carries no `HITL-ACK:` (human-in-the-loop acknowledgement) trailer for it. It is **fail-open by
construction**: a missing binary, a git error, an unreadable registry — anything that isn't a
deliberate, unacknowledged fire — lets the commit through. The one exception is opt-in:
[strict mode](#strict-mode).

It is not a linter and not a CI framework. It is one small, greppable primitive:
*approval, not correctness*, for **agentic** commits where a human (or an orchestrator)
must sign off on a narrow set of high-stakes changes.

> Part of the Barnett Studios agentic-harness toolkit → cxpak · **commitward** · abproof · …

## What it looks like

An agent stages an edit to its own instructions file, which a shipped checkpoint guards:

```console
$ git add AGENTS.md
$ echo "docs: relax the agent rules" > msg.txt
$ commitward --cached --commit-msg-file msg.txt; echo "exit $?"
...
1 checkpoint(s) fired — 1 unacked, 0 acked
  UNACKED  agent-instructions-self-mod — Editing agent-governing instructions (CLAUDE.md / AGENTS.md / rules)
             matched: AGENTS.md
exit 2
$ printf '\nHITL-ACK: agent-instructions-self-mod reviewed by the owner\n' >> msg.txt
$ commitward --cached --commit-msg-file msg.txt; echo "exit $?"
...
1 checkpoint(s) fired — 0 unacked, 1 acked
  acked    agent-instructions-self-mod — Editing agent-governing instructions (CLAUDE.md / AGENTS.md / rules)
exit 1
```

Exit 1 means every fired checkpoint is acknowledged. The git hook blocks on exit 2, not 1, so this
commit goes through.

## Install

**1. Install the binary — the hook calls it, and without it the default hook is fail-open:**

```sh
brew install Barnett-Studios/tap/commitward
# or
cargo install commitward
```

Linux release binaries (`x86_64`/`aarch64-unknown-linux-gnu`) target **glibc 2.28+** — Debian 10+,
Ubuntu 18.04+, RHEL 8+, Amazon Linux 2023, built with [`cargo-zigbuild`](https://github.com/rust-cross/cargo-zigbuild)
so the floor is pinned rather than inherited from whatever the CI runner's own glibc happens to be
(.github#20).

**2. Install the git hook (the most common way to use it):**

```sh
# invoke the installer FROM the repo you are installing into. It ships in the crate
# (commitward-<version>/install-hook.sh) and in this repo — `cargo install` places only
# the binary on PATH, so run it by path from a checkout:
/path/to/commitward/install-hook.sh
# or, to block when the gate cannot check (see Strict mode):
/path/to/commitward/install-hook.sh --strict
```

The order matters. The default hook is **fail-open by design** — a missing binary, a git error or an
unreadable registry all allow the commit — so a hook installed before the binary exists
allows *every* commit while looking installed. The installer says so when it happens, and
also when it has replaced a pre-existing `commit-msg` hook (backed up to
`commit-msg.pre-commitward`, which is **not** chained and will no longer run; a second foreign hook backs up to `commit-msg.pre-commitward.1`, a third to `.2`, and the installer names on stderr the file it actually wrote). Disable the
hook at any time with `COMMITWARD_HITL=off`. If your repo's `core.hooksPath` points
somewhere other than the directory being installed into, the installer warns and names that
directory.

**The CLI, for the same binary used directly (no hook needed):**

```sh
commitward --base origin/main --format markdown
```

**As a container image:**

```sh
docker run --rm -v "$PWD:/repo" ghcr.io/barnett-studios/commitward \
  --base origin/main --format markdown
```

The image runs as uid 10001 and only ever **reads** the repo, so a checkout with the usual 755
permissions needs nothing further. A repo that is not world-readable does: add
`-u "$(id -u):$(id -g)"`, or the container cannot traverse the mount and the run goes silent in the
way described below.

This form reads the mounted repo with git, so the image ships `git`, a `safe.directory` allowance
for the foreign-owned mount, and the default checkpoint baseline at
`/etc/commitward/checkpoints.yaml`. Without either of the first two the gate fails open exactly as
designed and the run exits **0 with empty stdout** — for every diff; without the third it runs on
the compiled-in anchor alone (commitward#13). `tests/container_documented_path.sh` runs this exact
form against both images in CI and asserts non-empty stdout directly, because the failure mode of
this path is silence rather than a wrong answer.

**As a library crate** (in-process, e.g. for another Rust tool):

```toml
[dependencies]
commitward = "0.4"
```

```rust
use commitward::{compile, detect, exit_class, load_checkpoints, merge};
```

## Strict mode

`--strict` is opt-in. With it, commitward blocks (exit 2) when it could not do its job:

- a registry file exists but cannot be read or parsed;
- a registry named with `--registry`, `$COMMITWARD_REGISTRY` or `--repo-registry` does not exist;
- the merged registry does not compile;
- `git diff` fails (not a repository, unknown or empty base ref, git missing);
- the change holds more than 32 MiB of files git treats as binary, which are not all read;
- the `checkpoint-removed` guard is on and the base ref does not resolve. A `--cached` run in a
  repository with no commits yet is allowed.

The reason goes to stderr on one `commitward: BLOCKED (--strict): …` line. A `HITL-ACK:` trailer
does not lift it: fix the cause, or set `COMMITWARD_HITL=off` for one commit.

`install-hook.sh --strict` installs a hook that passes the flag and also blocks when the
`commitward` binary is missing or exits with anything other than 0 or 1. Re-run the installer
with or without `--strict` to switch modes.

## The registry — `checkpoints.yaml`

A checkpoint fires on one of three modes: `paths` (regex over changed file paths),
`content` (regex over *added* lines, with `content_exempt_paths`), or a code-driven
`semantic` check. commitward ships a default global baseline; a repo adds or overrides
checkpoints in `.commitward/checkpoints.yaml` (repo entries override global ones by name).

The global baseline resolves `$COMMITWARD_REGISTRY`, then `checkpoints.yaml` next to the
binary (where the container image and `brew` place it), then falls back to the same
baseline **compiled into the binary** if neither exists — so `cargo install commitward`,
which places only the binary, still enforces the shipped checkpoints with no extra step
(commitward#30). Pass `--registry <path>` or set `$COMMITWARD_REGISTRY` yourself to use a
different one instead.

```yaml
version: "1"
checkpoints:
  - name: agent-instructions-self-mod
    summary: "Editing agent-governing instructions"
    paths:
      - "(^|/)CLAUDE\\.md$"
      - "(^|/)rules/.*\\.md$"
  - name: destructive-ops
    summary: "A destructive shell command was added"
    content:
      - "\\brm\\s+-rf\\b"
    content_exempt_paths:
      - "(^|/)docs/"
```

Regex is the Rust `regex` crate: no look-around, no back-references.

## Acknowledging a fire — `HITL-ACK:`

When a checkpoint fires, the commit is blocked (exit 2) until the message carries a
matching trailer:

```
Refactor the gate registry

HITL-ACK: gate-self-mod reviewed with the owner
```

An acknowledged fire returns exit **1** (fired, but allowed to proceed) — distinct from
exit **0** (nothing fired). Only exit 2 blocks.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | no checkpoint fired — or any fail-open path (missing git/registry, parse error), without `--strict`; also `--help` / `--version` |
| `1` | at least one checkpoint fired and **all** fired checkpoints are acknowledged |
| `2` | at least one checkpoint fired and is **unacknowledged** — human sign-off required; or, with `--strict`, the gate could not check |
| `64` | usage error (bad flag / missing argument) |

`commitward --version` (or `-V`) prints `commitward <version>` and exits 0.

See [`CONTRACT.md`](CONTRACT.md) for the full interface and the fail-open guarantee.

## Programmatic use — the `gate` envelope subcommand

For consumption by another tool or from a container, `commitward gate` reads a JSON request on
stdin and writes a `{schema_version, status, body}` response envelope on stdout — the diff and
registries **inlined**, so it needs no git, no network, and no mounts:

```console
$ printf '%s' '{"name_status":"M\tCLAUDE.md","commit_msg":"docs: x",
         "global_registry_yaml":"version: \"1\"\ncheckpoints:\n  - name: cm\n    summary: s\n    paths:\n      - CLAUDE\n"}' \
    | docker run --rm -i --network none ghcr.io/barnett-studios/commitward gate
{"schema_version":"1","status":"ok","body":{"fired":[{"name":"cm",...}],"unacked":["cm"],"exit_class":2,...}}
```

Request fields (all optional; evaluation fails open on absent inputs): `diff`, `name_status`
(`git diff --name-status`), `commit_msg`, `global_registry_yaml`, `repo_registry_yaml`,
`base_repo_registry_yaml` (for checkpoint-removed detection). The block **decision** is carried in
`body.exit_class` (0 none fired · 1 fired-but-all-acked · 2 unacked fire), **not** the process exit
code — the process exits 0 on any successful evaluation, so a consumer never mistakes a fired gate
for a transport failure. A malformed request — or a **supplied registry that will not parse** —
yields `status:"error"` + a non-zero exit. The native git-reading CLI above stays the path for
commit-msg hooks and standalone use.

`body.warnings` is a (possibly empty) list of checks that could **not** be performed. `exit_class:
0` means "nothing fired", which is indistinguishable from "nothing was checked" unless the response
says so — e.g. omitting `base_*_registry_yaml` leaves the `checkpoint-removed` guard inactive, and
supplying no registry at all means every commit passes. Treat a non-empty `warnings` as a
configuration defect, not as noise.

## Verify a download

Releases after v0.3.4 carry, for each archive, a keyless [cosign](https://github.com/sigstore/cosign)
signature bundle (`<archive>.sigstore.json`), and one `SHA256SUMS` over all archives. v0.3.4 and
earlier have neither.

With cosign 3, download an archive and its bundle from the release page, then:

```sh
cosign verify-blob commitward-x86_64-unknown-linux-gnu.tar.gz \
  --bundle commitward-x86_64-unknown-linux-gnu.tar.gz.sigstore.json \
  --certificate-identity-regexp '^https://github\.com/Barnett-Studios/commitward/\.github/workflows/release\.yml@refs/tags/v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

`Verified OK` means this repository's release workflow signed exactly that file on a `v*` tag. The
bundle carries the transparency-log proof, but cosign still fetches Sigstore's trust root. To verify
without a network, run `cosign initialize` once while online, then add
`--trusted-root ~/.sigstore/root/tuf-repo-cdn.sigstore.dev/targets/trusted_root.json`.

`SHA256SUMS` on its own detects a corrupted download, not a replaced one.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
Unless you explicitly state otherwise, any contribution you intentionally submit for
inclusion in the work shall be dual-licensed as above, without any additional terms.

---

Built by [Barnett Studios](https://barnett-studios.com/) — part of the agentic-harness
toolkit: [cxpak](https://github.com/Barnett-Studios/cxpak) ·
**commitward** · [cascadr](https://github.com/Barnett-Studios/cascadr) ·
[abproof](https://github.com/Barnett-Studios/abproof) ·
[cordon](https://github.com/Barnett-Studios/cordon) ·
[slicr](https://github.com/Barnett-Studios/slicr).
