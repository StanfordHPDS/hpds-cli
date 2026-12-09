//! The three inbox views: a terminal listing, a markdown report, and a
//! stable JSON document. Every renderer takes the time it measures ages
//! against, so output is deterministic.

use super::Inbox;

/// Render the terminal listing.
pub fn render_text(inbox: &Inbox, now_unix_secs: i64, use_color: bool) -> String {
    let _ = (inbox, now_unix_secs, use_color);
    todo!()
}

/// Render the markdown report.
pub fn render_markdown(inbox: &Inbox, now_unix_secs: i64) -> String {
    let _ = (inbox, now_unix_secs);
    todo!()
}

/// Render the inbox as pretty-printed JSON.
pub fn render_json(inbox: &Inbox) -> anyhow::Result<String> {
    let _ = inbox;
    todo!()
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
    fn a_truncated_inbox_ends_with_a_note() {
        let mut inbox = empty_inbox();
        let note = "A section has more than 100 items; showing the first 100.";
        assert!(!render_text(&inbox, NOW, false).contains(note));
        assert!(!render_markdown(&inbox, NOW).contains(note));
        inbox.truncated = true;
        assert!(render_text(&inbox, NOW, false).ends_with(&format!("\n\n{note}")));
        assert!(render_markdown(&inbox, NOW).ends_with(&format!("\n\n{note}")));
    }

    #[test]
    fn an_unparseable_timestamp_renders_without_an_age() {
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
