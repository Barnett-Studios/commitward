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
