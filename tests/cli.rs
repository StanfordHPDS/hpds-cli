//! Integration tests for the CLI skeleton.
//!
//! Covers: `--help` snapshots for every command, global flags, `hpds
//! version`, and `hpds completions`.

use assert_cmd::Command;
use predicates::prelude::*;

fn hpds() -> Command {
    Command::cargo_bin("hpds").expect("hpds binary should build")
}

fn help_output(args: &[&str]) -> String {
    let assert = hpds().args(args).assert().success();
    String::from_utf8(assert.get_output().stdout.clone()).expect("help output should be UTF-8")
}

/// Snapshot `hpds <args...> --help` under the test's name.
macro_rules! help_snapshot {
    ($name:ident $(, $arg:literal)*) => {
        #[test]
        fn $name() {
            insta::assert_snapshot!(help_output(&[$($arg,)* "--help"]));
        }
    };
}

help_snapshot!(help_root);
help_snapshot!(help_init, "init");
help_snapshot!(help_project, "project");
help_snapshot!(help_project_init, "project", "init");
help_snapshot!(help_use, "use");
help_snapshot!(help_install, "install");
help_snapshot!(help_setup, "setup");
help_snapshot!(help_git, "git");
help_snapshot!(help_git_setup, "git", "setup");
help_snapshot!(help_git_vaccinate, "git", "vaccinate");
help_snapshot!(help_repo, "repo");
help_snapshot!(help_repo_create, "repo", "create");
help_snapshot!(help_audit, "audit");
help_snapshot!(help_audit_all, "audit", "all");
help_snapshot!(help_audit_report_github, "audit", "report-github");
help_snapshot!(help_inbox, "inbox");
help_snapshot!(help_gcp, "gcp");
help_snapshot!(help_gcp_add, "gcp", "add");
help_snapshot!(help_gcp_remove, "gcp", "remove");
help_snapshot!(help_gcp_list, "gcp", "list");
help_snapshot!(help_gcp_start, "gcp", "start");
help_snapshot!(help_gcp_stop, "gcp", "stop");
help_snapshot!(help_gcp_ssh, "gcp", "ssh");
help_snapshot!(help_gcp_update, "gcp", "update");
help_snapshot!(help_gcp_setup, "gcp", "setup");
help_snapshot!(help_config, "config");
help_snapshot!(help_completions, "completions");
help_snapshot!(help_version, "version");
help_snapshot!(help_upgrade, "upgrade");

#[test]
fn use_help_mentions_every_listed_component() {
    let listing = help_output(&["use", "--no-color"]);
    let components: Vec<_> = listing
        .lines()
        .filter(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(!components.is_empty(), "component listing was empty");

    let help = help_output(&["use", "--help"]);
    let words: Vec<_> = help
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '_' | '-'))
        .map(|word| word.trim_matches('.'))
        .collect();
    let missing: Vec<_> = components
        .into_iter()
        .filter(|component| !words.contains(component))
        .collect();
    assert!(
        missing.is_empty(),
        "`hpds use --help` omits listed components: {missing:?}"
    );
}

#[test]
fn version_command_prints_version() {
    hpds()
        .arg("version")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn version_command_prints_exactly_the_plain_version() {
    // One line, no per-tool version list.
    hpds()
        .arg("version")
        .assert()
        .success()
        .stdout(predicate::str::diff(format!(
            "hpds {}\n",
            env!("CARGO_PKG_VERSION")
        )));
}

#[test]
fn formatting_and_linting_are_not_hpds_commands() {
    // Formatting/linting is provided by the separate togi tool; hpds no
    // longer has these commands (nor the tool-cache management that
    // supported them).
    for command in ["format", "lint", "tools"] {
        hpds().arg(command).assert().code(2);
    }
    let help = help_output(&["--help"]);
    for command in ["format", "lint", "tools"] {
        assert!(
            !help.lines().any(|line| {
                line.trim_start().starts_with(&format!("{command} "))
                    || line.trim_start() == command
            }),
            "`hpds --help` must not list `{command}`:\n{help}"
        );
    }
}

#[test]
fn former_format_and_lint_commands_redirect_to_togi() {
    // These two used to be hpds commands; instead of clap's generic
    // "unrecognized subcommand", they get a usage error (exit 2, error +
    // hint on stderr) that points at togi.
    for command in ["format", "lint"] {
        hpds()
            .arg(command)
            .assert()
            .code(2)
            .stdout(predicate::str::is_empty())
            .stderr(
                predicate::str::contains("error:")
                    .and(predicate::str::contains(format!("hpds {command}")))
                    .and(predicate::str::contains("hint:"))
                    .and(predicate::str::contains("hpds install togi"))
                    .and(predicate::str::contains(format!("togi {command}"))),
            );
    }
}

#[test]
fn former_format_and_lint_commands_redirect_even_with_arguments() {
    // Old muscle memory comes with flags and paths attached; the redirect
    // must swallow them rather than fail on an unexpected argument.
    for args in [
        vec!["format", "--check", "."],
        vec!["lint", "--fix"],
        vec!["format", "R/analysis.R"],
    ] {
        hpds()
            .args(&args)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("togi").and(predicate::str::contains("hint:")));
    }
}

#[test]
fn version_flag_prints_version() {
    hpds()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn completions_generates_a_bash_script() {
    hpds()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("_hpds"));
}

#[test]
fn completions_requires_a_shell_argument() {
    hpds().arg("completions").assert().code(2);
}

#[test]
fn global_flags_parse_before_the_subcommand() {
    hpds()
        .args([
            "--verbose",
            "--quiet",
            "--no-color",
            "--config",
            "hpds.toml",
            "version",
        ])
        .assert()
        .success();
}

#[test]
fn global_flags_parse_after_the_subcommand() {
    // Global flags must also be accepted in subcommand position: `version`
    // runs offline and touches nothing, so the flags parsing after it is
    // what this exercises.
    hpds()
        .args(["version", "-v", "-q", "--no-color", "--config", "hpds.toml"])
        .assert()
        .success();
}

#[test]
fn no_arguments_shows_help_and_exits_2() {
    hpds()
        .assert()
        .code(2)
        .stderr(predicate::str::contains("Usage:"));
}

#[test]
fn unknown_command_exits_2() {
    hpds().arg("frobnicate").assert().code(2);
}

#[test]
fn git_without_subcommand_exits_2() {
    hpds().arg("git").assert().code(2);
}
