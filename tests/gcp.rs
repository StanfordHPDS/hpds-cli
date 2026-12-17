//! Integration tests for the `hpds gcp` commands.
//!
//! These tests never call the real `gcloud`: the internal `HPDS_GCLOUD`
//! override points hpds at a shim script, which also sits first on `PATH`
//! as a second line of defense. The shim logs its argv to
//! `$GCLOUD_SHIM_LOG` and answers from the synthetic fixtures under
//! `tests/fixtures/tool-output/gcloud/`, driven by env vars
//! (`GCLOUD_ACCOUNT`, `GCLOUD_TOKEN_EXIT` with the stderr fixture named by
//! `GCLOUD_TOKEN_STDERR`, `GCLOUD_PROJECTS`,
//! `GCLOUD_INSTANCES`, `GCLOUD_INSTANCES_EXIT`, and `GCLOUD_SIDE_ENTRY`,
//! which the instance listing appends to the registry to stand in for a
//! concurrent `hpds gcp add`). `instances describe` answers RUNNING unless
//! `GCLOUD_STATUSES` holds an `instance=STATUS` line for the instance, where
//! the status `NOT_FOUND`, `AUTH`, or `VPC` makes it fail with the
//! matching fixture. `instances start|stop|resume` fails for the instance
//! named by `GCLOUD_POWER_FAIL` (every instance when it is `all`), printing
//! the fixture named by `GCLOUD_POWER_STDERR` when it is set. `instances create` copies the registry as it stands
//! to `$GCLOUD_SHIM_LOG.at-create`, then appends `GCLOUD_SIDE_ENTRY` to it
//! (standing in for an `hpds gcp add` while the create ran), and exits
//! with `GCLOUD_CREATE_EXIT`, printing gcloud's recorded create output when
//! it succeeds and a warning and an error when it fails. The ssh probe
//! (`compute ssh ... --command cat /proc/sys/kernel/random/boot_id`) fails
//! with 255 and the recorded output of a refused connection (or the
//! fixture named by `GCLOUD_PROBE_STDERR`) for its first
//! `GCLOUD_PROBE_FAILS` runs; after that it prints the next boot id of the
//! space-separated `GCLOUD_BOOT_IDS` (the last one repeats), and once it
//! succeeds the shim deletes itself when `GCLOUD_VANISH_AFTER_PROBE` is
//! set. Reading the setup log (`compute ssh ... hpds-setup.log`) prints the
//! fixture named by `GCLOUD_LOG`, or fails like a refused connection with
//! `GCLOUD_LOG_EXIT`. Any other `compute ssh` prints
//! `GCLOUD_SSH_OUTPUT` on stdout and `GCLOUD_SSH_STDERR` on stderr and
//! exits with `GCLOUD_SSH_EXIT`, or is killed by SIGTERM when
//! `GCLOUD_SSH_SIGNAL` is set.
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
      VPC)
        cat "$GCLOUD_FIXTURES/instances-describe-vpc-sc.stderr" >&2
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
  "compute instances create")
    if [ -f "$HPDS_CONFIG_DIR/gcp.toml" ]; then
      cp "$HPDS_CONFIG_DIR/gcp.toml" "$GCLOUD_SHIM_LOG.at-create"
    fi
    if [ -n "$GCLOUD_SIDE_ENTRY" ]; then
      mkdir -p "$HPDS_CONFIG_DIR"
      printf '%s\n' "$GCLOUD_SIDE_ENTRY" >> "$HPDS_CONFIG_DIR/gcp.toml"
    fi
    if [ "${GCLOUD_CREATE_EXIT:-0}" != 0 ]; then
      echo "WARNING: You have selected a disk size of under [200GB]." >&2
      echo "ERROR: (gcloud.compute.instances.create) Could not fetch resource: quota exceeded" >&2
      exit "$GCLOUD_CREATE_EXIT"
    fi
    cat "$GCLOUD_FIXTURES/instances-create.stdout"
    cat "$GCLOUD_FIXTURES/instances-create.stderr" >&2
    exit 0
    ;;
  "compute instances start" | "compute instances stop" | "compute instances resume")
    if [ "$4" = "$GCLOUD_POWER_FAIL" ] || [ "$GCLOUD_POWER_FAIL" = all ]; then
      if [ -n "$GCLOUD_POWER_STDERR" ]; then
        cat "$GCLOUD_FIXTURES/$GCLOUD_POWER_STDERR" >&2
      else
        echo "ERROR: (gcloud.compute.instances.$3) could not $3 $4" >&2
      fi
      exit 1
    fi
    exit 0
    ;;
esac
case "$1 $2" in
  "compute ssh")
    case "$*" in
      *"--command cat /proc/sys/kernel/random/boot_id")
        probes=$(cat "$GCLOUD_SHIM_LOG.probes" 2>/dev/null || echo 0)
        probes=$((probes + 1))
        echo "$probes" > "$GCLOUD_SHIM_LOG.probes"
        if [ "$probes" -le "${GCLOUD_PROBE_FAILS:-0}" ]; then
          cat "$GCLOUD_FIXTURES/${GCLOUD_PROBE_STDERR:-compute-ssh-refused.stderr}" >&2
          exit 255
        fi
        if [ -n "$GCLOUD_VANISH_AFTER_PROBE" ]; then
          rm -f "$0"
        fi
        answer=$((probes - ${GCLOUD_PROBE_FAILS:-0}))
        set -- ${GCLOUD_BOOT_IDS:-0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60}
        if [ "$answer" -gt $# ]; then
          answer=$#
        fi
        eval "printf '%s\n' \"\${$answer}\""
        exit 0
        ;;
      *"hpds-setup.log"*)
        if [ "${GCLOUD_LOG_EXIT:-0}" != 0 ]; then
          cat "$GCLOUD_FIXTURES/compute-ssh-refused.stderr" >&2
          exit "$GCLOUD_LOG_EXIT"
        fi
        if [ -n "$GCLOUD_LOG" ]; then
          cat "$GCLOUD_FIXTURES/$GCLOUD_LOG"
        fi
        exit 0
        ;;
    esac
    if [ -n "$GCLOUD_SSH_OUTPUT" ]; then
      printf '%s\n' "$GCLOUD_SSH_OUTPUT"
    fi
    if [ -n "$GCLOUD_SSH_STDERR" ]; then
      printf '%s\n' "$GCLOUD_SSH_STDERR" >&2
    fi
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
      # Like gcloud, print the token unless --format=none suppresses it.
      if [ "$3" != "--format=none" ]; then
        echo fake-token
      fi
      exit 0
    fi
    cat "$GCLOUD_FIXTURES/${GCLOUD_TOKEN_STDERR:-auth-print-access-token-no-credentials.stderr}" >&2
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
        .env("HPDS_GCP_SSH_RETRY_DELAY_MS", "0")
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
            .any(|line| line == "gcloud auth print-access-token --format=none"),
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
    assert!(
        position(&env, "gcloud auth print-access-token --format=none")
            < position(
                &env,
                "gcloud compute instances describe alpha-workbench --zone us-west1-b \
                 --project example-lab-analysis --format=value(status)"
            ),
        "the login is checked first; log was: {:?}",
        gcloud_log(&env)
    );
}

/// What gcloud says when its login needs a reauthentication it cannot ask
/// for outside a terminal.
const REAUTH: &str = "auth-print-access-token-expired.stderr";

#[test]
fn list_checks_the_login_before_any_status() {
    let env = setup();
    write_registry(&env, FOUR_ENTRIES);
    for format in ["text", "json"] {
        let output = hpds(&env)
            .env("GCLOUD_TOKEN_EXIT", "1")
            .env("GCLOUD_TOKEN_STDERR", REAUTH)
            .args(["gcp", "list", "--format", format])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{format}");
        let (stdout, stderr) = texts(&output);
        assert!(stdout.is_empty(), "{format}; stdout was:\n{stdout}");
        assert!(
            stderr.contains(
                "error: gcloud's login for alice-example@example.org does not work: \
                 There was a problem refreshing your current auth tokens: Reauthentication failed. \
                 cannot prompt during non-interactive execution."
            ),
            "{format}; stderr was:\n{stderr}"
        );
        assert!(
            stderr.contains("hint: run `gcloud auth login`"),
            "{format}; stderr was:\n{stderr}"
        );
        assert_eq!(
            stderr.matches("error:").count(),
            1,
            "{format}; stderr was:\n{stderr}"
        );
    }
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.starts_with("gcloud compute instances describe")),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn list_explains_a_refusal_from_outside_the_stanford_network_once() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=VPC\nbeta-gpu-box=VPC")
        .args(["gcp", "list"])
        .output()
        .unwrap();
    assert!(output.status.success(), "output was: {output:?}");
    let (stdout, stderr) = texts(&output);
    for name in ["alpha", "beta"] {
        assert!(
            line_with(&stdout, name).contains("UNAVAILABLE"),
            "stdout was:\n{stdout}"
        );
    }
    assert!(
        stderr.contains(
            "could not get the status of 2 saved instances, shown as UNAVAILABLE: \
             the Nero projects accept requests only from the Stanford network"
        ),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry"),
        "stderr was:\n{stderr}"
    );
    assert!(!stderr.contains("gcloud said for"), "stderr was:\n{stderr}");
    assert!(
        !stderr.contains("vpcServiceControlsUniqueIdentifier"),
        "stderr was:\n{stderr}"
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

/// gcloud's refusal of a stop from outside the network a project accepts
/// requests from.
const STOP_REFUSED: &str = "instances-stop-vpc-sc.stderr";

#[test]
fn a_refused_stop_explains_the_stanford_network() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_POWER_FAIL", "alpha-workbench")
        .env("GCLOUD_POWER_STDERR", STOP_REFUSED)
        .args(["gcp", "stop", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (_, stderr) = texts(&output);
    for expected in [
        "error: could not stop `alpha`",
        "- Request is prohibited by organization's policy. This command is authenticated as alice-example@example.org",
        "caused by: the Nero projects accept requests only from the Stanford network",
        "hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    for gone in [
        "vpcServiceControlsUniqueIdentifier",
        "fix what gcloud reports",
    ] {
        assert!(!stderr.contains(gone), "{gone}; stderr was:\n{stderr}");
    }
}

#[test]
fn stop_all_explains_a_shared_refusal_once() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_POWER_FAIL", "all")
        .env("GCLOUD_POWER_STDERR", STOP_REFUSED)
        .args(["gcp", "stop", "--all"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (_, stderr) = texts(&output);
    assert!(
        stderr.contains("could not stop 2 of 2 saved instances: `alpha`, `beta`"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("the Nero projects accept requests only from the Stanford network"),
        "stderr was:\n{stderr}"
    );
    assert_eq!(stderr.matches("hint:").count(), 1, "stderr was:\n{stderr}");
    assert!(
        stderr.contains("hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry"),
        "stderr was:\n{stderr}"
    );
    assert!(
        !stderr.contains("vpcServiceControlsUniqueIdentifier"),
        "stderr was:\n{stderr}"
    );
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
fn list_without_gcloud_fails_once_with_the_install_hint() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let missing = env.config_dir.join("no-such-dir").join("gcloud");
    for format in ["text", "json"] {
        let output = hpds(&env)
            .env("HPDS_GCLOUD", &missing)
            .args(["gcp", "list", "--format", format])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{format}");
        let (stdout, stderr) = texts(&output);
        assert!(stdout.is_empty(), "{format}; stdout was:\n{stdout}");
        assert!(
            stderr.contains("the Google Cloud CLI (`gcloud`) is not installed"),
            "{format}; stderr was:\n{stderr}"
        );
        assert!(
            stderr.contains("hint: install it from https://cloud.google.com/sdk/docs/install"),
            "{format}; stderr was:\n{stderr}"
        );
    }
}

#[test]
fn list_with_a_gcloud_that_cannot_run_fails_before_the_table() {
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
    assert!(!output.status.success(), "output was: {output:?}");
    let (stdout, stderr) = texts(&output);
    assert!(stdout.is_empty(), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("installed correctly"),
        "stderr was:\n{stderr}"
    );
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
     --quiet --command bash -o pipefail -c 'curl -fsSL \
     https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/update.sh | bash'";

#[test]
fn update_runs_the_lab_update_script_over_ssh() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "update", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ updated `alpha`"))
        .stdout(predicate::str::contains(
            "    setup log  ~/hpds-setup.log on the instance",
        ));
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
fn an_update_whose_connection_failed_or_was_lost_says_so() {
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
fn start_explains_a_refusal_from_outside_the_stanford_network() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_STATUSES", "alpha-workbench=VPC")
        .args(["gcp", "start", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (_, stderr) = texts(&output);
    for expected in [
        "could not get the status of `alpha`",
        "- Request is prohibited by organization's policy.",
        "caused by: the Nero projects accept requests only from the Stanford network",
        "hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    assert!(
        !stderr.contains("vpcServiceControlsUniqueIdentifier"),
        "stderr was:\n{stderr}"
    );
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

const GAMMA_CREATE: &str = "gcloud compute instances create gamma-box --project=example-lab-analysis \
     --zone=us-east1-b --machine-type=e2-standard-4 \
     --network-interface=network-tier=PREMIUM,stack-type=IPV4_ONLY --maintenance-policy=MIGRATE \
     --provisioning-model=STANDARD \
     --scopes=https://www.googleapis.com/auth/devstorage.read_only,https://www.googleapis.com/auth/logging.write,\
     https://www.googleapis.com/auth/monitoring.write,https://www.googleapis.com/auth/service.management.readonly,\
     https://www.googleapis.com/auth/servicecontrol,https://www.googleapis.com/auth/trace.append,\
     https://www.googleapis.com/auth/bigquery,https://www.googleapis.com/auth/cloud-platform --tags=ssh \
     --create-disk=auto-delete=yes,boot=yes,device-name=gamma-box,image-family=ubuntu-2404-lts-amd64,\
     image-project=ubuntu-os-cloud,mode=rw,size=100,type=pd-balanced --no-shielded-secure-boot \
     --shielded-vtpm --shielded-integrity-monitoring --labels=goog-ec-src=vm_add-gcloud \
     --reservation-affinity=any";

const GAMMA_PROBE: &str = "gcloud compute ssh gamma-box --zone us-east1-b --project example-lab-analysis \
     --quiet --ssh-flag=-oConnectTimeout=10 --command cat /proc/sys/kernel/random/boot_id";

/// The boot id the shim's probe answers by default, and one after a reboot.
const OLD_BOOT: &str = "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60";
const NEW_BOOT: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";

const GAMMA_SETUP: &str = "gcloud compute ssh gamma-box --zone us-east1-b --project example-lab-analysis \
     --quiet --command bash -o pipefail -c 'curl -fsSL \
     https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/setup.sh | bash'";

/// `hpds gcp setup` with every value given, creating `gamma-box` and saving
/// it as `gamma`.
fn setup_gamma(env: &GcpEnv) -> Command {
    let mut cmd = hpds(env);
    cmd.args([
        "gcp",
        "setup",
        "--project",
        "example-lab-analysis",
        "--instance",
        "gamma-box",
        "--zone",
        "us-east1-b",
        "--machine-type",
        "e2-standard-4",
        "--disk-size",
        "100",
        "--name",
        "gamma",
        "--yes",
    ]);
    cmd
}

fn gamma_entry() -> Option<(String, String, String)> {
    Some((
        "example-lab-analysis".into(),
        "us-east1-b".into(),
        "gamma-box".into(),
    ))
}

fn position(env: &GcpEnv, line: &str) -> usize {
    let log = gcloud_log(env);
    log.iter()
        .position(|logged| logged == line)
        .unwrap_or_else(|| panic!("{line:?} was not run; log was: {log:?}"))
}

#[test]
fn setup_creates_the_instance_saves_it_waits_for_ssh_and_runs_the_lab_setup() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_PROBE_FAILS", "1")
        .env("GCLOUD_SSH_OUTPUT", "Installing hpds... done")
        .assert()
        .success()
        .stdout(predicate::str::contains("    ✓ install hpds\n"))
        .stdout(predicate::str::contains("Installing hpds... done").not())
        .stdout(predicate::str::contains("hpds gcp ssh gamma"))
        .stdout(predicate::str::contains("http://localhost:8787"))
        .stdout(predicate::str::contains("hpds gcp stop gamma"));

    assert_eq!(saved(&env, "gamma"), gamma_entry());
    let log = gcloud_log(&env);
    assert_eq!(
        log.iter().filter(|line| *line == GAMMA_PROBE).count(),
        2,
        "the probe must fail once, then succeed; log was: {log:?}"
    );
    let create = position(&env, GAMMA_CREATE);
    let probe = position(&env, GAMMA_PROBE);
    let setup_run = position(&env, GAMMA_SETUP);
    assert!(create < probe && probe < setup_run, "log was: {log:?}");
    assert!(
        position(&env, "gcloud auth print-access-token --format=none") < create,
        "the preflight must run before the create; log was: {log:?}"
    );
    let at_create = fs::read_to_string(env.log.with_extension("log.at-create")).unwrap_or_default();
    assert!(
        !at_create.contains("gamma"),
        "nothing may be saved before the instance exists; registry was: {at_create}"
    );
}

const GAMMA_SUMMARY: &str = "new instance gamma-box
    project   example-lab-analysis
    zone      us-east1-b
    machine   e2-standard-4
    disk      100 GB, Ubuntu 24.04 LTS
    nickname  gamma
It is billed while it runs; stop it with `hpds gcp stop gamma`.
";

const GAMMA_INTERRUPT_NOTE: &str = "If setup is interrupted, save it with \
     `hpds gcp add --project example-lab-analysis --instance gamma-box --name gamma`.\n";

#[test]
fn setup_shows_a_short_summary_before_creating() {
    let env = setup();
    setup_gamma(&env)
        .assert()
        .success()
        .stdout(predicate::str::contains(GAMMA_SUMMARY));
}

#[test]
fn setup_does_not_show_the_create_command_by_default() {
    let env = setup();
    setup_gamma(&env)
        .assert()
        .success()
        .stdout(predicate::str::contains("gcloud compute instances create").not())
        .stdout(predicate::str::contains("--scopes").not());
}

#[test]
fn setup_with_verbose_shows_the_create_command() {
    let env = setup();
    setup_gamma(&env)
        .arg("--verbose")
        .assert()
        .success()
        .stdout(predicate::str::contains(GAMMA_SUMMARY))
        .stdout(predicate::str::contains(
            "gcloud compute instances create gamma-box",
        ))
        .stdout(predicate::str::contains("--machine-type=e2-standard-4"));
}

#[test]
fn setup_shows_how_to_recover_from_an_interruption_on_one_line_even_with_quiet() {
    let env = setup();
    let output = setup_gamma(&env).arg("--quiet").output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(GAMMA_INTERRUPT_NOTE),
        "stdout was: {stdout}"
    );
    let line = stdout
        .lines()
        .find(|line| line.starts_with("If setup is interrupted"))
        .unwrap();
    assert!(line.len() < 120, "the note must stay short: {line}");
    assert!(
        !stdout.contains("new instance gamma-box"),
        "stdout was: {stdout}"
    );
}

#[test]
fn setup_with_yes_uses_the_defaults_for_everything_else() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--yes",
        ])
        .assert()
        .success();
    assert_eq!(
        saved(&env, "gamma-box"),
        Some((
            "example-lab-analysis".into(),
            "us-west1-c".into(),
            "gamma-box".into()
        ))
    );
    let log = gcloud_log(&env);
    let create = log
        .iter()
        .find(|line| line.starts_with("gcloud compute instances create"))
        .unwrap_or_else(|| panic!("no create; log was: {log:?}"));
    for expected in [
        " gamma-box ",
        "--zone=us-west1-c ",
        "--machine-type=n1-standard-8 ",
        ",size=200,",
    ] {
        assert!(create.contains(expected), "{expected}: {create}");
    }
}

#[test]
fn a_failed_create_saves_nothing_and_runs_nothing_more() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_CREATE_EXIT", "1")
        .assert()
        .failure()
        .stdout(predicate::str::contains("✗ 1/4 create instance"))
        .stdout(predicate::str::contains(" 2/4 ").not())
        .stderr(predicate::str::contains(
            "caused by: Could not fetch resource: quota exceeded",
        ))
        .stderr(predicate::str::contains("WARNING").not())
        .stderr(predicate::str::contains("could not create `gamma-box`"))
        .stderr(predicate::str::contains("hint:"))
        .stderr(predicate::str::contains("hpds gcp setup"));
    assert!(!registry_path(&env).exists());
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn setup_non_interactive_without_project_or_instance_names_the_flags() {
    let env = setup();
    hpds(&env)
        .args(["gcp", "setup", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("non-interactively"))
        .stderr(predicate::str::contains("--project"))
        .stderr(predicate::str::contains("--instance"))
        .stderr(predicate::str::contains(
            "hpds gcp setup --project <PROJECT> --instance <INSTANCE> --yes",
        ));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn setup_non_interactive_without_yes_refuses_before_calling_gcloud() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--yes"))
        .stderr(predicate::str::contains("--plan"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
}

#[test]
fn setup_rejects_bad_flag_values_before_calling_gcloud() {
    for (flag, value) in [
        ("--instance", "Gamma_Box"),
        ("--instance", "gamma-"),
        ("--zone", "US-EAST1"),
        ("--machine-type", "e2 standard"),
        ("--project", " "),
        ("--name", "-x"),
    ] {
        let env = setup();
        let flag_value = format!("{flag}={value}");
        let mut args = vec!["gcp", "setup", "--yes", &flag_value];
        for (default_flag, default_value) in [
            ("--project", "--project=example-lab-analysis"),
            ("--instance", "--instance=gamma-box"),
        ] {
            if flag != default_flag {
                args.push(default_value);
            }
        }
        hpds(&env)
            .args(&args)
            .assert()
            .failure()
            .stderr(predicate::str::contains(flag))
            .stderr(predicate::str::contains("hint:"));
        assert!(
            gcloud_log(&env).is_empty(),
            "{flag}={value:?}: log was: {:?}",
            gcloud_log(&env)
        );
    }
}

#[test]
fn setup_rejects_a_disk_size_out_of_range() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--disk-size",
            "5",
            "--yes",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--disk-size"))
        .stderr(predicate::str::contains("10 to 65536"));
    assert!(gcloud_log(&env).is_empty());
}

#[test]
fn setup_plan_prints_the_summary_and_the_create_command_and_creates_nothing() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--plan",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "new instance gamma-box
    project   example-lab-analysis
    zone      us-west1-c
    machine   n1-standard-8 (8 vCPUs, 30 GB memory)
    disk      200 GB, Ubuntu 24.04 LTS
    nickname  gamma-box
It is billed while it runs; stop it with `hpds gcp stop gamma-box`.
",
        ))
        .stdout(predicate::str::contains(
            "gcloud compute instances create gamma-box",
        ))
        .stdout(predicate::str::contains("--zone=us-west1-c"))
        .stdout(predicate::str::contains("nothing was created"))
        .stdout(predicate::str::contains("--yes"));
    assert!(
        gcloud_log(&env).is_empty(),
        "log was: {:?}",
        gcloud_log(&env)
    );
    assert!(!registry_path(&env).exists());
}

#[test]
fn setup_plan_describes_a_known_machine_type() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--machine-type",
            "n2d-standard-32",
            "--disk-size",
            "500",
            "--name",
            "gamma",
            "--plan",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "  machine   n2d-standard-32 (32 vCPUs, 128 GB memory)\n",
        ))
        .stdout(predicate::str::contains(
            "  disk      500 GB, Ubuntu 24.04 LTS\n",
        ))
        .stdout(predicate::str::contains("  nickname  gamma\n"));
}

#[test]
fn setup_that_reboots_the_instance_waits_for_it_and_says_it_is_ready() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ 4/4 reboot"))
        .stdout(predicate::str::contains("✓ `gamma` is ready"))
        .stdout(predicate::str::contains("hpds gcp ssh gamma"))
        .stderr(predicate::str::contains("error:").not());
    assert_eq!(saved(&env, "gamma"), gamma_entry());
}

#[test]
fn setup_that_finishes_and_reboots_waits_for_the_reboot() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Rebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ 4/4 reboot"))
        .stdout(predicate::str::contains("hpds gcp ssh gamma"));
}

#[test]
fn a_setup_whose_connection_failed_or_was_lost_without_a_reboot_is_a_hedged_error() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_EXIT", "255")
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed or was lost"))
        .stderr(predicate::str::contains("may not have started"))
        .stderr(predicate::str::contains("~/hpds-setup.log"))
        .stderr(predicate::str::contains("hpds gcp update gamma"));
    assert_eq!(saved(&env, "gamma"), gamma_entry());
}

#[test]
fn a_failed_setup_script_keeps_the_saved_instance_and_points_at_update() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_EXIT", "1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("~/hpds-setup.log"))
        .stderr(predicate::str::contains("hpds gcp update gamma"));
    assert_eq!(saved(&env, "gamma"), gamma_entry());
}

#[test]
fn setup_gives_up_waiting_for_ssh_with_a_hint() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_PROBE_FAILS", "1000")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "caused by: ssh: connect to host 203.0.113.10 port 22: Connection refused",
        ))
        .stderr(predicate::str::contains("exited with return code").not())
        .stderr(predicate::str::contains("hpds gcp update gamma"))
        .stderr(predicate::str::contains("hpds gcp ssh gamma"));
    assert_eq!(saved(&env, "gamma"), gamma_entry());
    let log = gcloud_log(&env);
    assert_eq!(
        log.iter().filter(|line| *line == GAMMA_PROBE).count(),
        30,
        "log was: {log:?}"
    );
    assert!(
        !log.iter().any(|line| line == GAMMA_SETUP),
        "log was: {log:?}"
    );
}

#[test]
fn setup_refuses_a_taken_nickname_before_creating_anything() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--name",
            "alpha",
            "--yes",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("`alpha` is already saved"))
        .stderr(predicate::str::contains("--force"))
        .stderr(predicate::str::contains("--name"));
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.starts_with("gcloud compute instances create")),
        "log was: {:?}",
        gcloud_log(&env)
    );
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
fn setup_with_force_replaces_a_taken_nickname() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--zone",
            "us-east1-b",
            "--name",
            "alpha",
            "--force",
            "--yes",
        ])
        .assert()
        .success();
    assert_eq!(saved(&env, "alpha"), gamma_entry());
    assert!(saved(&env, "beta").is_some());
}

#[test]
fn setup_keeps_entries_saved_by_others_while_it_ran() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    setup_gamma(&env).assert().success();
    assert_eq!(saved(&env, "gamma"), gamma_entry());
    assert!(saved(&env, "alpha").is_some());
    assert!(saved(&env, "beta").is_some());
}

#[test]
fn setup_with_invalid_credentials_non_interactive_creates_nothing() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_TOKEN_EXIT", "1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("gcloud auth login"));
    assert!(
        !gcloud_log(&env)
            .iter()
            .any(|line| line.starts_with("gcloud compute instances create")),
        "log was: {:?}",
        gcloud_log(&env)
    );
    assert!(!registry_path(&env).exists());
}

#[test]
fn setup_plan_prints_even_with_quiet() {
    let env = setup();
    hpds(&env)
        .args([
            "gcp",
            "setup",
            "--project",
            "example-lab-analysis",
            "--instance",
            "gamma-box",
            "--plan",
            "--quiet",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("new instance gamma-box\n"))
        .stdout(predicate::str::contains(
            "gcloud compute instances create gamma-box",
        ))
        .stdout(predicate::str::contains("nothing was created"));
    assert!(gcloud_log(&env).is_empty());
}

#[test]
fn setup_keeps_an_entry_saved_while_the_create_ran() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SIDE_ENTRY",
            "[instances.delta]\nproject = \"lorem-ipsum-study\"\nzone = \"us-east1-b\"\ninstance = \"delta-box\"",
        )
        .assert()
        .success();
    assert_eq!(saved(&env, "gamma"), gamma_entry());
    assert_eq!(
        saved(&env, "delta"),
        Some((
            "lorem-ipsum-study".into(),
            "us-east1-b".into(),
            "delta-box".into()
        ))
    );
}

#[test]
fn setup_does_not_replace_a_nickname_taken_while_the_create_ran() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SIDE_ENTRY",
            "[instances.gamma]\nproject = \"lorem-ipsum-study\"\nzone = \"us-east1-b\"\ninstance = \"other-box\"",
        )
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "created `gamma-box` but could not save it",
        ))
        .stderr(predicate::str::contains(
            "hpds gcp add --project example-lab-analysis --instance gamma-box --zone us-east1-b",
        ));
    assert_eq!(
        saved(&env, "gamma"),
        Some((
            "lorem-ipsum-study".into(),
            "us-east1-b".into(),
            "other-box".into()
        ))
    );
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn setup_that_cannot_save_keeps_the_registry_hint_and_the_add_hint() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SIDE_ENTRY", "[instances.broken")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "created `gamma-box` but could not save it",
        ))
        .stderr(predicate::str::contains("fix the file by hand"))
        .stderr(predicate::str::contains("retry").not())
        .stderr(predicate::str::contains(
            "hpds gcp add --project example-lab-analysis --instance gamma-box --zone us-east1-b",
        ));
    assert!(!ran_ssh(&env), "log was: {:?}", gcloud_log(&env));
}

const HAND_EDITED: &str = r#"# Lab VMs, also edited by hand.
schema = 1

[instances.alpha]
# the main workbench
project = "example-lab-analysis"
zone = "us-west1-b"
instance = "alpha-workbench"
note = "shared with the methods group"

[instances.beta]
project = "example-lab-analysis"
zone = "us-central1-a"
instance = "beta-gpu-box"
"#;

#[test]
fn add_and_remove_keep_comments_and_unknown_keys_in_the_registry() {
    let env = setup();
    write_registry(&env, HAND_EDITED);
    hpds(&env)
        .args([
            "gcp",
            "add",
            "--project",
            "lorem-ipsum-study",
            "--instance",
            "gamma-box",
            "--zone",
            "us-east1-b",
            "--name",
            "gamma",
        ])
        .assert()
        .success();
    let text = fs::read_to_string(registry_path(&env)).unwrap();
    assert!(text.starts_with(HAND_EDITED), "text was:\n{text}");
    assert!(saved(&env, "gamma").is_some());

    hpds(&env)
        .args(["gcp", "remove", "beta"])
        .assert()
        .success();
    let text = fs::read_to_string(registry_path(&env)).unwrap();
    for kept in [
        "# Lab VMs, also edited by hand.",
        "schema = 1",
        "# the main workbench",
        "note = \"shared with the methods group\"",
        "[instances.gamma]",
    ] {
        assert!(text.contains(kept), "{kept}: text was:\n{text}");
    }
    assert!(!text.contains("beta"), "text was:\n{text}");
}

/// The recorded fixture `name`, as the remote output the shim prints.
fn fixture(name: &str) -> String {
    fs::read_to_string(fixtures().join(name)).expect("read fixture")
}

/// stdout and stderr of a finished run, as text.
fn texts(output: &std::process::Output) -> (String, String) {
    (
        String::from_utf8(output.stdout.clone()).unwrap(),
        String::from_utf8(output.stderr.clone()).unwrap(),
    )
}

/// Where `needle` starts in `haystack`, failing the test when it is
/// missing.
fn at(haystack: &str, needle: &str) -> usize {
    haystack
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is missing from:\n{haystack}"))
}

#[test]
fn setup_hides_the_create_output_when_the_create_succeeds() {
    let env = setup();
    let output = setup_gamma(&env).output().unwrap();
    assert!(output.status.success());
    let (stdout, stderr) = texts(&output);
    for text in [&stdout, &stderr] {
        assert!(!text.contains("Created ["), "output was:\n{text}");
        assert!(!text.contains("MACHINE_TYPE"), "output was:\n{text}");
    }
}

#[test]
fn a_failed_create_quotes_gcloud_after_the_error() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_CREATE_EXIT", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (_, stderr) = texts(&output);
    assert!(
        at(&stderr, "error: could not create `gamma-box`") < at(&stderr, "quota exceeded"),
        "stderr was:\n{stderr}"
    );
    assert!(stderr.contains("hint:"), "stderr was:\n{stderr}");
}

#[test]
fn setup_shows_its_four_phases_in_order() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-update.stdout"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let (stdout, _) = texts(&output);
    let create = at(
        &stdout,
        "✓ 1/4 create instance   gamma-box, saved as gamma\n",
    );
    let ssh = at(&stdout, "✓ 2/4 wait for ssh\n");
    let lab = at(&stdout, "✓ 3/4 install software  2 of 2 steps\n");
    let reboot = at(&stdout, "✓ 4/4 reboot            not needed\n");
    assert!(
        create < ssh && ssh < lab && lab < reboot,
        "stdout was:\n{stdout}"
    );
    assert!(
        at(&stdout, "If setup is interrupted, save it with") < create,
        "stdout was:\n{stdout}"
    );
    assert!(
        !stdout.contains("2 steps succeeded"),
        "a full tally is left to the phase line; stdout was:\n{stdout}"
    );
    assert!(
        stdout.contains(
            "If setup is interrupted, save it with `hpds gcp add --project example-lab-analysis \
             --instance gamma-box --name gamma`.\n\n✓ 1/4 create instance"
        ),
        "a blank line sets the phases apart from the summary; stdout was:\n{stdout}"
    );
    assert!(
        stdout.contains("✓ 2/4 wait for ssh\n  3/4 install software\n    ✓ update hpds\n"),
        "the remote steps sit under a phase 3 header; stdout was:\n{stdout}"
    );
    assert!(
        stdout.contains("✓ 4/4 reboot            not needed\n\n✓ `gamma` is ready\n"),
        "a blank line sets the ready block apart; stdout was:\n{stdout}"
    );
}

#[test]
fn setup_re_renders_the_remote_steps_under_the_lab_setup_phase() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-setup.stdout"))
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .output()
        .unwrap();
    assert!(!output.status.success(), "a failed step must fail the run");
    let (stdout, stderr) = texts(&output);
    assert!(!stdout.contains("✓ set up"), "stdout was:\n{stdout}");
    assert!(!stdout.contains("next steps:"), "stdout was:\n{stdout}");
    assert!(
        !stderr.contains("wait a minute"),
        "the instance is back; stderr was:\n{stderr}"
    );
    for expected in [
        "error: the setup of `gamma` did not finish",
        "finish the setup with `hpds gcp update gamma`",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected:?}; stderr was:\n{stderr}"
        );
    }
    for expected in [
        "Downloading the lab setup helpers\n",
        "    ✓ update the package lists\n",
        "    ✓ install hpds\n",
        "    ✓ system updates (apt upgrade)\n",
        "    ✓ R (rig)\n",
        "    ✗ git defaults\n",
        "        user.name is not set; set it with `git config --global user.name \"Your Name\"`\n",
        "    ✓ Quarto\n",
        "✓ 4/4 reboot            back up\n    on the instance:\n      - set your git identity with `git config --global user.email you@example.org`\n\n",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected:?}; stdout was:\n{stdout}"
        );
    }
    for raw in [
        "[1/4] system updates (apt upgrade) ✓",
        "Installing hpds... done",
        "Next steps:",
        "hpds setup --profile server:",
        "hpds setup:",
        "Details:",
        "steps succeeded",
        "docker group membership",
    ] {
        assert!(!stdout.contains(raw), "{raw:?}; stdout was:\n{stdout}");
    }
    let lab = at(&stdout, "✗ 3/4 install software  1 of 4 steps failed\n");
    assert!(at(&stdout, "    ✓ Quarto\n") < lab, "stdout was:\n{stdout}");
    assert!(
        lab < at(&stdout, "✓ 4/4 reboot            back up\n"),
        "stdout was:\n{stdout}"
    );
}

#[test]
fn setup_filters_gcloud_chatter_but_keeps_real_complaints_on_stderr() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_STDERR", fixture("compute-ssh-script.stderr"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stderr.contains(
            "Last lines of output:\n  E: Unable to locate package example-missing-package\n"
        ),
        "stderr was:\n{stderr}"
    );
    for chatter in [
        "Updating project ssh metadata",
        "Waiting for SSH key to propagate",
        "Permanently added",
    ] {
        assert!(
            !stderr.contains(chatter),
            "{chatter}; stderr was:\n{stderr}"
        );
        assert!(
            !stdout.contains(chatter),
            "{chatter}; stdout was:\n{stdout}"
        );
    }
}

#[test]
fn setup_that_needs_no_reboot_says_so_in_the_last_phase() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", "Installing hpds... done")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "✓ 4/4 reboot            not needed",
        ))
        .stdout(predicate::str::contains("rebooting").not());
}

#[test]
fn setup_that_reboots_marks_the_reboot_phase_done() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Installing hpds... done\n\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ 4/4 reboot            back up"))
        .stdout(predicate::str::contains("give it a minute").not())
        .stdout(predicate::str::contains("Reconnect in a minute or two").not());
}

#[test]
fn a_failed_setup_script_marks_the_lab_setup_phase_failed() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_EXIT", "1")
        .assert()
        .failure()
        .stdout(predicate::str::contains("✗ 3/4 install software"))
        .stdout(predicate::str::contains(" 4/4 ").not());
}

#[test]
fn setup_with_quiet_hides_phases_and_successes_but_keeps_failures() {
    let env = setup();
    let output = setup_gamma(&env)
        .arg("--quiet")
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-setup.stdout"))
        .env("GCLOUD_SSH_STDERR", fixture("compute-ssh-script.stderr"))
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
    for hidden in [
        "1/4 create instance",
        "2/4 wait for ssh",
        "4/4 reboot",
        "✓ install hpds",
        "✓ system updates (apt upgrade)",
        "hpds setup",
    ] {
        assert!(
            !stdout.contains(hidden),
            "{hidden:?}; stdout was:\n{stdout}"
        );
    }
    for shown in [
        "\n    ✗ git defaults\n",
        "\n        user.name is not set",
        "\n    on the instance:\n",
        "Downloading the lab setup helpers\n",
    ] {
        assert!(stdout.contains(shown), "{shown:?}; stdout was:\n{stdout}");
    }
    assert!(
        stderr.contains("  E: Unable to locate package example-missing-package"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn update_shows_its_phase_and_re_renders_the_remote_steps() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-update.stdout"))
        .env("GCLOUD_SSH_STDERR", fixture("compute-ssh-script.stderr"))
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let (stdout, stderr) = texts(&output);
    for expected in [
        "\n    ✓ update hpds\n",
        "\n    ✓ system updates (apt upgrade)\n",
        "\n    on the instance:\n      - a reboot is pending",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected:?}; stdout was:\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("steps succeeded"),
        "a full tally is left to the phase line; stdout was:\n{stdout}"
    );
    assert!(
        at(&stdout, "    ✓ Quarto\n")
            < at(
                &stdout,
                "✓ update software  2 of 2 steps\n\n✓ updated `alpha`\n"
            ),
        "stdout was:\n{stdout}"
    );
    assert!(!stdout.contains("Next steps:"), "stdout was:\n{stdout}");
    assert!(
        !stderr.contains("Updating project ssh metadata"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("  E: Unable to locate package example-missing-package"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn a_non_interactive_update_never_reboots_and_keeps_the_pending_reboot() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-update.stdout"))
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.ends_with(
            "    setup log  ~/hpds-setup.log on the instance\n\
             \x20   on the instance:\n\
             \x20     - a reboot is pending to finish the system updates; run `sudo reboot` when convenient\n"
        ),
        "stdout was:\n{stdout}"
    );
    for gone in ["reboot   ", "back up"] {
        assert!(!stdout.contains(gone), "{gone}; stdout was:\n{stdout}");
    }
    assert!(!stderr.contains("Reboot `alpha`"), "stderr was:\n{stderr}");
    let log = gcloud_log(&env);
    assert!(
        !log.iter().any(|line| line.contains("reboot")),
        "log was: {log:?}"
    );
}

#[test]
fn a_failed_update_marks_its_phase_failed() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env("GCLOUD_SSH_EXIT", "1")
        .args(["gcp", "update", "alpha"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("✗ update software"));
}

#[test]
fn update_with_quiet_hides_its_phase_line() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .arg("--quiet")
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-update.stdout"))
        .args(["gcp", "update", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("update software").not())
        .stdout(predicate::str::contains("✓").not())
        .stdout(predicate::str::contains("  on the instance:"));
}

#[test]
fn a_setup_with_a_failed_step_and_no_reboot_is_an_error() {
    let env = setup();
    let output = setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "hpds setup --profile server: 1 step. No log file.\n[1/1] Quarto ✗\n0 of 1 step succeeded.",
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains("✗ 3/4 install software  1 of 1 step failed\n"),
        "stdout was:\n{stdout}"
    );
    assert!(!stdout.contains("is ready"), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("error: the setup of `gamma` did not finish"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
    assert_eq!(saved(&env, "gamma"), gamma_entry());
}

#[test]
fn an_update_with_a_failed_step_is_an_error() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Updating hpds... done\nhpds setup --profile server: 2 steps.\n[1/2] Quarto ✓\n[2/2] R (rig) ✗\n1 of 2 steps succeeded.",
        )
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains("✗ update software  1 of 2 steps failed\n\n"),
        "stdout was:\n{stdout}"
    );
    assert!(!stdout.contains("✓ updated"), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("error: the update of `alpha` did not finish"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("rerun `hpds gcp update alpha`"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn setup_runs_the_lab_script_without_letting_gcloud_prompt() {
    let env = setup();
    setup_gamma(&env).assert().success();
    assert!(ran(&env, GAMMA_SETUP), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn a_lab_script_that_cannot_start_closes_its_phase_with_a_cross() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_VANISH_AFTER_PROBE", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains("✓ 2/4 wait for ssh\n"),
        "stdout was:\n{stdout}"
    );
    assert!(
        stdout.contains("✗ 3/4 install software\n"),
        "stdout was:\n{stdout}"
    );
    assert!(!stdout.contains(" 4/4 "), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("could not run `gcloud compute ssh"),
        "stderr was:\n{stderr}"
    );
}

const UPDATE_PROBE: &str = "gcloud compute ssh alpha-workbench --zone us-west1-b --project example-lab-analysis \
     --quiet --ssh-flag=-oConnectTimeout=10 --command cat /proc/sys/kernel/random/boot_id";

/// Remote output that announces a reboot after a tally that the reboot cut
/// off: the connection closes before the run says how its steps ended.
const CUT_BY_REBOOT: &str = "Installing hpds... done\n\
    hpds setup --profile server: 3 steps. Full log: /home/alice-example/hpds-setup.log\n\
    [1/3] system updates (apt upgrade) ✓\n\
    \n\
    Rebooting to finish the system updates. Reconnect in a minute or two.";

/// How many boot id probes the shim answered or refused.
fn probes(env: &GcpEnv) -> usize {
    gcloud_log(env)
        .iter()
        .filter(|line| line.ends_with("--command cat /proc/sys/kernel/random/boot_id"))
        .count()
}

/// Whether hpds read the setup log on the instance.
fn read_log(env: &GcpEnv) -> bool {
    gcloud_log(env)
        .iter()
        .any(|line| line.starts_with("gcloud compute ssh") && line.contains("hpds-setup.log"))
}

#[test]
fn setup_watches_the_reboot_until_a_new_boot_answers() {
    let env = setup();
    let output = setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            fixture("compute-ssh-update.stdout")
                + "\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env(
            "GCLOUD_BOOT_IDS",
            format!("{OLD_BOOT} {OLD_BOOT} {NEW_BOOT}"),
        )
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .output()
        .unwrap();
    let (stdout, stderr) = texts(&output);
    assert!(output.status.success(), "stderr was:\n{stderr}");
    assert_eq!(
        probes(&env),
        3,
        "one probe before the script, then the old boot, then the new one; log was: {:?}",
        gcloud_log(&env)
    );
    assert!(read_log(&env), "log was: {:?}", gcloud_log(&env));
    let lab = at(&stdout, "✓ 3/4 install software  2 of 2 steps\n");
    let reboot = at(&stdout, "✓ 4/4 reboot            back up\n");
    let ready = at(&stdout, "✓ `gamma` is ready\n");
    assert!(lab < reboot && reboot < ready, "stdout was:\n{stdout}");
    for expected in [
        "hpds gcp ssh gamma",
        "http://localhost:8787",
        "http://localhost:8080",
        "hpds gcp stop gamma",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected}; stdout was:\n{stdout}"
        );
    }
    for gone in [
        "give it a minute",
        "is set up",
        "next steps:",
        "on the instance:",
        "a reboot is pending",
    ] {
        assert!(!stdout.contains(gone), "{gone}; stdout was:\n{stdout}");
    }
}

#[test]
fn a_reboot_that_never_ends_is_an_error_after_the_ssh_wait() {
    let env = setup();
    let output = setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Rebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert_eq!(probes(&env), 31, "log was: {:?}", gcloud_log(&env));
    assert!(stdout.contains("✗ 4/4 reboot\n"), "stdout was:\n{stdout}");
    assert!(!stdout.contains("is ready"), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("`gamma` did not come back from its reboot after 30 tries"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
    assert!(!read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn the_log_says_the_setup_succeeded_when_the_reboot_cut_the_output() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "✓ 3/4 install software  checked in the setup log\n\
             ✓ 4/4 reboot            back up\n",
        ))
        .stdout(predicate::str::contains("✓ `gamma` is ready"));
}

#[test]
fn the_log_names_the_failed_steps_when_the_reboot_cut_the_output() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-failed.txt")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(!stdout.contains("is ready"), "stdout was:\n{stdout}");
    assert!(
        !stdout.contains("✓ 3/4 install software"),
        "the log says the setup failed; stdout was:\n{stdout}"
    );
    assert!(
        stdout.contains(
            "✗ 3/4 install software  checked in the setup log\n\
             ✓ 4/4 reboot            back up\n"
        ),
        "stdout was:\n{stdout}"
    );
    assert!(
        stderr.contains(
            "the setup of `gamma` did not finish: 2 steps failed on the instance: git defaults and Quarto"
        ),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn an_unreadable_log_after_a_cut_leaves_the_setup_unconfirmed() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG_EXIT", "255")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(read_log(&env), "log was: {:?}", gcloud_log(&env));
    assert!(!stdout.contains("is ready"), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("could not confirm that the setup of `gamma` finished"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn an_unreadable_log_falls_back_to_the_output_tally() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            fixture("compute-ssh-update.stdout")
                + "\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG_EXIT", "255")
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ `gamma` is ready"));
}

#[test]
fn setup_without_a_reboot_neither_watches_nor_reads_the_log() {
    let env = setup();
    setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-update.stdout"))
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "✓ 4/4 reboot            not needed",
        ))
        .stdout(predicate::str::contains("✓ `gamma` is ready"))
        .stdout(predicate::str::contains(
            "    setup log    ~/hpds-setup.log on the instance\n\
             \x20   on the instance:\n\
             \x20     - a reboot is pending to finish the system updates; run `sudo reboot` when convenient\n",
        ));
    assert_eq!(probes(&env), 1, "log was: {:?}", gcloud_log(&env));
    assert!(!read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn an_unreadable_boot_id_falls_back_to_waiting_it_out() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Rebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_BOOT_IDS", "garbage")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "✓ 4/4 reboot            rebooting, give it a minute\n",
        ))
        .stdout(predicate::str::contains("✓ `gamma` is set up\n"));
    assert_eq!(probes(&env), 1, "log was: {:?}", gcloud_log(&env));
    assert!(!read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn setup_with_quiet_watches_the_reboot_silently() {
    let env = setup();
    let output = setup_gamma(&env)
        .arg("--quiet")
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .output()
        .unwrap();
    assert!(output.status.success());
    let (stdout, stderr) = texts(&output);
    for hidden in ["4/4 reboot", "is ready", "hpds gcp stop gamma"] {
        assert!(!stdout.contains(hidden), "{hidden}; stdout was:\n{stdout}");
    }
    assert!(stderr.is_empty(), "stderr was:\n{stderr}");
}

#[test]
fn setup_with_quiet_still_shows_the_log_verdict_error() {
    let env = setup();
    setup_gamma(&env)
        .arg("--quiet")
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-failed.txt")
        .assert()
        .failure()
        .stderr(predicate::str::contains("git defaults and Quarto"))
        .stderr(predicate::str::contains("hint:"));
}

#[test]
fn update_probes_the_instance_before_running_the_script() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .args(["gcp", "update", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "  update software  connecting over ssh\n",
        ));
    assert!(
        position(&env, UPDATE_PROBE) < position(&env, UPDATE_SSH),
        "log was: {:?}",
        gcloud_log(&env)
    );
    hpds(&env)
        .args(["gcp", "update", "alpha", "--quiet"])
        .assert()
        .success()
        .stdout(predicate::str::contains("connecting to").not());
}

#[test]
fn an_update_that_cannot_connect_does_not_run_the_script() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_PROBE_FAILS", "1")
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(!ran(&env, UPDATE_SSH), "log was: {:?}", gcloud_log(&env));
    assert!(
        stdout.contains("✗ update software\n"),
        "stdout was:\n{stdout}"
    );
    for expected in [
        "could not connect to `alpha` over ssh, so the update did not start",
        "Connection refused",
        "rerun `hpds gcp update alpha`",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
}

#[test]
fn an_update_without_its_opening_line_does_not_take_an_older_run_from_the_log() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Installing hpds... done\n\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(!stdout.contains("✓ updated"), "stdout was:\n{stdout}");
    assert!(
        stdout.contains("✗ update software\n"),
        "stdout was:\n{stdout}"
    );
    assert!(
        stderr.contains("could not confirm that the update of `alpha` finished"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn an_update_cut_by_a_reboot_with_an_unreadable_boot_id_is_unconfirmed() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", "garbage")
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(!stdout.contains("✓ updated"), "stdout was:\n{stdout}");
    assert!(
        stdout.contains("✗ update software  1 of 3 steps\n"),
        "stdout was:\n{stdout}"
    );
    for expected in [
        "could not confirm that the update of `alpha` finished",
        "~/hpds-setup.log",
        "rerun `hpds gcp update alpha`",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    assert!(!read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn a_finished_update_with_an_unreadable_boot_id_still_succeeds() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    hpds(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            fixture("compute-ssh-update.stdout")
                + "\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", "garbage")
        .args(["gcp", "update", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ updated `alpha`"))
        .stdout(predicate::str::contains(
            "    reboot     rebooting, give it a minute\n",
        ));
}

#[test]
fn a_reboot_that_never_ends_after_a_failed_step_says_the_setup_did_not_finish() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", fixture("compute-ssh-setup.stdout"))
        .env("GCLOUD_SSH_EXIT", "255")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains(
            "✗ 4/4 reboot\n    on the instance:\n\
             \x20     - set your git identity with `git config --global user.email you@example.org`\n\
             \x20     - log out and back in so the docker group membership takes effect\n\n"
        ),
        "without a confirmed reboot every next step stays; stdout was:\n{stdout}"
    );
    for expected in [
        "did not come back from its reboot after 30 tries",
        "the setup of `gamma` did not finish",
        "finish the setup with `hpds gcp update gamma`",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    assert!(
        !stderr.contains("if the setup did not finish"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn an_update_that_reboots_waits_for_the_instance_and_reads_the_log() {
    let env = setup();
    write_registry(&env, TWO_ENTRIES);
    let output = hpds(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .args(["gcp", "update", "alpha"])
        .output()
        .unwrap();
    let (stdout, stderr) = texts(&output);
    assert!(output.status.success(), "stderr was:\n{stderr}");
    assert_eq!(probes(&env), 2, "log was: {:?}", gcloud_log(&env));
    assert!(read_log(&env), "log was: {:?}", gcloud_log(&env));
    assert!(
        stdout.contains("✓ updated `alpha`"),
        "stdout was:\n{stdout}"
    );
}

#[test]
fn setup_cut_by_a_reboot_with_an_unreadable_boot_id_is_unconfirmed() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_SSH_OUTPUT", CUT_BY_REBOOT)
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", "garbage")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains(
            "✗ 3/4 install software  1 of 3 steps\n\
             ✓ 4/4 reboot            rebooting, give it a minute\n"
        ),
        "stdout was:\n{stdout}"
    );
    for gone in ["is set up", "is ready", "next steps:"] {
        assert!(!stdout.contains(gone), "{gone}; stdout was:\n{stdout}");
    }
    for expected in [
        "could not confirm that the setup of `gamma` finished",
        "~/hpds-setup.log",
        "finish the setup with `hpds gcp update gamma`",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    assert!(!read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn setup_finished_before_a_reboot_with_an_unreadable_boot_id_succeeds() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            fixture("compute-ssh-update.stdout")
                + "\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", "garbage")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "✓ 3/4 install software  2 of 2 steps\n\
             ✓ 4/4 reboot            rebooting, give it a minute\n\
             \n\
             ✓ `gamma` is set up\n",
        ));
}

#[test]
fn setup_whose_output_never_opened_cannot_take_the_log_as_its_verdict() {
    let env = setup();
    let output = setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            "Installing hpds... done\n\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-succeeded.txt")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert!(
        stdout.contains("✗ 3/4 install software\n✓ 4/4 reboot            back up\n"),
        "stdout was:\n{stdout}"
    );
    assert!(!stdout.contains("is ready"), "stdout was:\n{stdout}");
    assert!(
        stderr.contains("its output never showed the setup starting"),
        "stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("hpds gcp update gamma"),
        "stderr was:\n{stderr}"
    );
}

#[test]
fn setup_whose_output_tallied_success_stands_over_a_log_without_a_tally() {
    let env = setup();
    setup_gamma(&env)
        .env(
            "GCLOUD_SSH_OUTPUT",
            fixture("compute-ssh-update.stdout")
                + "\nRebooting to finish the system updates. Reconnect in a minute or two.",
        )
        .env("GCLOUD_SSH_EXIT", "255")
        .env("GCLOUD_BOOT_IDS", format!("{OLD_BOOT} {NEW_BOOT}"))
        .env("GCLOUD_LOG", "hpds-setup-log-unfinished.txt")
        .assert()
        .success()
        .stdout(predicate::str::contains("✓ 4/4 reboot"))
        .stdout(predicate::str::contains("✓ `gamma` is ready"));
    assert!(read_log(&env), "log was: {:?}", gcloud_log(&env));
}

#[test]
fn setup_stops_waiting_for_ssh_at_a_refusal_from_outside_the_stanford_network() {
    let env = setup();
    let output = setup_gamma(&env)
        .env("GCLOUD_PROBE_FAILS", "30")
        .env("GCLOUD_PROBE_STDERR", "compute-ssh-vpc-sc.stderr")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let (stdout, stderr) = texts(&output);
    assert_eq!(probes(&env), 1, "log was: {:?}", gcloud_log(&env));
    assert!(
        stdout.contains("✗ 2/4 wait for ssh\n"),
        "stdout was:\n{stdout}"
    );
    for expected in [
        "caused by: the Nero projects accept requests only from the Stanford network",
        "hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry",
    ] {
        assert!(
            stderr.contains(expected),
            "{expected}; stderr was:\n{stderr}"
        );
    }
    assert!(
        !stderr.contains("vpcServiceControlsUniqueIdentifier"),
        "stderr was:\n{stderr}"
    );
}
