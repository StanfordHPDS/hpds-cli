//! Integration tests for the `hpds gcp` commands.
//!
//! These tests never call the real `gcloud`: the internal `HPDS_GCLOUD`
//! override points hpds at a shim script, which also sits first on `PATH`
//! as a second line of defense. The shim logs its argv to
//! `$GCLOUD_SHIM_LOG` and answers from the synthetic fixtures under
//! `tests/fixtures/tool-output/gcloud/`, driven by env vars
//! (`GCLOUD_ACCOUNT`, `GCLOUD_TOKEN_EXIT`, `GCLOUD_PROJECTS`,
//! `GCLOUD_INSTANCES`, `GCLOUD_INSTANCES_EXIT`, and `GCLOUD_SIDE_ENTRY`,
//! which the instance listing appends to the registry to stand in for a
//! concurrent `hpds gcp add`). `instances describe` answers RUNNING unless
//! `GCLOUD_STATUSES` holds an `instance=STATUS` line for the instance, where
//! the status `NOT_FOUND` or `AUTH` makes it fail with the matching
//! fixture. `instances start|stop|resume` fails for the instance named by
//! `GCLOUD_POWER_FAIL`, and `compute ssh` exits with `GCLOUD_SSH_EXIT`, or
//! is killed by SIGTERM when `GCLOUD_SSH_SIGNAL` is set.
//! `HPDS_CONFIG_DIR` points at a temp dir so the
//! registry never touches the developer's config.
//!
//! Unix-only: a script shim cannot stand in for `gcloud.cmd` on Windows.
//! The logic under test is platform-independent and unit-tested in
//! `src/gcp/`.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use common::write_executable_shim;
use predicates::prelude::*;

const GCLOUD_SHIM: &str = r#"#!/bin/sh
printf 'gcloud %s\n' "$*" >> "$GCLOUD_SHIM_LOG"
case "$1 $2 $3" in
  "compute instances describe")
    status=$(printf '%s\n' "$GCLOUD_STATUSES" | sed -n "s/^$4=//p")
    case "$status" in
      NOT_FOUND)
        cat "$GCLOUD_FIXTURES/instances-describe-not-found.stderr" >&2
        exit 1
        ;;
      AUTH)
        cat "$GCLOUD_FIXTURES/instances-describe-auth.stderr" >&2
        exit 1
        ;;
      "")
        echo RUNNING
        ;;
      *)
        printf '%s\n' "$status"
        ;;
    esac
    exit 0
    ;;
  "compute instances start" | "compute instances stop" | "compute instances resume")
    if [ "$4" = "$GCLOUD_POWER_FAIL" ]; then
      echo "ERROR: (gcloud.compute.instances.$3) could not $3 $4" >&2
      exit 1
    fi
    exit 0
    ;;
esac
case "$1 $2" in
  "compute ssh")
    if [ -n "$GCLOUD_SSH_SIGNAL" ]; then
      kill -TERM $$
    fi
    exit "${GCLOUD_SSH_EXIT:-0}"
    ;;
  "auth list")
    printf '%s\n' "${GCLOUD_ACCOUNT-alice-example@example.org}"
    exit 0
    ;;
  "auth print-access-token")
    if [ "${GCLOUD_TOKEN_EXIT:-0}" = 0 ]; then
      echo fake-token
      exit 0
    fi
    cat "$GCLOUD_FIXTURES/auth-print-access-token-no-credentials.stderr" >&2
    exit "$GCLOUD_TOKEN_EXIT"
    ;;
  "projects list")
    cat "$GCLOUD_FIXTURES/${GCLOUD_PROJECTS:-projects-list.json}"
    exit 0
    ;;
  "compute instances")
    if [ -n "$GCLOUD_SIDE_ENTRY" ]; then
      printf '%s\n' "$GCLOUD_SIDE_ENTRY" >> "$HPDS_CONFIG_DIR/gcp.toml"
    fi
    if [ "${GCLOUD_INSTANCES_EXIT:-0}" = 0 ]; then
      cat "$GCLOUD_FIXTURES/${GCLOUD_INSTANCES:-instances-list.json}"
      exit 0
    fi
    cat "$GCLOUD_FIXTURES/instances-list-compute-disabled.stderr" >&2
    exit "$GCLOUD_INSTANCES_EXIT"
    ;;
esac
echo "unexpected gcloud call: $*" >&2
exit 3
"#;

struct GcpEnv {
    /// Keeps the temp dir alive for the duration of the test.
    _tmp: tempfile::TempDir,
    config_dir: PathBuf,
    log: PathBuf,
    gcloud: PathBuf,
    path: std::ffi::OsString,
}

fn setup() -> GcpEnv {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let shim_dir = tmp.path().join("bin");
    fs::create_dir(&shim_dir).expect("create shim dir");
    let gcloud = shim_dir.join("gcloud");
    write_executable_shim(&gcloud, GCLOUD_SHIM);

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(shim_dir).chain(std::env::split_paths(&orig_path)))
            .expect("join PATH");

    GcpEnv {
        config_dir: tmp.path().join("config"),
        log: tmp.path().join("gcloud.log"),
        gcloud,
        path,
        _tmp: tmp,
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tool-output/gcloud")
}

fn hpds(env: &GcpEnv) -> Command {
    let mut cmd = Command::cargo_bin("hpds").expect("hpds binary should build");
    cmd.env("PATH", &env.path)
        .env("HPDS_GCLOUD", &env.gcloud)
        .env("HPDS_CONFIG_DIR", &env.config_dir)
        .env("GCLOUD_SHIM_LOG", &env.log)
        .env("GCLOUD_FIXTURES", fixtures())
        .env("NO_COLOR", "1");
    cmd
}

fn gcloud_log(env: &GcpEnv) -> Vec<String> {
    fs::read_to_string(&env.log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn registry_path(env: &GcpEnv) -> PathBuf {
    env.config_dir.join("gcp.toml")
}

fn registry(env: &GcpEnv) -> toml::Value {
    let text = fs::read_to_string(registry_path(env)).expect("gcp.toml should exist");
    toml::from_str(&text).expect("gcp.toml should parse")
}

fn saved(env: &GcpEnv, nickname: &str) -> Option<(String, String, String)> {
    let value = registry(env);
    let entry = value.get("instances")?.get(nickname)?;
    let field = |key: &str| entry.get(key)?.as_str().map(str::to_string);
    Some((field("project")?, field("zone")?, field("instance")?))
}

fn write_registry(env: &GcpEnv, text: &str) {
    fs::create_dir_all(&env.config_dir).expect("create config dir");
    fs::write(registry_path(env), text).expect("write gcp.toml");
}

const TWO_ENTRIES: &str = r#"[instances.alpha]
project = "example-lab-analysis"
zone = "us-west1-b"
instance = "alpha-workbench"

[instances.beta]
project = "example-lab-analysis"
zone = "us-central1-a"
instance = "beta-gpu-box"
"#;

#[test]
fn add_with_every_flag_saves_without_listing() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "alpha-workbench",
            "--zone",
            "us-west1-b",
            "--name",
            "alpha",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha"))
        .stdout(predicate::str::contains("hpds gcp ssh alpha"));

    assert_eq!(
        saved(&env, "alpha"),
        Some((
            "example-lab-analysis".into(),
            "us-west1-b".into(),
            "alpha-workbench".into()
        ))
    );
    let log = gcloud_log(&env);
    assert!(
        log.iter().any(|line| line.starts_with("gcloud auth list")),
        "log was: {log:?}"
    );
    assert!(
        log.iter()
            .any(|line| line == "gcloud auth print-access-token"),
        "log was: {log:?}"
    );
    assert!(
        !log.iter()
            .any(|line| line.contains("instances list") || line.contains("projects list")),
        "log was: {log:?}"
    );
}

#[test]
fn add_without_zone_looks_it_up_and_defaults_the_nickname() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "beta-gpu-box",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("hpds gcp ssh beta-gpu-box"));

    assert_eq!(
        saved(&env, "beta-gpu-box"),
        Some((
            "example-lab-analysis".into(),
            "us-central1-a".into(),
            "beta-gpu-box".into()
        ))
    );
    assert!(
        gcloud_log(&env).contains(
            &"gcloud compute instances list --project example-lab-analysis --format=json"
                .to_string()
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn add_with_an_ambiguous_instance_asks_for_zone() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "alpha-workbench",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("us-west1-b"))
        .stderr(predicate::str::contains("us-west1-c"))
        .stderr(predicate::str::contains("--zone"));
    assert!(!registry_path(&env).exists());
}

#[test]
fn add_with_an_unknown_instance_lists_the_project_instances() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gamma"))
        .stderr(predicate::str::contains("alpha-workbench, beta-gpu-box"));
}

#[test]
fn add_in_a_project_without_instances_errors() {
    let env = setup();
    hpds(&env)
        .env("GCLOUD_INSTANCES", "instances-list-empty.json")
        .args([
            "gcp",
            "add",
            "--project",
            "sandbox-project-42",
            "--instance",
            "anything",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no VM instances"))
        .stderr(predicate::str::contains("hint:"));
}

#[test]
fn add_in_a_project_without_compute_explains() {
    let env = setup();
    hpds(&env)
        .env("GCLOUD_INSTANCES_EXIT", "1")
        .args([
            "gcp",
            "add",
            "--project",
            "sandbox-project-42",
            "--instance",
            "anything",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Compute Engine API"))
        .stderr(predicate::str::contains("has not been used in project"))
        .stderr(predicate::str::contains("hint:"));
}

#[test]
fn add_without_gcloud_points_at_the_installer() {
    let env = setup();
    let missing = env.config_dir.join("no-such-gcloud");
    hpds(&env)
        .env("HPDS_GCLOUD", &missing)
        .args([
            "gcp",
            "add",
            "--project",
            "p",
            "--instance",
            "i",
            "--zone",
            "z",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "https://cloud.google.com/sdk/docs/install",
        ))
        .stderr(predicate::str::contains("hint:"));
    assert!(!registry_path(&env).exists());
}

#[test]
fn add_with_invalid_credentials_non_interactive_errors_without_login() {
    let env = setup();
    hpds(&env)
        .env("GCLOUD_TOKEN_EXIT", "1")
        .args([
            "gcp",
            "add",
            "--project",
            "p",
            "--instance",
            "i",
            "--zone",
            "z",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alice-example@example.org"))
        .stderr(predicate::str::contains(
            "does not have any valid credentials",
        ))
        .stderr(predicate::str::contains("gcloud auth login"));
    let log = gcloud_log(&env);
    assert!(
        !log.iter().any(|line| line == "gcloud auth login"),
        "log was: {log:?}"
    );
    assert!(!registry_path(&env).exists());
}

#[test]
fn add_without_an_active_account_non_interactive_errors() {
    let env = setup();
    hpds(&env)
        .env("GCLOUD_ACCOUNT", "")
        .args([
            "gcp",
            "add",
            "--project",
            "p",
            "--instance",
            "i",
            "--zone",
            "z",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gcloud auth login"));
}

#[test]
fn add_refuses_to_replace_a_saved_nickname_without_force() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "lorem-ipsum-study",
            "--instance",
            "delta",
            "--zone",
            "us-east1-b",
            "--name",
            "alpha",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alpha"))
        .stderr(predicate::str::contains("--force"));
    assert_eq!(
        saved(&env, "alpha"),
        Some((
            "example-lab-analysis".into(),
            "us-west1-b".into(),
            "alpha-workbench".into()
        ))
    );
}

#[test]
fn add_with_force_replaces_a_saved_nickname() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "lorem-ipsum-study",
            "--instance",
            "delta",
            "--zone",
            "us-east1-b",
            "--name",
            "alpha",
            "--force",
        ])
        .assert()
        .success();
    assert_eq!(
        saved(&env, "alpha"),
        Some((
            "lorem-ipsum-study".into(),
            "us-east1-b".into(),
            "delta".into()
        ))
    );
    assert!(saved(&env, "beta").is_some());
}

#[test]
fn add_rejects_an_empty_nickname() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "p",
            "--instance",
            "i",
            "--zone",
            "z",
            "--name",
            "  ",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hint:"));
    assert!(!registry_path(&env).exists());
}

#[test]
fn a_malformed_registry_names_its_path() {
    let env = setup();
    write_registry(&env, "[instances.alpha\n");
    hpds(&env)
        .args(["gcp", "remove", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gcp.toml"))
        .stderr(predicate::str::contains("hint:"));
}

#[test]
fn remove_forgets_one_nickname_without_calling_gcloud() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "remove", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha"));
    assert_eq!(saved(&env, "alpha"), None);
    assert!(saved(&env, "beta").is_some());
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn remove_of_an_unknown_nickname_lists_the_saved_ones() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "remove", "gamma"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gamma"))
        .stderr(predicate::str::contains("alpha, beta"));
}

#[test]
fn remove_with_nothing_saved_points_at_add() {
    let env = setup();
    hpds(&env)
        .args(["gcp", "remove", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hpds gcp add"));
}

#[test]
fn remove_without_a_nickname_non_interactive_asks_for_one() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "remove"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("non-interactively"))
        .stderr(predicate::str::contains("alpha, beta"))
        .stderr(predicate::str::contains("hpds gcp remove <NICK>"));
    assert!(saved(&env, "alpha").is_some());
}

#[test]
fn add_with_no_visible_projects_errors() {
    let env = setup();
    hpds(&env)
        .env("GCLOUD_PROJECTS", "projects-list-empty.json")
        .args(["gcp", "add"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot see any GCP projects"))
        .stderr(predicate::str::contains("hint:"));
    assert!(!registry_path(&env).exists());
}

#[test]
fn re_adding_an_identical_entry_succeeds_without_force() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "alpha-workbench",
            "--zone",
            "us-west1-b",
            "--name",
            "alpha",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("hpds gcp ssh alpha"));
    assert_eq!(
        saved(&env, "alpha"),
        Some((
            "example-lab-analysis".into(),
            "us-west1-b".into(),
            "alpha-workbench".into()
        ))
    );
    assert!(saved(&env, "beta").is_some());
}

#[test]
fn add_keeps_an_entry_saved_while_it_was_running() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env(
            "GCLOUD_SIDE_ENTRY",
            "[instances.gamma]\nproject = \"lorem-ipsum-study\"\nzone = \"us-east1-b\"\ninstance = \"gamma-box\"",
        )
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "beta-gpu-box",
            "--name",
            "delta",
        ])
        .assert()
        .success();
    assert!(saved(&env, "delta").is_some());
    assert_eq!(
        saved(&env, "gamma"),
        Some((
            "lorem-ipsum-study".into(),
            "us-east1-b".into(),
            "gamma-box".into()
        ))
    );
    assert!(saved(&env, "alpha").is_some());
}

#[test]
fn add_trims_padded_flag_values() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            " example-lab-analysis",
            "--instance",
            "alpha-workbench ",
            "--zone",
            " us-west1-b ",
        ])
        .assert()
        .success();
    assert_eq!(
        saved(&env, "alpha-workbench"),
        Some((
            "example-lab-analysis".into(),
            "us-west1-b".into(),
            "alpha-workbench".into()
        ))
    );
    hpds(&env)
        .args(["gcp", "remove", "alpha-workbench"])
        .assert()
        .success();
}

#[test]
fn add_rejects_a_blank_project_before_calling_gcloud() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            " ",
            "--instance",
            "i",
            "--zone",
            "z",
            "--name",
            "ok",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--project"))
        .stderr(predicate::str::contains("hint:"));
    assert!(!registry_path(&env).exists());
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn add_rejects_an_instance_that_reads_as_a_flag() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "p",
            "--instance=-x",
            "--zone",
            "z",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--instance"))
        .stderr(predicate::str::contains("hint:"));
    assert!(!registry_path(&env).exists());
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

const FOUR_ENTRIES: &str = r#"[instances.alpha]
project = "example-lab-analysis"
zone = "us-west1-b"
instance = "alpha-workbench"

[instances.beta]
project = "example-lab-analysis"
zone = "us-central1-a"
instance = "beta-gpu-box"

[instances.delta]
project = "lorem-ipsum-study"
zone = "us-east1-b"
instance = "delta-box"

[instances.gamma]
project = "lorem-ipsum-study"
zone = "us-east1-b"
instance = "gamma-box"
"#;

const MIXED_STATUSES: &str = "beta-gpu-box=TERMINATED\ngamma-box=NOT_FOUND\ndelta-box=AUTH";

fn line_with<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines()
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line starting with {start:?} in:\n{text}"))
}

fn ran(env: &GcpEnv, line: &str) -> bool {
    gcloud_log(env).iter().any(|logged| logged == line)
}

fn ran_ssh(env: &GcpEnv) -> bool {
    gcloud_log(env)
        .iter()
        .any(|logged| logged.starts_with("gcloud compute ssh"))
}

#[test]
fn list_shows_each_saved_instance_with_its_status() {
    let env = setup();
    write_registry(&env, FOUR_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_STATUSES", MIXED_STATUSES)
        .args(["gcp", "list"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    let names: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(names, ["NAME", "alpha", "beta", "delta", "gamma"]);
    let header = line_with(&stdout, "NAME");
    for column in ["INSTANCE", "STATUS", "ZONE", "PROJECT"] {
        assert!(header.contains(column), "header was: {header}");
    }
    let alpha = line_with(&stdout, "alpha");
    for field in [
        "alpha-workbench",
        "RUNNING",
        "us-west1-b",
        "example-lab-analysis",
    ] {
        assert!(alpha.contains(field), "line was: {alpha}");
    }
    assert!(line_with(&stdout, "beta").contains("TERMINATED"));
    assert!(line_with(&stdout, "gamma").contains("NOT_CREATED"));
    assert!(line_with(&stdout, "delta").contains("UNAVAILABLE"));

    assert!(
        stderr.contains("There was a problem refreshing your current auth tokens"),
        "stderr was: {stderr}"
    );
    assert!(stderr.contains("`delta`"), "stderr was: {stderr}");
    assert!(stderr.contains("gcloud auth login"), "stderr was: {stderr}");

    assert!(ran(
        &env,
        "gcloud compute instances describe alpha-workbench --zone us-west1-b \
         --project example-lab-analysis --format=value(status)"
    ));
    // Listing works without a working login, so it skips the preflight.
    assert!(
        !ran(&env, "gcloud auth print-access-token"),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn list_as_json_reports_every_row() {
    let env = setup();
    write_registry(&env, FOUR_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_STATUSES", MIXED_STATUSES)
        .args(["gcp", "list", "--format", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let statuses: Vec<&str> = json["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        ["RUNNING", "TERMINATED", "UNAVAILABLE", "NOT_CREATED"]
    );
}

#[test]
fn list_with_nothing_saved_points_at_add() {
    let env = setup();
    hpds(&env)
        .args(["gcp", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("hpds gcp add"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn start_runs_gcloud_start_for_the_nickname() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=TERMINATED")
        .args(["gcp", "start", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha"));
    assert!(
        ran(
            &env,
            "gcloud compute instances start alpha-workbench --zone us-west1-b --project example-lab-analysis"
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn stop_runs_gcloud_stop_for_the_nickname() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env).args(["gcp", "stop", "beta"]).assert().success();
    assert!(
        ran(
            &env,
            "gcloud compute instances stop beta-gpu-box --zone us-central1-a --project example-lab-analysis"
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.contains("alpha-workbench")),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn a_failed_start_is_an_error() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=TERMINATED")
        .env("GCLOUD_POWER_FAIL", "alpha-workbench")
        .args(["gcp", "start", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alpha"))
        .stderr(predicate::str::contains("hint:"));
}

#[test]
fn start_without_a_nickname_non_interactive_names_the_usage() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "start"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alpha, beta"))
        .stderr(predicate::str::contains("hpds gcp start <NICK>"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn stop_of_an_unknown_nickname_lists_the_saved_ones() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "stop", "gamma"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gamma"))
        .stderr(predicate::str::contains("alpha, beta"));
}

#[test]
fn stop_all_carries_on_past_a_failure_and_exits_non_zero() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_POWER_FAIL", "alpha-workbench")
        .args(["gcp", "stop", "--all"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("stopped `beta`"))
        .stderr(predicate::str::contains("alpha"))
        .stderr(predicate::str::contains("hint:"));
    for line in [
        "gcloud compute instances stop alpha-workbench --zone us-west1-b --project example-lab-analysis",
        "gcloud compute instances stop beta-gpu-box --zone us-central1-a --project example-lab-analysis",
    ] {
        assert!(ran(&env, line), "log was: {:?}", gcloud_log(&env));
    }
}

#[test]
fn stop_all_stops_every_saved_instance() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "stop", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("stopped `alpha`"))
        .stdout(predicate::str::contains("stopped `beta`"));
}

#[test]
fn stop_all_refuses_a_nickname_too() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "stop", "alpha", "--all"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--all"))
        .stderr(predicate::str::contains("cannot be used with"));
    assert!(gcloud_log(&env).is_empty());
}

#[test]
fn ssh_forwards_the_rstudio_and_code_server_ports() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env).args(["gcp", "ssh", "alpha"]).assert().success();
    assert!(
        ran(
            &env,
            "gcloud compute ssh alpha-workbench --zone us-west1-b --project example-lab-analysis \
             -- -L 8787:localhost:8787 -L 8080:localhost:8080"
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
    assert!(ran(
        &env,
        "gcloud compute instances describe alpha-workbench --zone us-west1-b \
         --project example-lab-analysis --format=value(status)"
    ));
}

#[test]
fn ssh_with_no_ports_forwards_nothing() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "ssh", "alpha", "--no-ports"])
        .assert()
        .success();
    assert!(
        ran(
            &env,
            "gcloud compute ssh alpha-workbench --zone us-west1-b --project example-lab-analysis"
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn ssh_to_a_stopped_instance_non_interactive_points_at_start() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=TERMINATED")
        .args(["gcp", "ssh", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("TERMINATED"))
        .stderr(predicate::str::contains("hpds gcp start alpha"));
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.starts_with("gcloud compute instances start")),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn ssh_passes_on_the_ssh_exit_code_without_its_own_error() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_EXIT", "3")
        .args(["gcp", "ssh", "alpha"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("error:").not());
}

#[test]
fn ssh_to_an_unknown_nickname_lists_the_saved_ones() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "ssh", "gamma"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alpha, beta"));
    assert!(gcloud_log(&env).is_empty());
}

#[test]
fn ssh_to_an_instance_that_no_longer_exists_points_at_remove() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=NOT_FOUND")
        .args(["gcp", "ssh", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hpds gcp remove alpha"));
    assert!(!ran_ssh(&env));
}

#[test]
fn add_with_a_dangling_registry_link_fails_before_calling_gcloud() {
    let env = setup();
    fs::create_dir_all(&env.config_dir).expect("create config dir");
    std::os::unix::fs::symlink(env.config_dir.join("missing.toml"), registry_path(&env))
        .expect("create dangling link");
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "example-lab-analysis",
            "--instance",
            "alpha-workbench",
            "--zone",
            "us-west1-b",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("gcp.toml"))
        .stderr(predicate::str::contains("missing.toml"))
        .stderr(predicate::str::contains("hint:"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn list_without_gcloud_shows_every_row_unavailable_with_the_install_hint() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let missing = env.config_dir.join("no-such-dir").join("gcloud");
    let output = hpds(&env)
        .env("HPDS_GCLOUD", &missing)
        .args(["gcp", "list"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for name in ["alpha", "beta"] {
        assert!(
            line_with(&stdout, name).contains("UNAVAILABLE"),
            "stdout was: {stdout}"
        );
    }
    assert!(stderr.contains("2 saved instances"), "stderr was: {stderr}");
    assert!(
        stderr.contains(
            "hint: install the Google Cloud CLI from https://cloud.google.com/sdk/docs/install"
        ),
        "stderr was: {stderr}"
    );

    let output = hpds(&env)
        .env("HPDS_GCLOUD", &missing)
        .args(["gcp", "list", "--format", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = json["instances"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["status"], "UNAVAILABLE");
        let error = row["error"].as_str().unwrap();
        assert!(error.contains("could not run"), "error was: {error}");
    }
}

#[test]
fn list_with_a_gcloud_that_cannot_run_hints_at_the_executable() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    fs::create_dir_all(&env.config_dir).unwrap();
    let not_executable = env.config_dir.join("gcloud");
    fs::write(&not_executable, "#!/bin/sh\nexit 0\n").unwrap();
    let output = hpds(&env)
        .env("HPDS_GCLOUD", &not_executable)
        .args(["gcp", "list"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        line_with(&stdout, "alpha").contains("UNAVAILABLE"),
        "stdout was: {stdout}"
    );
    assert!(stderr.contains("gcloud --version"), "stderr was: {stderr}");
    assert!(!stderr.contains("project and zone"), "stderr was: {stderr}");
}

#[test]
fn stop_all_with_nothing_saved_points_at_add() {
    let env = setup();
    hpds(&env)
        .args(["gcp", "stop", "--all"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no GCP instances are saved"))
        .stderr(predicate::str::contains("hpds gcp add"));
    assert!(gcloud_log(&env).is_empty());
}

#[test]
fn ssh_ended_by_a_signal_is_an_error_saying_so() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_SIGNAL", "1")
        .args(["gcp", "ssh", "alpha"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("interrupted"))
        .stderr(predicate::str::contains("hpds gcp ssh alpha"));
    assert!(ran_ssh(&env));
}

const UPDATE_SSH: &str = "gcloud compute ssh alpha-workbench --zone us-west1-b --project example-lab-analysis \
     --command bash -o pipefail -c 'curl -fsSL \
     https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/update.sh | bash'";

#[test]
fn update_runs_the_lab_update_script_over_ssh() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "update", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("~/hpds-setup.log"))
        .stdout(predicate::str::contains("reboot"));
    assert!(ran(&env, UPDATE_SSH), "log was: {:?}", gcloud_log(&env));
    assert!(ran(
        &env,
        "gcloud compute instances describe alpha-workbench --zone us-west1-b \
         --project example-lab-analysis --format=value(status)"
    ));
}

#[test]
fn a_failed_update_points_at_the_log_on_the_instance() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_EXIT", "1")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("~/hpds-setup.log"))
        .stderr(predicate::str::contains("hint:"))
        .stderr(predicate::str::contains("hpds gcp update alpha"));
    assert!(ran(&env, UPDATE_SSH), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn an_update_that_cannot_connect_says_so() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_EXIT", "255")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed or was lost"))
        .stderr(predicate::str::contains("~/hpds-setup.log"))
        .stderr(predicate::str::contains("hpds gcp ssh alpha"));
}

#[test]
fn an_update_ended_by_a_signal_is_an_error_saying_so() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_SIGNAL", "1")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("interrupted"))
        .stderr(predicate::str::contains("~/hpds-setup.log"));
}

#[test]
fn update_of_a_stopped_instance_non_interactive_points_at_start() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=TERMINATED")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("TERMINATED"))
        .stderr(predicate::str::contains("hpds gcp start alpha"));
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn update_of_a_stopping_instance_says_to_rerun_the_update() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=STOPPING")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("STOPPING"))
        .stderr(predicate::str::contains("hpds gcp update alpha"));
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn update_of_an_instance_that_no_longer_exists_points_at_remove() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=NOT_FOUND")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hpds gcp remove alpha"));
    assert!(!ran_ssh(&env));
}

#[test]
fn update_without_a_nickname_non_interactive_names_the_usage() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "update"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("alpha, beta"))
        .stderr(predicate::str::contains("hpds gcp update <NICK>"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

fn ran_power_change(env: &GcpEnv) -> bool {
    gcloud_log(env).iter().any(|line| {
        line.starts_with("gcloud compute instances start")
            || line.starts_with("gcloud compute instances resume")
    })
}

#[test]
fn start_resumes_a_suspended_instance() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=SUSPENDED")
        .args(["gcp", "start", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("resumed `alpha`"));
    assert!(
        ran(
            &env,
            "gcloud compute instances resume alpha-workbench --zone us-west1-b --project example-lab-analysis"
        ),
        "log was: {:?}",
        gcloud_log(&env)
    );
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.starts_with("gcloud compute instances start")),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn start_of_a_running_instance_says_so_and_changes_nothing() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "start", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("already RUNNING"));
    assert!(!ran_power_change(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn start_of_an_instance_on_its_way_up_changes_nothing() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=STAGING")
        .args(["gcp", "start", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("STAGING"));
    assert!(!ran_power_change(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn start_of_an_instance_on_its_way_down_says_to_wait_and_rerun() {
    for status in ["STOPPING", "PENDING_STOP", "SUSPENDING"] {
        let env = setup();
        write_registry(&env, TWO_ENTRIES);
        hpds(&env)
            .env("GCLOUD_STATUSES", format!("alpha-workbench={status}"))
            .args(["gcp", "start", "alpha"])
            .assert()
            .failure()
            .stderr(predicate::str::contains(status))
            .stderr(predicate::str::contains("wait"))
            .stderr(predicate::str::contains("hpds gcp start alpha"));
        assert!(!ran_power_change(&env), "log was: {:?}", gcloud_log(&env));
    }
}

#[test]
fn start_of_an_instance_that_no_longer_exists_points_at_remove() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=NOT_FOUND")
        .args(["gcp", "start", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hpds gcp remove alpha"));
    assert!(!ran_power_change(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn start_without_a_status_carries_gcloud_complaint() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=AUTH")
        .args(["gcp", "start", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "could not get the status of `alpha`",
        ))
        .stderr(predicate::str::contains("gcloud auth login"));
    assert!(!ran_power_change(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn a_failed_resume_from_start_points_at_start() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=SUSPENDED")
        .env("GCLOUD_POWER_FAIL", "alpha-workbench")
        .args(["gcp", "start", "alpha"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("could not resume `alpha`"))
        .stderr(predicate::str::contains(
            "retry with `hpds gcp start alpha`",
        ))
        .stderr(predicate::str::contains("hpds gcp ssh").not());
}

#[test]
fn ssh_and_update_of_a_suspended_instance_non_interactive_point_at_start() {
    for command in ["ssh", "update"] {
        let env = setup();
        write_registry(&env, TWO_ENTRIES);
        hpds(&env)
            .env("GCLOUD_STATUSES", "alpha-workbench=SUSPENDED")
            .args(["gcp", command, "alpha"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("SUSPENDED"))
            .stderr(predicate::str::contains("`hpds gcp start alpha`"))
            .stderr(predicate::str::contains("gcloud compute instances resume").not());
        assert!(!ran_ssh(&env), "{command}: log was: {:?}", gcloud_log(&env));
        assert!(
            !ran_power_change(&env),
            "{command}: log was: {:?}",
            gcloud_log(&env)
        );
    }
}
