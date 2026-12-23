//! `--strict` end to end: the real binary against real temp git repos. Every blocking case is
//! paired with the same input without the flag, which must keep its fail-open exit code.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_commitward");

/// Temp directory, removed on drop.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keep the operator's git config, registry and off switch out of the run.
fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .env_remove("COMMITWARD_HITL")
        .env_remove("COMMITWARD_REGISTRY")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args([
            "-c",
            "user.email=strict@example.com",
            "-c",
            "user.name=strict",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args);
    let out = hermetic(&mut cmd).output().expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn run_env(dir: &Path, envs: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(dir).args(args);
    hermetic(&mut cmd)
        .envs(envs.iter().copied())
        .output()
        .expect("commitward binary runs")
}

fn run(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, &[], args)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn write(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn empty_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("commitward-strict-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// Repo with one seed commit and one ordinary staged change; returns it with the seed oid.
fn repo(name: &str) -> (TempDir, String) {
    let tmp = empty_dir(name);
    let d = &tmp.0;
    git(d, &["init", "-q"]);
    write(d, "README.md", "seed\n");
    git(d, &["add", "README.md"]);
    git(d, &["commit", "-q", "-m", "seed"]);
    let base = git(d, &["rev-parse", "HEAD"]);
    write(d, "README.md", "seed\nmore\n");
    git(d, &["add", "README.md"]);
    (tmp, base)
}

const REPO_REGISTRY: &str = ".commitward/checkpoints.yaml";
const MALFORMED: &str = "checkpoints: [\n";
const BAD_REGEX: &str =
    "version: \"1\"\ncheckpoints:\n  - name: bad\n    summary: s\n    paths:\n      - \"(\"\n";
const PREFIX: &str = "commitward: BLOCKED (--strict): ";

/// The single line a strict block writes to stderr, informational NOTE lines aside.
fn block_line(out: &Output) -> String {
    let err = stderr(out);
    let lines: Vec<&str> = err
        .lines()
        .filter(|l| !l.starts_with("commitward: NOTE "))
        .collect();
    assert_eq!(lines.len(), 1, "one line expected, got: {err}");
    assert!(lines[0].starts_with(PREFIX), "{err}");
    assert!(lines[0].contains("COMMITWARD_HITL=off"), "{err}");
    lines[0].to_string()
}

/// `args` without the flag exits `plain_code`; with it, exits 2 naming every `needle`.
fn assert_strict_blocks(
    dir: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
    plain_code: i32,
    needles: &[&str],
) {
    let plain = run_env(dir, envs, args);
    assert_eq!(
        plain.status.code(),
        Some(plain_code),
        "without --strict: {}",
        stderr(&plain)
    );
    assert!(!stderr(&plain).contains("BLOCKED"), "{}", stderr(&plain));

    let mut strict_args = args.to_vec();
    strict_args.push("--strict");
    let strict = run_env(dir, envs, &strict_args);
    assert_eq!(strict.status.code(), Some(2), "{}", stderr(&strict));
    let line = block_line(&strict);
    for needle in needles {
        assert!(line.contains(needle), "missing {needle:?} in: {line}");
    }
    assert_eq!(stdout(&strict), "", "a block reports no verdict");
}

/// The flag changes nothing: same exit code, stdout and stderr.
fn assert_strict_is_transparent(dir: &Path, args: &[&str], code: i32) {
    let plain = run(dir, args);
    let mut strict_args = args.to_vec();
    strict_args.push("--strict");
    let strict = run(dir, &strict_args);
    assert_eq!(plain.status.code(), Some(code), "{}", stderr(&plain));
    assert_eq!(strict.status.code(), Some(code), "{}", stderr(&strict));
    assert_eq!(stdout(&strict), stdout(&plain));
    assert_eq!(stderr(&strict), stderr(&plain));
}

#[test]
fn a_malformed_repo_registry_blocks() {
    let (tmp, _) = repo("bad-repo");
    write(&tmp.0, REPO_REGISTRY, MALFORMED);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached"],
        0,
        &["repo registry cannot be read or parsed"],
    );
}

#[test]
fn a_malformed_global_registry_blocks() {
    let (tmp, _) = repo("bad-global");
    write(&tmp.0, "global.yaml", MALFORMED);
    let needle = "global registry cannot be read or parsed";
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached", "--registry", "global.yaml"],
        0,
        &[needle],
    );
    assert_strict_blocks(
        &tmp.0,
        &[("COMMITWARD_REGISTRY", "global.yaml")],
        &["--cached"],
        0,
        &[needle],
    );
}

#[test]
fn a_directory_in_place_of_a_registry_blocks() {
    let (tmp, _) = repo("dir-registry");
    std::fs::create_dir_all(tmp.0.join(REPO_REGISTRY)).unwrap();
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached"],
        0,
        &["repo registry cannot be read or parsed"],
    );
    std::fs::remove_dir(tmp.0.join(REPO_REGISTRY)).unwrap();
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached", "--registry", ".commitward"],
        0,
        &["global registry cannot be read or parsed"],
    );
}

#[cfg(unix)]
#[test]
fn a_registry_behind_an_unsearchable_directory_blocks() {
    use std::os::unix::fs::PermissionsExt;

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    let (tmp, _) = repo("locked");
    write(&tmp.0, "locked/global.yaml", MALFORMED);
    let locked = tmp.0.join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(locked);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached", "--registry", "locked/global.yaml"],
        0,
        &["global registry cannot be read or parsed"],
    );
}

#[cfg(unix)]
#[test]
fn a_dangling_registry_symlink_blocks() {
    let (tmp, _) = repo("dangling");
    std::fs::create_dir_all(tmp.0.join(".commitward")).unwrap();
    std::os::unix::fs::symlink("nowhere.yaml", tmp.0.join(REPO_REGISTRY)).unwrap();
    assert_strict_blocks(&tmp.0, &[], &["--cached"], 0, &["repo registry not found"]);
}

#[test]
fn a_named_registry_that_is_missing_blocks() {
    let (tmp, _) = repo("named-missing");
    let d = &tmp.0;
    assert_strict_blocks(
        d,
        &[],
        &["--cached", "--registry", "absent.yaml"],
        0,
        &["global registry not found at absent.yaml"],
    );
    assert_strict_blocks(
        d,
        &[("COMMITWARD_REGISTRY", "absent.yaml")],
        &["--cached"],
        0,
        &["global registry not found at absent.yaml"],
    );
    assert_strict_blocks(
        d,
        &[],
        &["--cached", "--repo-registry", "absent.yaml"],
        0,
        &["repo registry not found at absent.yaml"],
    );
}

#[test]
fn an_uncompilable_regex_blocks() {
    let (tmp, _) = repo("bad-regex");
    write(&tmp.0, REPO_REGISTRY, BAD_REGEX);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached"],
        0,
        &["does not compile", "checkpoint 'bad'"],
    );
}

#[test]
fn every_broken_registry_is_named_on_the_one_line() {
    let (tmp, _) = repo("both-bad");
    write(&tmp.0, REPO_REGISTRY, MALFORMED);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached", "--registry", "absent.yaml"],
        0,
        &[
            "global registry not found",
            "repo registry cannot be read or parsed",
        ],
    );
}

#[test]
fn outside_a_git_repository_blocks() {
    let tmp = empty_dir("not-a-repo");
    for args in [&["--cached"][..], &[][..]] {
        assert_strict_blocks(
            &tmp.0,
            &[],
            args,
            0,
            &["git diff --name-status failed", "not a git repository"],
        );
    }
}

#[test]
fn git_missing_from_path_blocks() {
    let (tmp, _) = repo("no-git");
    let empty = empty_dir("no-git-path");
    assert_strict_blocks(
        &tmp.0,
        &[("PATH", empty.0.to_str().unwrap())],
        &["--cached"],
        0,
        &["git diff --name-status failed", "cannot run git"],
    );
}

#[test]
fn an_unknown_base_ref_blocks() {
    let (tmp, _) = repo("unknown-base");
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--base", "no/such/ref"],
        0,
        &["git diff --name-status failed", "no/such/ref"],
    );
}

/// A missing blob leaves the changed-file list readable and the unified diff not.
#[test]
fn an_empty_base_ref_blocks() {
    let (tmp, _) = repo("empty-base");
    assert_strict_blocks(&tmp.0, &[], &["--base", ""], 0, &["--base is empty"]);
}

#[test]
fn a_failed_unified_diff_blocks() {
    let (tmp, base) = repo("no-blob");
    let d = &tmp.0;
    write(d, "data.txt", "only in this blob\n");
    git(d, &["add", "data.txt"]);
    git(d, &["commit", "-q", "-m", "data"]);
    let oid = git(d, &["rev-parse", "HEAD:data.txt"]);
    std::fs::remove_file(d.join(".git/objects").join(&oid[..2]).join(&oid[2..])).unwrap();
    std::fs::remove_file(d.join("data.txt")).unwrap();

    let plain = run(d, &["--base", &base]);
    assert_eq!(stdout(&plain), "No checkpoints fired.\n");
    assert_strict_blocks(
        d,
        &[],
        &["--base", &base],
        0,
        &["git diff --unified=0 failed", &oid],
    );
}

#[test]
fn an_unborn_branch_in_a_repo_with_commits_blocks() {
    let (tmp, _) = repo("orphan");
    git(&tmp.0, &["checkout", "-q", "--orphan", "fresh"]);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached"],
        0,
        &["checkpoint-removed guard could not run: HEAD does not resolve"],
    );
}

#[test]
fn a_base_that_is_not_a_commit_blocks() {
    let (tmp, base) = repo("tree-base");
    git(&tmp.0, &["commit", "-q", "-m", "more"]);
    let tree = git(&tmp.0, &["rev-parse", &format!("{base}^{{tree}}")]);
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--base", &tree],
        0,
        &["checkpoint-removed guard could not run"],
    );
}

#[test]
fn a_first_commit_is_allowed() {
    let tmp = empty_dir("first-commit");
    let d = &tmp.0;
    git(d, &["init", "-q"]);
    write(d, "README.md", "first\n");
    git(d, &["add", "README.md"]);
    assert_strict_is_transparent(d, &["--cached"], 0);
}

#[test]
fn a_clean_commit_prints_nothing_extra() {
    let (tmp, base) = repo("clean");
    assert_strict_is_transparent(&tmp.0, &["--cached"], 0);
    git(&tmp.0, &["commit", "-q", "-m", "more"]);
    assert_strict_is_transparent(&tmp.0, &["--base", &base], 0);
    assert_strict_is_transparent(&tmp.0, &["--base", &base, "--format", "json"], 0);
}

#[test]
fn a_fired_checkpoint_reports_as_usual() {
    let (tmp, _) = repo("fired");
    let d = &tmp.0;
    write(d, "CLAUDE.md", "rules\n");
    git(d, &["add", "CLAUDE.md"]);
    let args = ["--cached", "--commit-msg-file", "msg.txt"];

    write(d, "msg.txt", "edit\n");
    assert_strict_is_transparent(d, &args, 2);

    write(
        d,
        "msg.txt",
        "edit\n\nHITL-ACK: agent-instructions-self-mod reviewed\n",
    );
    assert_strict_is_transparent(d, &args, 1);
}

#[test]
fn an_acknowledgement_does_not_lift_a_block() {
    let (tmp, _) = repo("acked-block");
    write(&tmp.0, REPO_REGISTRY, MALFORMED);
    write(
        &tmp.0,
        "msg.txt",
        "edit\n\nHITL-ACK: anchor-gate-integrity reviewed\n",
    );
    assert_strict_blocks(
        &tmp.0,
        &[],
        &["--cached", "--commit-msg-file", "msg.txt"],
        0,
        &["repo registry"],
    );
}

#[test]
fn the_off_switch_wins_over_strict() {
    let (tmp, _) = repo("off");
    write(&tmp.0, REPO_REGISTRY, MALFORMED);
    let out = run_env(
        &tmp.0,
        &[("COMMITWARD_HITL", "off")],
        &["--strict", "--base", "no/such/ref"],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "");
    assert_eq!(stderr(&out), "");
}

fn json(out: &Output) -> serde_json::Map<String, serde_json::Value> {
    serde_json::from_str(&stdout(out))
        .unwrap_or_else(|e| panic!("stdout is not one json object ({e}): {}", stdout(out)))
}

const USUAL_KEYS: [&str; 5] = ["acked", "fired", "guard_unverified", "unacked", "warnings"];

#[test]
fn a_json_block_is_one_object_carrying_the_reason() {
    let (tmp, _) = repo("json-block");
    let outside = empty_dir("json-outside");
    write(&tmp.0, REPO_REGISTRY, MALFORMED);
    for (dir, needle) in [(&tmp.0, "repo registry"), (&outside.0, "not a git")] {
        let out = run(dir, &["--cached", "--strict", "--format", "json"]);
        assert_eq!(out.status.code(), Some(2));
        let object = json(&out);
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut expected = USUAL_KEYS.to_vec();
        expected.push("blocked");
        expected.sort_unstable();
        assert_eq!(keys, expected);
        let reason = object["blocked"].as_str().expect("blocked is a string");
        assert!(reason.contains(needle), "{reason}");
        assert!(block_line(&out).contains(reason));
        for key in ["acked", "fired", "unacked", "warnings"] {
            assert_eq!(object[key], serde_json::json!([]), "{key}");
        }
        assert_eq!(object["guard_unverified"], false);
    }
}

#[test]
fn blocked_is_absent_from_every_other_json_report() {
    let (tmp, _) = repo("json-clean");
    let d = &tmp.0;
    let args = ["--cached", "--format", "json"];
    let strict = ["--cached", "--format", "json", "--strict"];
    let keys = |out: &Output| -> Vec<String> {
        let mut keys: Vec<String> = json(out).keys().cloned().collect();
        keys.sort_unstable();
        keys
    };

    assert_eq!(keys(&run(d, &strict)), USUAL_KEYS);
    write(d, "CLAUDE.md", "rules\n");
    git(d, &["add", "CLAUDE.md"]);
    assert_eq!(keys(&run(d, &strict)), USUAL_KEYS);
    write(d, REPO_REGISTRY, MALFORMED);
    let plain = run(d, &args);
    assert_eq!(plain.status.code(), Some(2), "the shipped baseline fires");
    assert_eq!(keys(&plain), USUAL_KEYS);
}

#[test]
fn help_documents_the_flag() {
    let tmp = empty_dir("help");
    let help = stdout(&run(&tmp.0, &["--help"]));
    assert!(help.contains("--strict"), "{help}");
}
