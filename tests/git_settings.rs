//! What a change contains does not depend on how git is set up to display it: the content
//! checkpoints see the same added lines under any configuration, attribute or environment.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hermetic(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("COMMITWARD_HITL")
        .env_remove("COMMITWARD_REGISTRY");
    cmd
}

fn git(dir: &Path, args: &[&str]) {
    let out = hermetic("git", dir)
        .args(["-c", "user.email=t@test.local", "-c", "user.name=T"])
        .args(args)
        .output()
        .expect("git runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {stderr}");
}

/// Fires on an added line holding `MARKER`, and on a change to the path `vendored`.
const REGISTRY: &str = r#"
version: "1"
checkpoints:
  - name: marked
    summary: s
    content: ["MARKER"]
  - name: vendored
    summary: s
    paths: ["^vendored$"]
"#;

/// A repo whose only commit holds [`REGISTRY`], with `files` staged on top of it.
fn staged(name: &str, files: &[(&str, &str)]) -> Repo {
    let dir = std::env::temp_dir().join(format!("commitward-git-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).expect("create repo dir");
    let repo = Repo(dir);
    git(&repo.0, &["init", "-q"]);
    std::fs::write(repo.0.join("sub/seed.txt"), "seed\n").expect("write seed");
    std::fs::create_dir_all(repo.0.join(".commitward")).expect("create registry dir");
    std::fs::write(repo.0.join(".commitward/checkpoints.yaml"), REGISTRY).expect("write registry");
    git(&repo.0, &["add", "-A"]);
    git(&repo.0, &["commit", "-q", "-m", "seed"]);
    for (path, text) in files {
        std::fs::write(repo.0.join(path), text).expect("write file");
    }
    git(&repo.0, &["add", "-A"]);
    repo
}

fn exit_code(dir: &Path, env: &[(&str, &str)]) -> Option<i32> {
    hermetic(env!("CARGO_BIN_EXE_commitward"), dir)
        .arg("--cached")
        .envs(env.iter().copied())
        .output()
        .expect("commitward runs")
        .status
        .code()
}

const MARKED: &str = "echo MARKER\n";

#[test]
fn a_content_checkpoint_fires_under_every_git_setting() {
    let guarded = staged("settings", &[("run.sh", MARKED)]);
    let harmless = staged("settings-control", &[("run.sh", "echo ok\n")]);
    for (key, value) in [
        ("test.none", "1"),
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.srcPrefix", "x/"),
        ("diff.dstPrefix", "y/"),
        ("diff.relative", "true"),
        ("diff.external", "true"),
        ("color.diff", "always"),
        ("color.ui", "always"),
    ] {
        let env = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", key),
            ("GIT_CONFIG_VALUE_0", value),
        ];
        assert_eq!(exit_code(&guarded.0, &env), Some(2), "{key}");
        assert_eq!(
            exit_code(&guarded.0.join("sub"), &env),
            Some(2),
            "{key}, in sub/"
        );
        assert_eq!(exit_code(&harmless.0, &env), Some(0), "{key}, harmless");
    }
    let external = [("GIT_EXTERNAL_DIFF", "true")];
    assert_eq!(exit_code(&guarded.0, &external), Some(2));
}

#[test]
fn a_content_checkpoint_fires_in_a_file_git_would_not_show_as_text() {
    for (name, attributes, text) in [
        ("attr", "*.sh -diff\n", MARKED.to_string()),
        ("binary", "*.sh binary\n", MARKED.to_string()),
        ("driver", "*.sh diff=quiet\n", MARKED.to_string()),
        ("nul", "", format!("\0\n{MARKED}")),
    ] {
        let repo = staged(name, &[(".gitattributes", attributes), ("run.sh", &text)]);
        let env = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "diff.quiet.textconv"),
            ("GIT_CONFIG_VALUE_0", "true"),
        ];
        assert_eq!(exit_code(&repo.0, &env), Some(2), "{name}");
    }
}

#[test]
fn a_path_checkpoint_fires_on_a_submodule_git_is_told_to_ignore() {
    let repo = staged("submodule", &[]);
    assert_eq!(exit_code(&repo.0, &[]), Some(0));
    let gitlink = "160000,1111111111111111111111111111111111111111,vendored";
    git(&repo.0, &["update-index", "--add", "--cacheinfo", gitlink]);
    let env = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "diff.ignoreSubmodules"),
        ("GIT_CONFIG_VALUE_0", "all"),
    ];
    assert_eq!(exit_code(&repo.0, &[]), Some(2));
    assert_eq!(exit_code(&repo.0, &env), Some(2));
}

/// Every binary name is handed back to git, more of them than one command is given, and names
/// that git would read as a pattern.
#[test]
fn a_content_checkpoint_fires_in_any_of_many_binary_files() {
    let plain: Vec<String> = (0..205).map(|n| format!("{n:03}.bin")).collect();
    let mut files: Vec<(&str, &str)> = plain.iter().map(|n| (n.as_str(), "\0\n")).collect();
    files.push((".gitattributes", "*.sh -diff\n"));
    for name in [":(exclude)a.sh", "[z] *.sh", "caf\u{e9} \"b\".sh"] {
        let mut files = files.clone();
        files.push((name, "echo ok\n"));
        let harmless = staged("many-control", &files);
        assert_eq!(exit_code(&harmless.0, &[]), Some(0), "{name}, harmless");
        files.pop();
        files.push((name, MARKED));
        let guarded = staged("many", &files);
        assert_eq!(exit_code(&guarded.0, &[]), Some(2), "{name}");
    }
}

/// `(exit code, stderr)` of `commitward --cached` with `flags`.
fn run(dir: &Path, flags: &[&str]) -> (Option<i32>, String) {
    let out = hermetic(env!("CARGO_BIN_EXE_commitward"), dir)
        .arg("--cached")
        .args(flags)
        .output()
        .expect("commitward runs");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code(), stderr)
}

#[test]
fn a_binary_file_over_the_limit_is_named_and_hides_nothing_else() {
    let large = "\0".repeat(33 * 1024 * 1024);
    let guarded = staged("large", &[("large.bin", &large), ("run.sh", MARKED)]);
    let (code, stderr) = run(&guarded.0, &[]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("large.bin"), "{stderr}");

    let small = format!("\0\n{MARKED}");
    let beside = staged("large-beside", &[("a.bin", &large), ("b.bin", &small)]);
    assert_eq!(run(&beside.0, &[]).0, Some(2));

    let harmless = staged("large-control", &[("large.bin", &large)]);
    let (code, stderr) = run(&harmless.0, &[]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(stderr.contains("WARNING") && stderr.contains("large.bin"));
    let (code, stderr) = run(&harmless.0, &["--strict"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("BLOCKED (--strict)") && stderr.contains("large.bin"));

    git(&harmless.0, &["commit", "-q", "-m", "large"]);
    git(&harmless.0, &["rm", "-q", "large.bin"]);
    let (code, stderr) = run(&harmless.0, &["--strict"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!stderr.contains("large.bin"), "{stderr}");
}

#[test]
fn a_diff_git_cannot_make_is_reported() {
    let repo = staged(
        "broken",
        &[(".gitattributes", "*.sh diff=odd\n"), ("run.sh", MARKED)],
    );
    let old = "echo ok\n";
    std::fs::write(repo.0.join("run.sh"), old).expect("write run.sh");
    git(&repo.0, &["add", "run.sh"]);
    git(&repo.0, &["commit", "-q", "-m", "run.sh"]);
    std::fs::write(repo.0.join("run.sh"), format!("{old}{MARKED}")).expect("write run.sh");
    git(&repo.0, &["add", "run.sh"]);
    assert_eq!(run(&repo.0, &[]).0, Some(2));
    git(&repo.0, &["config", "diff.odd.xfuncname", "["]);
    let (code, stderr) = run(&repo.0, &[]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stderr.contains("WARNING content checkpoints did not read"),
        "{stderr}"
    );
    let (code, stderr) = run(&repo.0, &["--strict"]);
    assert_eq!(code, Some(2), "{stderr}");
}

/// The limit counts what git has to read: both sides of a change, and nothing for a file whose
/// content stays the same or gives way to a submodule.
#[test]
fn the_binary_limit_counts_the_content_that_changes() {
    let old = "\0".repeat(20 * 1024 * 1024);
    let repo = staged("both-sides", &[("a.bin", &old)]);
    git(&repo.0, &["commit", "-q", "-m", "a.bin"]);
    std::fs::write(repo.0.join("a.bin"), format!("{old}\n")).expect("write a.bin");
    git(&repo.0, &["add", "a.bin"]);
    assert_eq!(run(&repo.0, &["--strict"]).0, Some(2));

    git(&repo.0, &["reset", "-q", "--hard"]);
    git(&repo.0, &["update-index", "--chmod=+x", "a.bin"]);
    let (code, stderr) = run(&repo.0, &["--strict"]);
    assert_eq!(code, Some(0), "{stderr}");

    git(&repo.0, &["reset", "-q", "--hard"]);
    let gitlink = "160000,1111111111111111111111111111111111111111,a.bin";
    git(&repo.0, &["update-index", "--cacheinfo", gitlink]);
    let (code, stderr) = run(&repo.0, &["--strict"]);
    assert_eq!(code, Some(0), "{stderr}");

    git(&repo.0, &["commit", "-q", "-m", "submodule"]);
    std::fs::write(repo.0.join("a.bin"), format!("\0\n{MARKED}")).expect("write a.bin");
    git(&repo.0, &["update-index", "a.bin"]);
    assert_eq!(run(&repo.0, &[]).0, Some(2));
}

#[test]
fn a_pathspec_setting_does_not_stop_the_binary_read() {
    let repo = staged("pathspecs", &[("a.bin", &format!("\0\n{MARKED}"))]);
    for name in ["GLOB", "NOGLOB", "ICASE", "LITERAL"] {
        let name = format!("GIT_{name}_PATHSPECS");
        assert_eq!(exit_code(&repo.0, &[(&name, "1")]), Some(2), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_binary_file_whose_name_is_not_utf8_is_reported() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let repo = staged("name", &[("a.bin", "\0\n")]);
    let out = hermetic("git", &repo.0)
        .args(["rev-parse", ":a.bin"])
        .output()
        .expect("git runs");
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let mut entry = format!("100644,{oid},").into_bytes();
    entry.extend(b"caf\xe9.bin");
    let added = hermetic("git", &repo.0)
        .args(["update-index", "--add", "--cacheinfo"])
        .arg(OsStr::from_bytes(&entry))
        .status()
        .expect("git runs");
    assert!(added.success());
    let (code, stderr) = run(&repo.0, &["--strict"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("caf\u{fffd}.bin"), "{stderr}");
}
