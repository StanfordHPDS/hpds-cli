//! The three inbox views: a terminal listing, a markdown report, and a
//! stable JSON document. The text and markdown renderers take the time
//! they measure ages against, and the text renderer takes whether to use
//! color, so output is deterministic.
//!
//! Text from GitHub (titles, logins, slugs, URLs) passes through
//! [`printable`] before it reaches the text or markdown views, so a title
//! carrying escape sequences cannot restyle or rewrite the terminal. The
//! markdown view also escapes markdown syntax in link labels, titles, and
//! warnings, so none of them can hide a link behind other text, embed
//! HTML, or add formatting.

use anstyle::{AnsiColor, Color, Style};
use anyhow::Context;
use serde::Serialize;

use super::age::{self, Freshness};
use super::{Inbox, Item, PAGE_SIZE, PullRequest, ReviewRequest, Scope, printable};
use crate::ui::{HINT_STYLE, SUCCESS_STYLE, paint};

const HEADER_STYLE: Style = Style::new().bold();
const SECTION_STYLE: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Magenta)));
const LINK_STYLE: Style = HINT_STYLE.bold();
const FRESH_STYLE: Style = SUCCESS_STYLE;
const RECENT_STYLE: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)));
const DIM_STYLE: Style = Style::new().dimmed();

/// Separates the parts of an entry's meta line.
const META_SEPARATOR: &str = " · ";

/// Render the terminal listing: a header, then the review requests,
/// assigned pull requests, and assigned issues, each entry on two lines
/// (`repo#number title`, then who opened it, how long ago it was updated,
/// and its tags). With color, `repo#number` is an OSC 8 hyperlink to the
/// entry; without it, the URL is printed on a third line and the output
/// holds no escape sequences. The listing leaves out the
/// [`truncation_note`] and [`Inbox::warnings`], which the caller reports
/// on their own. The result has no trailing newline.
pub fn render_text(inbox: &Inbox, now_unix_secs: i64, use_color: bool) -> String {
    let mut lines = vec![
        format!(
            "{}{}",
            paint(HEADER_STYLE, &printable(inbox.scope.label()), use_color),
            paint(
                DIM_STYLE,
                &format!(": waiting on @{}", printable(&inbox.user)),
                use_color
            ),
        ),
        String::new(),
    ];
    for (title, entries) in sections(inbox) {
        lines.push(format!(
            "{} {}",
            paint(SECTION_STYLE, title, use_color),
            paint(DIM_STYLE, &format!("({})", entries.len()), use_color),
        ));
        if entries.is_empty() {
            lines.push(format!("  {}", paint(DIM_STYLE, "none", use_color)));
        }
        for entry in &entries {
            let url = printable(&entry.item.url);
            let label = entry.label(&inbox.scope);
            let label = if use_color {
                paint(LINK_STYLE, &hyperlink(&url, &label), true)
            } else {
                label
            };
            lines.push(format!("  {label} {}", printable(&entry.item.title)));
            let (meta, days) = entry.meta(now_unix_secs);
            if !meta.is_empty() {
                lines.push(format!("    {}", paint(meta_style(days), &meta, use_color)));
            }
            if !use_color {
                lines.push(format!("    {url}"));
            }
        }
        lines.push(String::new());
    }
    finish(lines, false)
}

/// Render the markdown report: a `#` title, a `##` section per list, and
/// one bullet per entry linking `repo#number` to the entry, followed by
/// the title and the meta line in parentheses, with the markdown syntax
/// in the link label and the title escaped. A report with
/// [`Inbox::warnings`] closes with the [`partial_results_note`] and one
/// bullet per warning, so a reader cannot take an incomplete section for
/// a complete one; a truncated report ends with the [`truncation_note`].
/// The result has no trailing newline.
pub fn render_markdown(inbox: &Inbox, now_unix_secs: i64) -> String {
    let mut lines = vec![
        format!(
            "# {} dashboard for @{}",
            escape_markdown(&printable(inbox.scope.label())),
            escape_markdown(&printable(&inbox.user))
        ),
        String::new(),
    ];
    for (title, entries) in sections(inbox) {
        lines.push(format!("## {title} ({})", entries.len()));
        lines.push(String::new());
        if entries.is_empty() {
            lines.push("_None._".to_string());
        }
        for entry in &entries {
            let mut line = format!(
                "- [{}]({}) {}",
                escape_markdown(&entry.label(&inbox.scope)),
                printable(&entry.item.url),
                escape_markdown(&printable(&entry.item.title)),
            );
            let (meta, _) = entry.meta(now_unix_secs);
            if !meta.is_empty() {
                line.push_str(&format!(" ({meta})"));
            }
            lines.push(line);
        }
        lines.push(String::new());
    }
    if !inbox.warnings.is_empty() {
        lines.push(partial_results_note());
        lines.push(String::new());
        // The fixed lead-in keeps each message in the middle of its line,
        // where `escape_markdown` covers everything it could start.
        for warning in &inbox.warnings {
            lines.push(format!(
                "- Message: {}",
                escape_markdown(&printable(warning))
            ));
        }
        lines.push(String::new());
    }
    finish(lines, inbox.truncated)
}

/// Render the inbox as pretty-printed JSON.
///
/// STABLE schema (consumed by tooling): `user`; `org` (the organization
/// searched, or null when searching all of GitHub); `truncated`;
/// `warnings` (an array of strings, empty for a complete result: the
/// messages from GitHub and `gh` when GitHub returned partial results, so
/// the arrays may be missing entries); and three arrays sorted newest
/// update first. `assigned_issues` entries have
/// `number`, `title`, `url`, `repo` (`owner/name`), `author` (`ghost` for
/// a deleted account), and `updated_at` (RFC 3339, as GitHub sent it).
/// `assigned_prs` entries add `is_draft` and `review_decision` (GitHub's
/// value, such as `APPROVED`, or null). `review_requests` entries add
/// `direct` (the user is requested by name) and `teams` (the slugs of the
/// requested teams).
pub fn render_json(inbox: &Inbox) -> anyhow::Result<String> {
    #[derive(Serialize)]
    struct ItemJson<'a> {
        number: u64,
        title: &'a str,
        url: &'a str,
        repo: &'a str,
        author: &'a str,
        updated_at: &'a str,
    }

    #[derive(Serialize)]
    struct PullRequestJson<'a> {
        #[serde(flatten)]
        item: ItemJson<'a>,
        is_draft: bool,
        review_decision: Option<&'a str>,
    }

    #[derive(Serialize)]
    struct ReviewRequestJson<'a> {
        #[serde(flatten)]
        pr: PullRequestJson<'a>,
        direct: bool,
        teams: &'a [String],
    }

    #[derive(Serialize)]
    struct InboxJson<'a> {
        user: &'a str,
        org: Option<&'a str>,
        truncated: bool,
        warnings: &'a [String],
        review_requests: Vec<ReviewRequestJson<'a>>,
        assigned_prs: Vec<PullRequestJson<'a>>,
        assigned_issues: Vec<ItemJson<'a>>,
    }

    fn item(item: &Item) -> ItemJson<'_> {
        ItemJson {
            number: item.number,
            title: &item.title,
            url: &item.url,
            repo: &item.repo.name_with_owner,
            author: &item.author,
            updated_at: &item.updated_at,
        }
    }

    fn pull_request(pr: &PullRequest) -> PullRequestJson<'_> {
        PullRequestJson {
            item: item(&pr.item),
            is_draft: pr.is_draft,
            review_decision: pr.review_decision.as_deref(),
        }
    }

    let json = InboxJson {
        user: &inbox.user,
        org: match &inbox.scope {
            Scope::Org(org) => Some(org),
            Scope::All => None,
        },
        truncated: inbox.truncated,
        warnings: &inbox.warnings,
        review_requests: inbox
            .review_requests
            .iter()
            .map(|request| ReviewRequestJson {
                pr: pull_request(&request.pr),
                direct: request.direct,
                teams: &request.teams,
            })
            .collect(),
        assigned_prs: inbox.assigned_prs.iter().map(pull_request).collect(),
        assigned_issues: inbox.assigned_issues.iter().map(item).collect(),
    };
    serde_json::to_string_pretty(&json).context("could not serialize the inbox to JSON")
}

/// One rendered entry: the shared fields plus what its section shows.
struct Entry<'a> {
    item: &'a Item,
    /// Whether the meta line names the author (pull requests do, issues
    /// do not).
    show_author: bool,
    /// Draft, review decision, and team tags, in display order.
    tags: Vec<String>,
}

impl Entry<'_> {
    /// `repo#number`, with the short repo name for an organization and
    /// `owner/name` across all of GitHub.
    fn label(&self, scope: &Scope) -> String {
        let repo = match scope {
            Scope::Org(_) => &self.item.repo.name,
            Scope::All => &self.item.repo.name_with_owner,
        };
        format!("{}#{}", printable(repo), self.item.number)
    }

    /// The meta line and the entry's age in days. The age is `None`, and
    /// the line leaves out the update time, when the timestamp does not
    /// parse.
    fn meta(&self, now_unix_secs: i64) -> (String, Option<i64>) {
        let days = age::parse_rfc3339(&self.item.updated_at)
            .map(|updated| age::age_days(updated, now_unix_secs));
        let mut parts = Vec::new();
        if self.show_author {
            parts.push(format!("by @{}", printable(&self.item.author)));
        }
        if let Some(days) = days {
            parts.push(format!("updated {}", age::age_label(days)));
        }
        parts.extend(self.tags.iter().cloned());
        (parts.join(META_SEPARATOR), days)
    }
}

/// The three sections in display order, with their entries.
fn sections(inbox: &Inbox) -> [(&'static str, Vec<Entry<'_>>); 3] {
    [
        (
            "Review requests",
            inbox.review_requests.iter().map(review_entry).collect(),
        ),
        (
            "Assigned PRs",
            inbox.assigned_prs.iter().map(pr_entry).collect(),
        ),
        (
            "Assigned issues",
            inbox
                .assigned_issues
                .iter()
                .map(|item| Entry {
                    item,
                    show_author: false,
                    tags: Vec::new(),
                })
                .collect(),
        ),
    ]
}

fn pr_entry(pr: &PullRequest) -> Entry<'_> {
    let mut tags = Vec::new();
    if pr.is_draft {
        tags.push("draft".to_string());
    }
    match pr.review_decision.as_deref() {
        Some("APPROVED") => tags.push("approved".to_string()),
        Some("CHANGES_REQUESTED") => tags.push("changes requested".to_string()),
        _ => {}
    }
    Entry {
        item: &pr.item,
        show_author: true,
        tags,
    }
}

/// A review request's entry: its pull request's tags, plus the teams the
/// request came through when the user is not requested by name.
fn review_entry(request: &ReviewRequest) -> Entry<'_> {
    let mut entry = pr_entry(&request.pr);
    if !request.direct && !request.teams.is_empty() {
        let teams: Vec<String> = request.teams.iter().map(|team| printable(team)).collect();
        entry.tags.push(format!("via team {}", teams.join(", ")));
    }
    entry
}

/// The meta line style for an entry `days` old; dim when the age is
/// unknown.
fn meta_style(days: Option<i64>) -> Style {
    match days.map(age::freshness) {
        Some(Freshness::Fresh) => FRESH_STYLE,
        Some(Freshness::Recent) => RECENT_STYLE,
        Some(Freshness::Stale) | None => DIM_STYLE,
    }
}

/// End a view, whose last line is the blank one after its last block:
/// the truncation note goes after that line, or the line goes.
fn finish(mut lines: Vec<String>, truncated: bool) -> String {
    if truncated {
        lines.push(truncation_note());
    } else if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// The note for an inbox with [`Inbox::warnings`], which says that
/// GitHub returned partial results, so sections may be missing entries.
pub fn partial_results_note() -> String {
    "GitHub returned partial results; entries may be missing from this report.".to_string()
}

/// The note for a truncated inbox, which says that a section shows only
/// its first page of results.
pub fn truncation_note() -> String {
    format!("A section has more than {PAGE_SIZE} items; showing the first {PAGE_SIZE}.")
}

/// `text` with a backslash before each character that could start markdown
/// formatting, a link, an HTML tag, or an entity in the middle of a line.
/// Other punctuation, which is inert there, is left alone so the source
/// stays readable.
fn escape_markdown(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '~'
        ) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// An OSC 8 terminal hyperlink: `text`, clickable through to `url` in
/// terminals that support it and shown as plain `text` elsewhere.
fn hyperlink(url: &str, text: &str) -> String {
    format!("\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::super::{Item, PullRequest, Repo, ReviewRequest, Scope, parse_response};
    use super::*;

    /// 2026-12-09T12:00:00Z.
    const NOW: i64 = 1_796_817_600;

    fn fixture_inbox(scope: Scope) -> Inbox {
        let stdout = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/tool-output/gh/inbox-graphql.json"),
        )
        .expect("read recorded gh api graphql output");
        parse_response(&stdout, "alice-example", scope).expect("parse fixture")
    }

    fn org_inbox() -> Inbox {
        fixture_inbox(Scope::Org("example-org".to_string()))
    }

    fn empty_inbox() -> Inbox {
        Inbox {
            user: "alice-example".to_string(),
            scope: Scope::Org("example-org".to_string()),
            truncated: false,
            review_requests: vec![],
            assigned_prs: vec![],
            assigned_issues: vec![],
            warnings: vec![],
        }
    }

    fn item(title: &str, updated_at: &str) -> Item {
        Item {
            number: 9,
            title: title.to_string(),
            url: "https://github.com/example-org/demo/issues/9".to_string(),
            repo: Repo {
                name: "demo".to_string(),
                name_with_owner: "example-org/demo".to_string(),
            },
            author: "bob-example".to_string(),
            updated_at: updated_at.to_string(),
        }
    }

    // ---- text -----------------------------------------------------------

    #[test]
    fn plain_text_for_an_org() {
        insta::assert_snapshot!("text_org_plain", render_text(&org_inbox(), NOW, false));
    }

    #[test]
    fn plain_text_for_all_of_github_names_repos_with_their_owner() {
        let text = render_text(&fixture_inbox(Scope::All), NOW, false);
        assert!(
            text.starts_with("GitHub: waiting on @alice-example\n"),
            "{text}"
        );
        assert!(text.contains("  example-org/widget-tools#51 "), "{text}");
        assert!(!text.contains("  widget-tools#51 "), "{text}");
    }

    #[test]
    fn plain_text_has_no_escape_sequences_and_prints_every_url() {
        let inbox = org_inbox();
        let text = render_text(&inbox, NOW, false);
        assert!(!text.contains('\x1b'), "{text:?}");
        for request in &inbox.review_requests {
            assert!(text.contains(&request.pr.item.url), "{text}");
        }
        for issue in &inbox.assigned_issues {
            assert!(text.contains(&issue.url), "{text}");
        }
    }

    #[test]
    fn colored_text_links_each_entry_with_osc_8() {
        let text = render_text(&org_inbox(), NOW, true);
        assert!(
            text.contains(
                "\x1b]8;;https://github.com/example-org/widget-tools/pull/51\x1b\\widget-tools#51\x1b]8;;\x1b\\"
            ),
            "{text:?}"
        );
        // Bold cyan around the link, bold magenta section titles.
        assert!(text.contains("\x1b[1m\x1b[36m\x1b]8;;"), "{text:?}");
        assert!(text.contains("\x1b[1m\x1b[35mReview requests"), "{text:?}");
        // With hyperlinks, the bare URL line is left out.
        assert!(
            !text.contains("    https://github.com/example-org/widget-tools/pull/51"),
            "{text:?}"
        );
    }

    #[test]
    fn colored_meta_lines_follow_the_age_of_the_update() {
        let text = render_text(&org_inbox(), NOW, true);
        // Updated today: green.
        assert!(
            text.contains("\x1b[32mby @carol-example · updated today"),
            "{text:?}"
        );
        // Eight days old: yellow.
        assert!(
            text.contains("\x1b[33mby @alice-example · updated 8 days ago"),
            "{text:?}"
        );
        // Nineteen days old: dim.
        assert!(
            text.contains("\x1b[2mby @ghost · updated 19 days ago"),
            "{text:?}"
        );
    }

    #[test]
    fn review_tags_mark_drafts_decisions_and_team_requests() {
        let text = render_text(&org_inbox(), NOW, false);
        assert!(
            text.contains(
                "    by @ghost · updated 19 days ago · draft · changes requested · via team methods-core, data-science"
            ),
            "{text}"
        );
        assert!(
            text.contains("    by @carol-example · updated today · approved\n"),
            "{text}"
        );
        // A named request carries no team tag even when a team is requested too.
        assert!(
            text.contains("    by @bob-example · updated 1 day ago\n"),
            "{text}"
        );
    }

    #[test]
    fn issues_leave_out_the_author() {
        let text = render_text(&org_inbox(), NOW, false);
        assert!(
            text.contains(
                "  widget-tools#60 Retry budget is not configurable\n    updated 1 day ago\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn empty_sections_say_none() {
        let text = render_text(&empty_inbox(), NOW, false);
        assert_eq!(
            text,
            "example-org: waiting on @alice-example\n\
             \n\
             Review requests (0)\n  none\n\
             \n\
             Assigned PRs (0)\n  none\n\
             \n\
             Assigned issues (0)\n  none"
        );
    }

    #[test]
    fn a_truncated_markdown_report_ends_with_the_note() {
        let mut inbox = empty_inbox();
        let note = "A section has more than 100 items; showing the first 100.";
        assert_eq!(truncation_note(), note);
        assert!(!render_markdown(&inbox, NOW).contains(note));
        inbox.truncated = true;
        assert!(render_markdown(&inbox, NOW).ends_with(&format!("\n\n{note}")));
    }

    #[test]
    fn a_partial_markdown_report_ends_with_a_note_listing_the_warnings() {
        let mut inbox = empty_inbox();
        assert!(!render_markdown(&inbox, NOW).contains("partial results"));
        inbox.warnings = vec![
            "Resource protected by organization SAML enforcement.".to_string(),
            "# Not a heading: see <https://sso.example/a_b> *now*".to_string(),
        ];
        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.ends_with(
                "## Assigned issues (0)\n\n_None._\n\
                 \n\
                 GitHub returned partial results; entries may be missing from this report.\n\
                 \n\
                 - Message: Resource protected by organization SAML enforcement.\n\
                 - Message: # Not a heading: see \\<https://sso.example/a\\_b\\> \\*now\\*"
            ),
            "{markdown}"
        );
    }

    #[test]
    fn a_partial_and_truncated_markdown_report_carries_both_notes() {
        let mut inbox = empty_inbox();
        inbox.warnings = vec!["Could not resolve a node".to_string()];
        inbox.truncated = true;
        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.ends_with(&format!(
                "\n\n{}\n\n- Message: Could not resolve a node\n\n{}",
                partial_results_note(),
                truncation_note()
            )),
            "{markdown}"
        );
    }

    #[test]
    fn the_text_listing_leaves_the_warnings_to_the_caller() {
        let mut inbox = empty_inbox();
        let complete = render_text(&inbox, NOW, false);
        inbox.warnings = vec!["Could not resolve a node".to_string()];
        assert_eq!(render_text(&inbox, NOW, false), complete);
    }

    #[test]
    fn the_text_listing_leaves_the_truncation_note_to_the_caller() {
        // The command layer prints the note as a warning on stderr, so
        // the listing itself ends with its last section either way.
        let mut inbox = empty_inbox();
        let untruncated = render_text(&inbox, NOW, false);
        inbox.truncated = true;
        let truncated = render_text(&inbox, NOW, false);
        assert_eq!(truncated, untruncated);
        assert!(!truncated.contains(&truncation_note()), "{truncated}");
        assert!(
            truncated.ends_with("Assigned issues (0)\n  none"),
            "{truncated}"
        );
    }

    #[test]
    fn an_unparsable_timestamp_renders_without_an_age() {
        let mut inbox = empty_inbox();
        inbox.assigned_prs.push(PullRequest {
            item: item("Odd clock", "sometime"),
            is_draft: true,
            review_decision: None,
        });
        inbox
            .assigned_issues
            .push(item("No clock at all", "sometime"));
        let text = render_text(&inbox, NOW, false);
        assert!(
            text.contains("  demo#9 Odd clock\n    by @bob-example · draft\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "  demo#9 No clock at all\n    https://github.com/example-org/demo/issues/9"
            ),
            "{text}"
        );
        assert!(!text.contains("updated"), "{text}");
        let colored = render_text(&inbox, NOW, true);
        assert!(
            colored.contains("\x1b[2mby @bob-example · draft"),
            "{colored:?}"
        );
        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.contains(
                "- [demo#9](https://github.com/example-org/demo/issues/9) Odd clock (by @bob-example · draft)\n"
            ),
            "{markdown}"
        );
        assert!(
            markdown.ends_with(
                "- [demo#9](https://github.com/example-org/demo/issues/9) No clock at all"
            ),
            "{markdown}"
        );
    }

    #[test]
    fn control_characters_from_github_never_reach_the_terminal() {
        let mut inbox = empty_inbox();
        let mut sneaky = item(
            "Innocent\x1b]8;;https://evil.example\x07 title\r",
            "2026-12-09T06:21:52Z",
        );
        sneaky.author = "bob\x1b[2J".to_string();
        sneaky.url = "https://github.com/example-org/demo/issues/9\x1b\\".to_string();
        inbox.assigned_prs.push(PullRequest {
            item: sneaky.clone(),
            is_draft: false,
            review_decision: None,
        });
        inbox.review_requests.push(ReviewRequest {
            pr: PullRequest {
                item: sneaky.clone(),
                is_draft: false,
                review_decision: None,
            },
            direct: false,
            teams: vec!["team\x1b[31m".to_string()],
        });
        inbox.assigned_issues.push(sneaky);
        for output in [
            render_text(&inbox, NOW, false),
            render_markdown(&inbox, NOW),
        ] {
            assert!(!output.contains('\x1b'), "{output:?}");
            assert!(!output.contains('\x07'), "{output:?}");
            assert!(!output.contains('\r'), "{output:?}");
        }
        let colored = render_text(&inbox, NOW, true);
        assert!(!colored.contains('\x07'), "{colored:?}");
        assert!(!colored.contains("\x1b[2J"), "{colored:?}");
        assert!(!colored.contains("\x1b[31m"), "{colored:?}");
        assert!(!colored.contains("evil.example\x1b"), "{colored:?}");
    }

    // ---- markdown -------------------------------------------------------

    #[test]
    fn markdown_for_an_org() {
        insta::assert_snapshot!("markdown_org", render_markdown(&org_inbox(), NOW));
    }

    #[test]
    fn markdown_for_all_of_github() {
        let markdown = render_markdown(&fixture_inbox(Scope::All), NOW);
        assert!(
            markdown.starts_with("# GitHub dashboard for @alice-example\n"),
            "{markdown}"
        );
        assert!(
            markdown.contains(
                "- [example-org/widget-tools#51](https://github.com/example-org/widget-tools/pull/51) "
            ),
            "{markdown}"
        );
    }

    #[test]
    fn markdown_marks_empty_sections() {
        assert_eq!(
            render_markdown(&empty_inbox(), NOW),
            "# example-org dashboard for @alice-example\n\
             \n\
             ## Review requests (0)\n\n_None._\n\
             \n\
             ## Assigned PRs (0)\n\n_None._\n\
             \n\
             ## Assigned issues (0)\n\n_None._"
        );
    }

    #[test]
    fn markdown_escapes_formatting_in_titles() {
        let mut inbox = empty_inbox();
        inbox.assigned_issues.push(item(
            r"Use [this](https://evil.example) *now* `x` <b>_y_</b> & ~z~ \",
            "2026-12-09T06:21:52Z",
        ));
        let markdown = render_markdown(&inbox, NOW);
        let line = markdown
            .lines()
            .find(|line| line.starts_with("- [demo#9]"))
            .expect("the issue's bullet");
        assert_eq!(
            line,
            r"- [demo#9](https://github.com/example-org/demo/issues/9) Use \[this\](https://evil.example) \*now\* \`x\` \<b\>\_y\_\</b\> \& \~z\~ \\ (updated today)"
        );
    }

    #[test]
    fn markdown_escapes_formatting_in_link_labels() {
        let mut inbox = empty_inbox();
        let mut sneaky = item("A title", "2026-12-09T06:21:52Z");
        sneaky.repo.name = "my_repo](https://evil.example) [x".to_string();
        sneaky.repo.name_with_owner = "example_org/my_repo*".to_string();
        inbox.assigned_issues.push(sneaky);

        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.contains(
                r"- [my\_repo\](https://evil.example) \[x#9](https://github.com/example-org/demo/issues/9) A title"
            ),
            "{markdown}"
        );

        inbox.scope = Scope::All;
        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.contains(
                r"- [example\_org/my\_repo\*#9](https://github.com/example-org/demo/issues/9) A title"
            ),
            "{markdown}"
        );
    }

    #[test]
    fn markdown_leaves_ordinary_titles_alone() {
        let mut inbox = empty_inbox();
        inbox.assigned_issues.push(item(
            "Bump v0.2.0-rc.1 (follow-up): 100% done!",
            "2026-12-09T06:21:52Z",
        ));
        let markdown = render_markdown(&inbox, NOW);
        assert!(
            markdown.contains(") Bump v0.2.0-rc.1 (follow-up): 100% done! (updated today)"),
            "{markdown}"
        );
    }

    #[test]
    fn markdown_has_no_escape_sequences() {
        assert!(!render_markdown(&org_inbox(), NOW).contains('\x1b'));
    }

    // ---- JSON -----------------------------------------------------------

    #[test]
    fn json_schema_for_an_org() {
        // Tooling consumes this schema; the snapshot pins field names,
        // order, and casing.
        insta::assert_snapshot!("json_org", render_json(&org_inbox()).expect("render json"));
    }

    #[test]
    fn json_for_all_of_github_has_a_null_org() {
        let json = render_json(&fixture_inbox(Scope::All)).expect("render json");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(value["org"], serde_json::Value::Null);
        assert_eq!(value["user"], "alice-example");
        assert_eq!(
            value["review_requests"][0]["repo"],
            "example-org/widget-tools"
        );
    }

    #[test]
    fn json_carries_the_warnings() {
        let mut inbox = empty_inbox();
        let complete: serde_json::Value =
            serde_json::from_str(&render_json(&inbox).expect("render json")).expect("valid json");
        assert_eq!(complete["warnings"], serde_json::json!([]));

        inbox.warnings = vec![
            "Resource protected by organization SAML enforcement.".to_string(),
            "Authorize in your web browser:  https://sso.example/a_b".to_string(),
        ];
        let partial: serde_json::Value =
            serde_json::from_str(&render_json(&inbox).expect("render json")).expect("valid json");
        assert_eq!(
            partial["warnings"],
            serde_json::json!([
                "Resource protected by organization SAML enforcement.",
                "Authorize in your web browser:  https://sso.example/a_b"
            ])
        );
    }

    #[test]
    fn json_carries_the_truncated_flag() {
        let mut inbox = empty_inbox();
        inbox.truncated = true;
        let value: serde_json::Value =
            serde_json::from_str(&render_json(&inbox).expect("render json")).expect("valid json");
        assert_eq!(value["truncated"], true);
        assert_eq!(value["org"], "example-org");
        assert_eq!(value["assigned_issues"], serde_json::json!([]));
    }
}
