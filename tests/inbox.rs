//! Integration tests for `hpds inbox`.
//!
//! These tests NEVER call the real `gh`: the internal `HPDS_GH` override
//! points hpds straight at a shim script, which also sits first on `PATH`
//! as a second line of defense. The shim logs `<argv[1]> <argv[2]>` for
//! every invocation to `$GH_SHIM_LOG`, logs the arguments of `api graphql`
//! one per line to `$GH_SHIM_FIELDS` (the GraphQL document, which spans
//! several lines, is logged as `query=<document>` and written in full to
//! `$GH_SHIM_QUERY`), and answers from canned files and env vars:
//! `GH_AUTH_EXIT` for `auth status`, `GH_USER_EXIT` for `api user`, and
//! `GH_GRAPHQL_STDOUT`, `GH_GRAPHQL_STDERR`, and `GH_GRAPHQL_EXIT` for
//! `api graphql`. The GraphQL answers are synthetic recordings under
//! `tests/fixtures/tool-output/gh/`.
//!
//! Unix-only: on Windows `std::process::Command::new("gh")` resolves only
//! `gh.exe`, so a script shim on PATH cannot intercept the call there. The
//! parsing and rendering are platform-independent and unit-tested in
//! `src/inbox/`.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use common::write_executable_shim;
use predicates::prelude::*;

const GH_SHIM: &str = r#"#!/bin/sh
printf '%s %s\n' "$1" "$2" >> "$GH_SHIM_LOG"
case "$1 $2" in
  "auth status")
    exit "${GH_AUTH_EXIT:-0}"
    ;;
  "api user")
    if [ "${GH_USER_EXIT:-0}" != 0 ]; then
      echo "gh: Bad credentials (HTTP 401)" >&2
      exit "$GH_USER_EXIT"
    fi
    echo alice-example
    exit 0
    ;;
  "api graphql")
    shift 2
    for arg in "$@"; do
      case "$arg" in
        query=*)
          printf 'query=<document>\n' >> "$GH_SHIM_FIELDS"
          printf '%s' "${arg#query=}" > "$GH_SHIM_QUERY"
          ;;
        *)
          printf '%s\n' "$arg" >> "$GH_SHIM_FIELDS"
          ;;
      esac
    done
    cat "$GH_GRAPHQL_STDOUT"
    if [ -n "$GH_GRAPHQL_STDERR" ]; then
      printf '%s\n' "$GH_GRAPHQL_STDERR" >&2
    fi
    exit "${GH_GRAPHQL_EXIT:-0}"
    ;;
esac
exit 0
"#;

/// The recorded `gh api graphql` output for a user with work waiting.
const FIXTURE: &str = "inbox-graphql.json";
/// A response in the shape GitHub gives when SAML enforcement hides
/// individual results: a `null` node in each of two searches, beside
/// usable data, with one error per hidden node.
const PARTIAL_FIXTURE: &str = "inbox-graphql-partial.json";
/// A response for a login that is neither an organization nor a user: a
/// `null` repository owner beside three empty searches, with no errors.
const UNKNOWN_ORG_FIXTURE: &str = "inbox-graphql-unknown-org.json";

const SAML_MESSAGE: &str = "Resource protected by organization SAML enforcement. \
                            You must grant your Personal Access token access to this organization.";

/// The line gh adds to its stderr when an organization wants the token
/// authorized for single sign-on.
const SSO_LINE: &str = "Authorize in your web browser:  \
                        https://github.com/orgs/example-org/sso?authorization_request=EXAMPLE";

/// gh's stderr for [`PARTIAL_FIXTURE`]: every GraphQL message, the first
/// behind a `gh: ` prefix, then the single sign-on line.
fn partial_stderr() -> String {
    format!("gh: {SAML_MESSAGE}\n{SAML_MESSAGE}\n{SSO_LINE}")
}

const PARTIAL_NOTE: &str =
    "GitHub returned partial results; entries may be missing from this report.";

struct ShimEnv {
    /// Keeps the temp dir alive for the duration of the test.
    tmp: tempfile::TempDir,
    log: PathBuf,
    fields: PathBuf,
    query: PathBuf,
    gh: PathBuf,
    path: std::ffi::OsString,
}

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/tool-output/gh")
        .join(name)
}

fn setup() -> ShimEnv {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let shim_dir = tmp.path().join("bin");
    fs::create_dir(&shim_dir).expect("create shim dir");
    let gh = shim_dir.join("gh");
    write_executable_shim(&gh, GH_SHIM);

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(shim_dir).chain(std::env::split_paths(&orig_path)))
            .expect("join PATH");

    ShimEnv {
        log: tmp.path().join("gh.log"),
        fields: tmp.path().join("fields.log"),
        query: tmp.path().join("query.graphql"),
        tmp,
        gh,
        path,
    }
}

/// `hpds` wired to the shim, answering `api graphql` with `FIXTURE`.
fn hpds(env: &ShimEnv) -> Command {
    let mut cmd = Command::cargo_bin("hpds").expect("hpds binary should build");
    cmd.current_dir(env.tmp.path())
        .env("PATH", &env.path)
        .env("HPDS_GH", &env.gh)
        .env("GH_SHIM_LOG", &env.log)
        .env("GH_SHIM_FIELDS", &env.fields)
        .env("GH_SHIM_QUERY", &env.query)
        .env("GH_GRAPHQL_STDOUT", fixture_path(FIXTURE))
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR_FORCE");
    cmd
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn stdout_of(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is UTF-8")
}

fn stderr_of(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stderr.clone()).expect("stderr is UTF-8")
}

/// The `api graphql` arguments the shim logged for a search of `org`, or
/// of all of GitHub for `None`.
fn expected_fields(org: Option<&str>) -> Vec<String> {
    let prefix = org.map_or_else(String::new, |org| format!("org:{org} "));
    let mut fields = vec!["query=<document>".to_string()];
    fields.extend(org.map(|org| format!("org={org}")));
    fields.extend([
        format!("reviews={prefix}is:pr is:open archived:false review-requested:alice-example"),
        format!("prs={prefix}is:pr is:open archived:false assignee:alice-example"),
        format!("issues={prefix}is:issue is:open archived:false assignee:alice-example"),
    ]);
    fields
        .into_iter()
        .flat_map(|field| ["-f".to_string(), field])
        .collect()
}

/// How many `api graphql` requests the shim logged.
fn graphql_requests(env: &ShimEnv) -> usize {
    lines(&env.log)
        .iter()
        .filter(|line| *line == "api graphql")
        .count()
}

/// Write `stdout` to a file in the test's temp dir and return its path,
/// for a canned `api graphql` answer that has no recorded fixture.
fn canned(env: &ShimEnv, name: &str, stdout: &str) -> PathBuf {
    let path = env.tmp.path().join(name);
    fs::write(&path, stdout).expect("write canned gh output");
    path
}

// ---- the single GraphQL request ------------------------------------------

#[test]
fn the_default_org_is_searched_in_one_graphql_request() {
    let env = setup();
    let assert = hpds(&env).arg("inbox").assert().success();

    assert_eq!(lines(&env.log), ["auth status", "api user", "api graphql"]);
    assert_eq!(lines(&env.fields), expected_fields(Some("StanfordHPDS")));
    let query = fs::read_to_string(&env.query).expect("the shim saved the document");
    assert!(
        query.contains("reviews: search(query: $reviews, type: ISSUE, first: 100)"),
        "{query}"
    );
    // The same request asks for the owner of the repositories searched,
    // so a login GitHub cannot resolve shows in the response.
    assert!(query.contains("$org: String!"), "{query}");
    assert!(
        query.contains("repositoryOwner(login: $org) { login }"),
        "{query}"
    );

    let stdout = stdout_of(&assert);
    assert!(
        stdout.starts_with("StanfordHPDS: waiting on @alice-example\n"),
        "{stdout}"
    );
    assert!(stdout.contains("Review requests (3)\n"), "{stdout}");
    assert!(stdout.contains("Assigned PRs (1)\n"), "{stdout}");
    assert!(stdout.contains("Assigned issues (2)\n"), "{stdout}");
    assert!(
        stdout.contains("  lorem-ipsum#51 Consectetur adipiscing elit\n"),
        "{stdout}"
    );
    assert_eq!(stderr_of(&assert), "");
}

#[test]
fn the_org_flag_replaces_the_default_org() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--org", "example-org"])
        .assert()
        .success();

    assert_eq!(graphql_requests(&env), 1);
    assert_eq!(lines(&env.fields), expected_fields(Some("example-org")));
    assert!(
        stdout_of(&assert).starts_with("example-org: waiting on @alice-example\n"),
        "{}",
        stdout_of(&assert)
    );
}

#[test]
fn the_all_flag_searches_all_of_github() {
    let env = setup();
    let assert = hpds(&env).args(["inbox", "--all"]).assert().success();

    assert_eq!(lines(&env.log), ["auth status", "api user", "api graphql"]);
    let fields = lines(&env.fields);
    assert_eq!(fields, expected_fields(None));
    assert!(
        fields
            .iter()
            .all(|field| !field.contains("org:") && !field.starts_with("org=")),
        "{fields:?}"
    );
    // No owner is asked for, so the document declares no `$org`.
    let query = fs::read_to_string(&env.query).expect("the shim saved the document");
    assert!(!query.contains("repositoryOwner"), "{query}");
    assert!(!query.contains("$org"), "{query}");

    let stdout = stdout_of(&assert);
    assert!(
        stdout.starts_with("GitHub: waiting on @alice-example\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("  example-org/lorem-ipsum#51 Consectetur adipiscing elit\n"),
        "{stdout}"
    );
}

#[test]
fn all_and_org_together_are_a_usage_error() {
    let env = setup();
    hpds(&env)
        .args(["inbox", "--all", "--org", "example-org"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot be used with"));
    assert!(lines(&env.log).is_empty(), "{:?}", lines(&env.log));
}

#[test]
fn an_empty_org_is_a_usage_error() {
    let env = setup();
    hpds(&env)
        .args(["inbox", "--org", ""])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--org"))
        .stdout("");
    assert!(lines(&env.log).is_empty(), "{:?}", lines(&env.log));
}

#[test]
fn an_unknown_format_is_a_usage_error() {
    let env = setup();
    hpds(&env)
        .args(["inbox", "--format", "html"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "possible values: text, markdown, json",
        ));
    assert!(lines(&env.log).is_empty(), "{:?}", lines(&env.log));
}

// ---- output formats --------------------------------------------------------

#[test]
fn json_output_follows_the_schema() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--format", "json"])
        .assert()
        .success();
    assert_eq!(stderr_of(&assert), "");

    let value: serde_json::Value =
        serde_json::from_str(&stdout_of(&assert)).expect("stdout is one JSON document");
    let object = value.as_object().expect("a JSON object");
    let keys: Vec<&str> = object.keys().map(String::as_str).collect();
    let mut expected = vec![
        "user",
        "org",
        "truncated",
        "warnings",
        "review_requests",
        "assigned_prs",
        "assigned_issues",
    ];
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    expected.sort_unstable();
    assert_eq!(sorted, expected, "{keys:?}");

    assert_eq!(value["user"], "alice-example");
    assert_eq!(value["org"], "StanfordHPDS");
    assert_eq!(value["truncated"], false);
    assert_eq!(value["warnings"], serde_json::json!([]));

    let reviews = value["review_requests"].as_array().expect("an array");
    let prs = value["assigned_prs"].as_array().expect("an array");
    let issues = value["assigned_issues"].as_array().expect("an array");
    assert_eq!((reviews.len(), prs.len(), issues.len()), (3, 1, 2));

    let item_keys = ["number", "title", "url", "repo", "author", "updated_at"];
    let pr_keys = [&item_keys[..], &["is_draft", "review_decision"]].concat();
    let review_keys = [&pr_keys[..], &["direct", "teams"]].concat();
    let key_set = |entry: &serde_json::Value| {
        let mut keys: Vec<String> = entry
            .as_object()
            .expect("an object")
            .keys()
            .cloned()
            .collect();
        keys.sort_unstable();
        keys
    };
    let sorted_strings = |keys: &[&str]| {
        let mut keys: Vec<String> = keys.iter().map(|k| (*k).to_string()).collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(key_set(&reviews[0]), sorted_strings(&review_keys));
    assert_eq!(key_set(&prs[0]), sorted_strings(&pr_keys));
    assert_eq!(key_set(&issues[0]), sorted_strings(&item_keys));

    let newest = &reviews[0];
    assert_eq!(newest["number"], 51);
    assert_eq!(newest["repo"], "example-org/lorem-ipsum");
    assert_eq!(newest["review_decision"], "APPROVED");
    assert_eq!(newest["direct"], true);
    let team_only = &reviews[2];
    assert_eq!(team_only["author"], "ghost");
    assert_eq!(team_only["direct"], false);
    assert_eq!(
        team_only["teams"],
        serde_json::json!(["ipsum-team", "lorem-team"])
    );
    assert_eq!(prs[0]["review_decision"], "REVIEW_REQUIRED");
    assert_eq!(issues[0]["number"], 60);
}

#[test]
fn json_for_all_of_github_has_a_null_org() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--all", "--format", "json"])
        .assert()
        .success();
    let value: serde_json::Value =
        serde_json::from_str(&stdout_of(&assert)).expect("stdout is one JSON document");
    assert_eq!(value["org"], serde_json::Value::Null);
}

#[test]
fn quiet_hides_the_listing_but_not_json() {
    let env = setup();
    hpds(&env)
        .args(["inbox", "--quiet"])
        .assert()
        .success()
        .stdout("");
    let assert = hpds(&env)
        .args(["inbox", "--quiet", "--format", "json"])
        .assert()
        .success();
    serde_json::from_str::<serde_json::Value>(&stdout_of(&assert)).expect("JSON despite --quiet");
}

#[test]
fn markdown_output_is_a_linked_report() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--format", "markdown"])
        .assert()
        .success();
    let stdout = stdout_of(&assert);
    assert!(
        stdout
            .starts_with("# StanfordHPDS dashboard for @alice-example\n\n## Review requests (3)\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "- [lorem-ipsum#51](https://github.com/example-org/lorem-ipsum/pull/51) \
             Consectetur adipiscing elit (by @carol-example"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains('\x1b'), "{stdout:?}");
    assert_eq!(stderr_of(&assert), "");
}

#[test]
fn piped_and_no_color_output_has_no_escape_bytes_and_shows_urls() {
    let env = setup();
    for args in [&["inbox"][..], &["inbox", "--no-color"][..]] {
        let assert = hpds(&env).args(args).assert().success();
        let stdout = stdout_of(&assert);
        assert!(!stdout.contains('\x1b'), "{args:?}: {stdout:?}");
        assert!(
            stdout.contains("    https://github.com/example-org/lorem-ipsum/pull/51\n"),
            "{args:?}: {stdout}"
        );
        assert!(!stderr_of(&assert).contains('\x1b'), "{args:?}");
    }
}

// ---- truncation ------------------------------------------------------------

/// The recorded response with the review search reporting 150 matches.
fn truncated_fixture(env: &ShimEnv) -> PathBuf {
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture_path(FIXTURE)).expect("read fixture"))
            .expect("fixture is JSON");
    value["data"]["reviews"]["issueCount"] = serde_json::json!(150);
    canned(env, "truncated.json", &value.to_string())
}

const TRUNCATION_NOTE: &str = "A section has more than 100 items; showing the first 100.";

#[test]
fn a_truncated_listing_warns_on_stderr() {
    let env = setup();
    let assert = hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDOUT", truncated_fixture(&env))
        .assert()
        .success();
    assert!(
        !stdout_of(&assert).contains(TRUNCATION_NOTE),
        "{}",
        stdout_of(&assert)
    );
    assert_eq!(stderr_of(&assert), format!("warning: {TRUNCATION_NOTE}\n"));
}

#[test]
fn truncated_json_carries_the_flag_without_a_warning() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--format", "json"])
        .env("GH_GRAPHQL_STDOUT", truncated_fixture(&env))
        .assert()
        .success();
    let value: serde_json::Value =
        serde_json::from_str(&stdout_of(&assert)).expect("stdout is one JSON document");
    assert_eq!(value["truncated"], true);
    assert_eq!(stderr_of(&assert), "");
}

#[test]
fn truncated_markdown_ends_with_the_note() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--format", "markdown"])
        .env("GH_GRAPHQL_STDOUT", truncated_fixture(&env))
        .assert()
        .success();
    assert!(
        stdout_of(&assert).trim_end().ends_with(TRUNCATION_NOTE),
        "{}",
        stdout_of(&assert)
    );
    assert_eq!(stderr_of(&assert), "");
}

// ---- partial results ---------------------------------------------------------

#[test]
fn errors_alongside_data_render_the_data_and_warn() {
    // `gh api graphql` exits 1 whenever the response carries errors, even
    // when it also carries data.
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--all"])
        .env("GH_GRAPHQL_STDOUT", fixture_path(PARTIAL_FIXTURE))
        .env("GH_GRAPHQL_STDERR", partial_stderr())
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .success();
    let stdout = stdout_of(&assert);
    assert!(stdout.contains("Review requests (1)\n"), "{stdout}");
    assert!(
        stdout.contains("  example-org/lorem-ipsum#51 Consectetur adipiscing elit\n"),
        "{stdout}"
    );
    assert!(stdout.contains("Assigned PRs (0)\n"), "{stdout}");
    assert!(stdout.contains("Assigned issues (1)\n"), "{stdout}");

    // Both errors carry the same message, and gh repeats it on stderr; it
    // is reported once, followed by what only gh said.
    assert_eq!(
        stderr_of(&assert),
        format!(
            "warning: GitHub left some results out of the inbox: {SAML_MESSAGE}\n\
             warning: GitHub left some results out of the inbox: {SSO_LINE}\n"
        )
    );
    assert_eq!(graphql_requests(&env), 1);
}

#[test]
fn partial_json_carries_the_warnings() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--all", "--format", "json"])
        .env("GH_GRAPHQL_STDOUT", fixture_path(PARTIAL_FIXTURE))
        .env("GH_GRAPHQL_STDERR", partial_stderr())
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .success();
    let value: serde_json::Value =
        serde_json::from_str(&stdout_of(&assert)).expect("stdout is one JSON document");
    assert_eq!(value["review_requests"].as_array().map(Vec::len), Some(1));
    assert_eq!(value["assigned_prs"], serde_json::json!([]));
    assert_eq!(
        value["warnings"],
        serde_json::json!([SAML_MESSAGE, SSO_LINE])
    );
    assert!(
        stderr_of(&assert).contains(SAML_MESSAGE),
        "{}",
        stderr_of(&assert)
    );
}

#[test]
fn partial_json_without_gh_stderr_carries_githubs_messages() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--all", "--format", "json"])
        .env("GH_GRAPHQL_STDOUT", fixture_path(PARTIAL_FIXTURE))
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .success();
    let value: serde_json::Value =
        serde_json::from_str(&stdout_of(&assert)).expect("stdout is one JSON document");
    assert_eq!(value["warnings"], serde_json::json!([SAML_MESSAGE]));
}

#[test]
fn partial_markdown_ends_with_a_note_listing_the_warnings() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--all", "--format", "markdown"])
        .env("GH_GRAPHQL_STDOUT", fixture_path(PARTIAL_FIXTURE))
        .env("GH_GRAPHQL_STDERR", partial_stderr())
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .success();
    let stdout = stdout_of(&assert);
    assert!(stdout.contains("## Assigned PRs (0)\n"), "{stdout}");
    // The single sign-on URL is escaped like any other text from GitHub.
    let sso_line = SSO_LINE.replace('_', "\\_");
    assert!(
        stdout.trim_end().ends_with(&format!(
            "\n\n{PARTIAL_NOTE}\n\n- Message: {SAML_MESSAGE}\n- Message: {sso_line}"
        )),
        "{stdout}"
    );
    assert!(
        stderr_of(&assert).contains(SAML_MESSAGE),
        "{}",
        stderr_of(&assert)
    );
}

#[test]
fn complete_markdown_has_no_partial_results_note() {
    let env = setup();
    let assert = hpds(&env)
        .args(["inbox", "--format", "markdown"])
        .assert()
        .success();
    assert!(
        !stdout_of(&assert).contains("partial results"),
        "{}",
        stdout_of(&assert)
    );
}

// ---- failures ----------------------------------------------------------------

#[test]
fn a_missing_gh_is_a_hinted_error() {
    let env = setup();
    hpds(&env)
        .arg("inbox")
        .env("HPDS_GH", env.tmp.path().join("no-such-gh"))
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("error:")
                .and(predicate::str::contains("not installed"))
                .and(predicate::str::contains("hint:"))
                .and(predicate::str::contains("https://cli.github.com/"))
                .and(predicate::str::contains("hpds inbox")),
        )
        .stdout("");
}

#[test]
fn an_unauthenticated_gh_is_a_hinted_error() {
    let env = setup();
    hpds(&env)
        .arg("inbox")
        .env("GH_AUTH_EXIT", "1")
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("error:")
                .and(predicate::str::contains("not logged in"))
                .and(predicate::str::contains("hint:"))
                .and(predicate::str::contains("gh auth login"))
                .and(predicate::str::contains("hpds inbox")),
        )
        .stdout("");
    assert_eq!(lines(&env.log), ["auth status"]);
}

#[test]
fn an_unknown_login_is_a_hinted_error() {
    let env = setup();
    hpds(&env)
        .arg("inbox")
        .env("GH_USER_EXIT", "1")
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("error:")
                .and(predicate::str::contains("hint:"))
                .and(predicate::str::contains("gh auth status")),
        )
        .stdout("");
    assert_eq!(lines(&env.log), ["auth status", "api user"]);
}

#[test]
fn an_unknown_org_is_a_hinted_error() {
    // GitHub answers a login it cannot resolve with a `null` owner and no
    // errors, and gh exits 0; the empty searches must not pass for an
    // empty inbox.
    let env = setup();
    hpds(&env)
        .args(["inbox", "--org", "no-such-org-example"])
        .env("GH_GRAPHQL_STDOUT", fixture_path(UNKNOWN_ORG_FIXTURE))
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains(
                "error: GitHub has no user or organization `no-such-org-example`",
            )
            .and(predicate::str::contains("hint:"))
            .and(predicate::str::contains("--org"))
            .and(predicate::str::contains("gh auth status")),
        )
        .stdout("");
    assert_eq!(lines(&env.log), ["auth status", "api user", "api graphql"]);
}

#[test]
fn an_unknown_org_is_an_error_in_every_format() {
    let env = setup();
    for format in ["json", "markdown"] {
        hpds(&env)
            .args(["inbox", "--org", "no-such-org-example", "--format", format])
            .env("GH_GRAPHQL_STDOUT", fixture_path(UNKNOWN_ORG_FIXTURE))
            .assert()
            .code(1)
            .stdout("");
    }
}

#[test]
fn a_user_login_is_searched_like_an_organization() {
    // GitHub's `org:` qualifier matches user accounts too, and the owner
    // the request asks for resolves for either kind of account.
    let env = setup();
    let owner = canned(
        &env,
        "user-owner.json",
        r#"{"data": {"repositoryOwner": {"login": "alice-example"},
                     "reviews": {"issueCount": 0, "nodes": []},
                     "prs": {"issueCount": 0, "nodes": []},
                     "issues": {"issueCount": 0, "nodes": []}}}"#,
    );
    let assert = hpds(&env)
        .args(["inbox", "--org", "alice-example"])
        .env("GH_GRAPHQL_STDOUT", &owner)
        .assert()
        .success();
    assert_eq!(lines(&env.fields), expected_fields(Some("alice-example")));
    assert_eq!(graphql_requests(&env), 1);
    assert!(
        stdout_of(&assert).starts_with("alice-example: waiting on @alice-example\n"),
        "{}",
        stdout_of(&assert)
    );
    assert_eq!(stderr_of(&assert), "");
}

#[test]
fn a_failed_graphql_request_surfaces_ghs_stderr() {
    let env = setup();
    let empty = canned(&env, "empty.json", "");
    hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDOUT", &empty)
        .env(
            "GH_GRAPHQL_STDERR",
            "gh: HTTP 502: Bad Gateway (https://api.github.com/graphql)",
        )
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("error:")
                .and(predicate::str::contains("HTTP 502: Bad Gateway"))
                .and(predicate::str::contains("hint:")),
        )
        .stdout("");
    assert_eq!(lines(&env.log), ["auth status", "api user", "api graphql"]);
}

#[test]
fn a_graphql_error_without_data_is_a_hinted_error() {
    let env = setup();
    let errors = canned(
        &env,
        "errors.json",
        r#"{"errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded for user ID 1."}]}"#,
    );
    let rate_limited = |args: &[&str]| {
        let assert = hpds(&env)
            .args(args)
            .env("GH_GRAPHQL_STDOUT", &errors)
            .env(
                "GH_GRAPHQL_STDERR",
                "gh: API rate limit exceeded for user ID 1.\n\
                 gh: Try again in a few minutes.",
            )
            .env("GH_GRAPHQL_EXIT", "1")
            .assert()
            .code(1)
            .stdout("");
        stderr_of(&assert)
    };

    // GitHub's message is reported once, with what only gh said after it.
    let stderr = rate_limited(&["inbox"]);
    assert!(
        stderr.starts_with(
            "error: GitHub returned an error: API rate limit exceeded for user ID 1.\n\
             Try again in a few minutes.\n"
        ),
        "{stderr}"
    );
    assert_eq!(stderr.matches("API rate limit exceeded").count(), 1);
    let hint = stderr
        .lines()
        .find(|line| line.starts_with("hint:"))
        .expect("a hint line");
    assert!(hint.contains("gh auth status"), "{hint}");
    assert!(hint.contains("organization name"), "{hint}");

    // With no organization in play, the hint does not send the user to
    // check one.
    let stderr = rate_limited(&["inbox", "--all"]);
    let hint = stderr
        .lines()
        .find(|line| line.starts_with("hint:"))
        .expect("a hint line");
    assert!(hint.contains("gh auth status"), "{hint}");
    assert!(!hint.contains("organization"), "{hint}");
}

#[test]
fn a_response_missing_a_search_is_a_hinted_error() {
    let env = setup();
    let missing = canned(
        &env,
        "missing.json",
        r#"{"data": {"repositoryOwner": {"login": "example-org"},
                     "reviews": {"issueCount": 0, "nodes": []},
                     "issues": {"issueCount": 0, "nodes": []}}}"#,
    );
    hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDOUT", &missing)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("could not parse").and(predicate::str::contains("hint:")))
        .stdout("");
}

#[test]
fn a_failed_exit_without_graphql_errors_is_still_a_failure() {
    let env = setup();
    hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDERR", "gh: something unexpected happened")
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("something unexpected happened"))
        .stdout("");
}

#[test]
fn unparsable_graphql_output_is_a_hinted_error() {
    let env = setup();
    let garbage = canned(&env, "garbage.json", "<html>not json</html>");
    hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDOUT", &garbage)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("could not parse").and(predicate::str::contains("hint:")))
        .stdout("");
}

#[test]
fn control_characters_in_ghs_stderr_never_reach_the_terminal() {
    let env = setup();
    let empty = canned(&env, "empty.json", "");
    let assert = hpds(&env)
        .arg("inbox")
        .env("GH_GRAPHQL_STDOUT", &empty)
        .env(
            "GH_GRAPHQL_STDERR",
            "gh: bad\x1b[2J\x1b]8;;https://evil.example\x07 news",
        )
        .env("GH_GRAPHQL_EXIT", "1")
        .assert()
        .code(1);
    let stderr = stderr_of(&assert);
    assert!(stderr.contains("bad"), "{stderr}");
    assert!(!stderr.contains('\x1b'), "{stderr:?}");
    assert!(!stderr.contains('\x07'), "{stderr:?}");
}
