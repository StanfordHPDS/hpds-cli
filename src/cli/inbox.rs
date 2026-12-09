//! `hpds inbox`: command layer for the inbox -- check gh, resolve the
//! signed-in login, send the single GraphQL request, and print the
//! listing, markdown report, or JSON.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use clap::{Args, ValueEnum};

use crate::gitx::{self, GhAuth, repo::DEFAULT_ORG};
use crate::inbox::{self, Inbox, InboxError, Scope, render};
use crate::ui::{self, HintExt};

#[derive(Debug, Args)]
pub struct InboxArgs {
    /// GitHub organization to search
    #[arg(long, value_name = "ORG", default_value = DEFAULT_ORG, conflicts_with = "all")]
    org: String,

    /// Search all of GitHub instead of one organization
    #[arg(long)]
    all: bool,

    /// Output format
    #[arg(long, value_enum, default_value_t = InboxFormat::Text)]
    format: InboxFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum InboxFormat {
    Text,
    Markdown,
    Json,
}

pub fn run(args: InboxArgs) -> anyhow::Result<()> {
    ensure_gh_ready()?;
    let login = gitx::gh_login()
        .ok_or_else(|| anyhow::anyhow!("could not find out which GitHub account gh is using"))
        .hint("run `gh auth status` to check the login, then re-run `hpds inbox`")?;
    let scope = if args.all {
        Scope::All
    } else {
        Scope::Org(args.org)
    };

    let inbox = fetch(&login, scope)?;
    for warning in &inbox.warnings {
        ui::warn(&format!(
            "GitHub left some results out of the inbox: {warning}"
        ));
    }

    let now = now_unix_secs();
    match args.format {
        InboxFormat::Text => {
            ui::println(&render::render_text(&inbox, now, ui::stdout_colors()));
            if inbox.truncated {
                ui::warn(&render::truncation_note());
            }
        }
        InboxFormat::Markdown => ui::data(&render::render_markdown(&inbox, now)),
        InboxFormat::Json => ui::data(&render::render_json(&inbox)?),
    }
    Ok(())
}

/// Fail fast, before any search, when `gh` cannot serve the inbox.
fn ensure_gh_ready() -> anyhow::Result<()> {
    match gitx::gh_auth()? {
        GhAuth::Authenticated => Ok(()),
        GhAuth::Unauthenticated(_) => {
            Err(anyhow::anyhow!("not logged in to GitHub (needed to search for your open work)"))
                .hint("run `gh auth login`, then re-run `hpds inbox`")
        }
        GhAuth::NotInstalled => Err(anyhow::anyhow!(
            "the GitHub CLI (`gh`) is not installed or not on PATH (needed to search for your open work)"
        ))
        .hint(
            "install it from https://cli.github.com/ and run `gh auth login`, \
             then re-run `hpds inbox`",
        ),
    }
}

/// Run the single `gh api graphql` request for `login` in `scope` and
/// parse its answer.
///
/// `gh api graphql` exits non-zero whenever the response carries GraphQL
/// errors, even when it carries data too, so a failed exit whose output
/// still parses with GitHub's errors attached is a partial result, not a
/// failure.
fn fetch(login: &str, scope: Scope) -> anyhow::Result<Inbox> {
    let queries = inbox::search_queries(login, &scope);
    let out = Command::new(gitx::gh_program())
        .args(queries.gh_args())
        .output()
        .context("could not run `gh api graphql`")
        .hint("install the GitHub CLI from https://cli.github.com/ and run `gh auth login`")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    match inbox::parse_response(&stdout, login, scope) {
        Ok(inbox) if out.status.success() || !inbox.warnings.is_empty() => Ok(inbox),
        Err(err) if out.status.success() => {
            let hint = parse_failure_hint(&err);
            Err(anyhow::Error::new(err)).hint(hint)
        }
        _ => Err(anyhow::anyhow!(
            "`gh api graphql` failed: {}",
            gh_stderr(&out.stderr)
        ))
        .hint("check `gh auth status` and your network connection, then re-run `hpds inbox`"),
    }
}

/// What to do about a response `gh` reported as a success that did not
/// become an inbox.
fn parse_failure_hint(err: &InboxError) -> &'static str {
    match err {
        InboxError::Api(_) => {
            "check `gh auth status` and the organization name, then re-run `hpds inbox`"
        }
        InboxError::Malformed(_) | InboxError::NoData => {
            "re-run `hpds inbox`; if this keeps happening, update gh and report it"
        }
    }
}

/// gh's stderr, trimmed, with every control character replaced, so a
/// message relayed from GitHub cannot restyle the terminal.
fn gh_stderr(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<String> = text.trim().lines().map(inbox::printable).collect();
    if lines.is_empty() {
        "gh printed no error message".to_string()
    } else {
        lines.join("\n")
    }
}

/// The current time in unix seconds; a clock set before 1970 counts as
/// the epoch itself.
fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}
