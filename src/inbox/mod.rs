//! The core behind `hpds inbox`: open GitHub work waiting on the signed-in
//! user, gathered in a single GraphQL request.
//!
//! Three searches (pull requests requesting the user's review, pull
//! requests assigned to the user, and issues assigned to the user) travel
//! in one `gh api graphql` call, because several `gh search` calls in a
//! burst trip GitHub's secondary rate limit. This module builds the search
//! strings and the GraphQL document, parses the response into an [`Inbox`],
//! and renders it as text, markdown, or JSON. It never spawns `gh` and
//! never prints; the command layer does both.

mod age;
pub mod render;

/// How many results each search returns. A search reporting more matches
/// than this marks the inbox as truncated.
pub const PAGE_SIZE: u64 = 100;

/// The GraphQL document sent to `gh api graphql`. It takes the three search
/// strings from [`search_queries`] as the `$reviews`, `$prs`, and `$issues`
/// variables and returns one aliased search per section.
pub const GRAPHQL_QUERY: &str = "";

/// Where the searches look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Repositories owned by one GitHub organization.
    Org(String),
    /// Every repository on GitHub the user can see.
    All,
}

impl Scope {
    /// The name shown in report headers: the organization, or `GitHub`.
    pub fn label(&self) -> &str {
        todo!()
    }
}

/// The three GitHub search strings, one per inbox section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQueries {
    /// Open pull requests requesting the user's review.
    pub reviews: String,
    /// Open pull requests assigned to the user.
    pub prs: String,
    /// Open issues assigned to the user.
    pub issues: String,
}

impl SearchQueries {
    /// The arguments to pass to `gh` for the single GraphQL request:
    /// `api graphql` with the document and each search string as raw
    /// (`-f`) fields.
    pub fn gh_args(&self) -> Vec<String> {
        todo!()
    }
}

/// Build the three search strings for `login` in `scope`. Archived
/// repositories are excluded.
pub fn search_queries(login: &str, scope: &Scope) -> SearchQueries {
    let _ = (login, scope);
    todo!()
}

/// A repository as GitHub names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The short name, such as `widget-tools`.
    pub name: String,
    /// The `owner/name` form, such as `example-org/widget-tools`.
    pub name_with_owner: String,
}

/// The fields every inbox entry shares, issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The issue or pull request number.
    pub number: u64,
    /// The title as written on GitHub.
    pub title: String,
    /// The web URL.
    pub url: String,
    /// The repository the entry belongs to.
    pub repo: Repo,
    /// The author's login, or `ghost` for a deleted account.
    pub author: String,
    /// The last update time as GitHub reports it (RFC 3339).
    pub updated_at: String,
}

/// An open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// The fields shared with issues.
    pub item: Item,
    /// Whether the pull request is a draft.
    pub is_draft: bool,
    /// GitHub's review decision (`APPROVED`, `CHANGES_REQUESTED`, or
    /// `REVIEW_REQUIRED`), when there is one.
    pub review_decision: Option<String>,
}

/// A pull request requesting the user's review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRequest {
    /// The pull request.
    pub pr: PullRequest,
    /// Whether the user is requested by name, rather than only through a
    /// team.
    pub direct: bool,
    /// The slugs of the teams whose review is requested.
    pub teams: Vec<String>,
}

/// Everything waiting on the user, each list sorted newest update first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbox {
    /// The signed-in user's login.
    pub user: String,
    /// Where the searches looked.
    pub scope: Scope,
    /// Whether any search matched more than [`PAGE_SIZE`] entries, so a
    /// section shows only the first page.
    pub truncated: bool,
    /// Pull requests requesting the user's review.
    pub review_requests: Vec<ReviewRequest>,
    /// Pull requests assigned to the user.
    pub assigned_prs: Vec<PullRequest>,
    /// Issues assigned to the user.
    pub assigned_issues: Vec<Item>,
}

/// Why a `gh api graphql` response could not become an [`Inbox`].
#[derive(Debug, thiserror::Error)]
pub enum InboxError {
    /// The output is not JSON, or not the shape the query asks for.
    #[error("could not parse the GitHub GraphQL response")]
    Malformed(#[source] serde_json::Error),
    /// GitHub answered with GraphQL errors.
    #[error("GitHub returned an error: {}", .0.join("; "))]
    Api(Vec<String>),
    /// The response carries neither data nor errors.
    #[error("the GitHub GraphQL response has no data")]
    NoData,
}

/// Parse the stdout of `gh api graphql` (run with [`GRAPHQL_QUERY`] and
/// the strings from [`search_queries`]) into an [`Inbox`] for `login` in
/// `scope`.
pub fn parse_response(stdout: &str, login: &str, scope: Scope) -> Result<Inbox, InboxError> {
    let _ = (stdout, login, scope);
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/tool-output/gh/inbox-graphql.json"),
        )
        .expect("read recorded gh api graphql output")
    }

    fn org() -> Scope {
        Scope::Org("example-org".to_string())
    }

    fn numbers<'a>(items: impl IntoIterator<Item = &'a Item>) -> Vec<u64> {
        items.into_iter().map(|item| item.number).collect()
    }

    /// A response with one review-request node and the given issue counts.
    fn response_with(node: &str, counts: [u64; 3]) -> String {
        format!(
            r#"{{"data": {{
                "reviews": {{"issueCount": {}, "nodes": [{node}]}},
                "prs": {{"issueCount": {}, "nodes": []}},
                "issues": {{"issueCount": {}, "nodes": []}}
            }}}}"#,
            counts[0], counts[1], counts[2]
        )
    }

    fn pr_node(updated_at: &str, reviewers: &str) -> String {
        format!(
            r#"{{"number": 1, "title": "A change", "url": "https://github.com/example-org/demo/pull/1",
                "updatedAt": "{updated_at}", "isDraft": false, "reviewDecision": null,
                "repository": {{"name": "demo", "nameWithOwner": "example-org/demo"}},
                "author": {{"login": "bob-example"}},
                "reviewRequests": {{"nodes": [{reviewers}]}}}}"#
        )
    }

    // ---- search strings and the GraphQL document -------------------------

    #[test]
    fn org_scope_searches_carry_the_org_qualifier() {
        let queries = search_queries("alice-example", &org());
        assert_eq!(
            queries.reviews,
            "org:example-org is:pr is:open archived:false review-requested:alice-example"
        );
        assert_eq!(
            queries.prs,
            "org:example-org is:pr is:open archived:false assignee:alice-example"
        );
        assert_eq!(
            queries.issues,
            "org:example-org is:issue is:open archived:false assignee:alice-example"
        );
    }

    #[test]
    fn all_scope_searches_drop_the_org_qualifier() {
        let queries = search_queries("alice-example", &Scope::All);
        assert_eq!(
            queries.reviews,
            "is:pr is:open archived:false review-requested:alice-example"
        );
        assert_eq!(
            queries.prs,
            "is:pr is:open archived:false assignee:alice-example"
        );
        assert_eq!(
            queries.issues,
            "is:issue is:open archived:false assignee:alice-example"
        );
    }

    #[test]
    fn gh_args_send_the_document_and_searches_as_raw_fields() {
        let queries = search_queries("alice-example", &org());
        let args = queries.gh_args();
        assert_eq!(
            args,
            [
                "api".to_string(),
                "graphql".to_string(),
                "-f".to_string(),
                format!("query={GRAPHQL_QUERY}"),
                "-f".to_string(),
                format!("reviews={}", queries.reviews),
                "-f".to_string(),
                format!("prs={}", queries.prs),
                "-f".to_string(),
                format!("issues={}", queries.issues),
            ]
        );
    }

    #[test]
    fn graphql_document_declares_the_variables_and_aliased_searches() {
        for needle in [
            "$reviews: String!",
            "$prs: String!",
            "$issues: String!",
            "reviews: search(query: $reviews, type: ISSUE, first: 100)",
            "prs: search(query: $prs, type: ISSUE, first: 100)",
            "issues: search(query: $issues, type: ISSUE, first: 100)",
        ] {
            assert!(GRAPHQL_QUERY.contains(needle), "missing {needle:?}");
        }
        assert_eq!(GRAPHQL_QUERY.matches("issueCount").count(), 3);
        assert!(GRAPHQL_QUERY.contains(&format!("first: {PAGE_SIZE}")));
    }

    #[test]
    fn graphql_document_selects_every_field_the_parser_reads() {
        for needle in [
            "fragment pr on PullRequest",
            "... on Issue",
            "number",
            "title",
            "url",
            "updatedAt",
            "isDraft",
            "reviewDecision",
            "repository { name nameWithOwner }",
            "author { login }",
            "reviewRequests(first: 50)",
            "requestedReviewer { __typename ... on User { login } ... on Team { slug } }",
        ] {
            assert!(GRAPHQL_QUERY.contains(needle), "missing {needle:?}");
        }
    }

    #[test]
    fn scope_labels_name_the_org_or_github() {
        assert_eq!(org().label(), "example-org");
        assert_eq!(Scope::All.label(), "GitHub");
    }

    // ---- parsing the recorded response ----------------------------------

    #[test]
    fn parses_the_recorded_response() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        assert_eq!(inbox.user, "alice-example");
        assert_eq!(inbox.scope, org());
        assert!(!inbox.truncated);
        assert_eq!(inbox.review_requests.len(), 3);
        assert_eq!(inbox.assigned_prs.len(), 1);
        assert_eq!(inbox.assigned_issues.len(), 2);

        let pr = &inbox.assigned_prs[0];
        assert_eq!(
            pr.item,
            Item {
                number: 3,
                title: "Fix broken links on the about page".to_string(),
                url: "https://github.com/example-org/notes-site/pull/3".to_string(),
                repo: Repo {
                    name: "notes-site".to_string(),
                    name_with_owner: "example-org/notes-site".to_string(),
                },
                author: "alice-example".to_string(),
                updated_at: "2026-12-01T12:00:00Z".to_string(),
            }
        );
        assert!(!pr.is_draft);
        assert_eq!(pr.review_decision.as_deref(), Some("REVIEW_REQUIRED"));
    }

    #[test]
    fn every_section_is_sorted_newest_update_first() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        assert_eq!(
            numbers(inbox.review_requests.iter().map(|r| &r.pr.item)),
            [51, 42, 7]
        );
        assert_eq!(numbers(&inbox.assigned_issues), [60, 12]);
    }

    #[test]
    fn a_team_only_request_is_not_direct_and_names_its_teams() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        let team_only = &inbox.review_requests[2];
        assert_eq!(team_only.pr.item.number, 7);
        assert!(!team_only.direct);
        assert_eq!(team_only.teams, ["methods-core", "data-science"]);
        assert!(team_only.pr.is_draft);
        assert_eq!(
            team_only.pr.review_decision.as_deref(),
            Some("CHANGES_REQUESTED")
        );
    }

    #[test]
    fn a_named_request_is_direct_even_when_a_team_is_also_requested() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        let both = &inbox.review_requests[1];
        assert_eq!(both.pr.item.number, 42);
        assert!(both.direct);
        assert_eq!(both.teams, ["data-science"]);

        let named = &inbox.review_requests[0];
        assert_eq!(named.pr.item.number, 51);
        assert!(named.direct);
        assert!(named.teams.is_empty());
    }

    #[test]
    fn a_named_request_matches_the_login_case_insensitively() {
        let node = pr_node(
            "2026-12-09T06:21:52Z",
            r#"{"requestedReviewer": {"__typename": "User", "login": "Alice-Example"}}"#,
        );
        let inbox = parse_response(&response_with(&node, [1, 0, 0]), "alice-example", org())
            .expect("parse");
        assert!(inbox.review_requests[0].direct);
    }

    #[test]
    fn other_reviewer_types_and_null_reviewers_are_ignored() {
        let node = pr_node(
            "2026-12-09T06:21:52Z",
            r#"{"requestedReviewer": {"__typename": "Mannequin"}},
               {"requestedReviewer": null},
               null"#,
        );
        let inbox = parse_response(&response_with(&node, [1, 0, 0]), "alice-example", org())
            .expect("parse");
        assert!(!inbox.review_requests[0].direct);
        assert!(inbox.review_requests[0].teams.is_empty());
    }

    #[test]
    fn a_deleted_author_becomes_ghost() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        assert_eq!(inbox.review_requests[2].pr.item.author, "ghost");
        assert_eq!(inbox.assigned_issues[0].author, "ghost");
    }

    #[test]
    fn null_and_empty_nodes_are_skipped() {
        let node = format!("null, {{}}, {}", pr_node("2026-12-09T06:21:52Z", ""));
        let inbox = parse_response(&response_with(&node, [3, 0, 0]), "alice-example", org())
            .expect("parse");
        assert_eq!(inbox.review_requests.len(), 1);
    }

    #[test]
    fn an_unparseable_timestamp_sorts_last() {
        let node = format!(
            "{}, {}",
            pr_node("not a time", ""),
            pr_node("2026-12-09T06:21:52Z", "")
        );
        let inbox = parse_response(&response_with(&node, [2, 0, 0]), "alice-example", org())
            .expect("parse");
        assert_eq!(
            inbox.review_requests[0].pr.item.updated_at,
            "2026-12-09T06:21:52Z"
        );
        assert_eq!(inbox.review_requests[1].pr.item.updated_at, "not a time");
    }

    // ---- truncation -----------------------------------------------------

    #[test]
    fn a_search_with_more_than_a_page_of_matches_truncates_the_inbox() {
        for counts in [[101, 0, 0], [0, 101, 0], [0, 0, 250]] {
            let inbox =
                parse_response(&response_with("", counts), "alice-example", org()).expect("parse");
            assert!(inbox.truncated, "{counts:?} should truncate");
        }
    }

    #[test]
    fn exactly_a_page_of_matches_is_not_truncated() {
        let inbox = parse_response(&response_with("", [100, 100, 100]), "alice-example", org())
            .expect("parse");
        assert!(!inbox.truncated);
    }

    // ---- errors ---------------------------------------------------------

    #[test]
    fn a_graphql_errors_array_is_an_error_carrying_githubs_messages() {
        let stdout = r#"{"errors": [
            {"path": ["query"], "extensions": {"code": "undefinedField"},
             "locations": [{"line": 1, "column": 53}],
             "message": "Field 'bogus' doesn't exist on type 'Issue'"},
            {"message": "Something else went wrong"}
        ]}"#;
        let err = parse_response(stdout, "alice-example", org()).expect_err("errors array");
        assert!(matches!(err, InboxError::Api(_)), "{err:?}");
        let message = err.to_string();
        assert!(
            message.contains("Field 'bogus' doesn't exist on type 'Issue'"),
            "{message}"
        );
        assert!(message.contains("Something else went wrong"), "{message}");
    }

    #[test]
    fn errors_alongside_partial_data_are_still_an_error() {
        let stdout = r#"{"data": {"reviews": null, "prs": null, "issues": null},
                         "errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded"}]}"#;
        let err = parse_response(stdout, "alice-example", org()).expect_err("errors array");
        assert!(err.to_string().contains("API rate limit exceeded"), "{err}");
    }

    #[test]
    fn an_error_without_a_message_is_still_reported() {
        let stdout = r#"{"errors": [{"type": "FORBIDDEN"}]}"#;
        let err = parse_response(stdout, "alice-example", org()).expect_err("errors array");
        assert!(matches!(err, InboxError::Api(_)), "{err:?}");
        assert!(err.to_string().contains("FORBIDDEN"), "{err}");
    }

    #[test]
    fn an_empty_errors_array_is_not_an_error() {
        let stdout = r#"{"data": {
            "reviews": {"issueCount": 0, "nodes": []},
            "prs": {"issueCount": 0, "nodes": []},
            "issues": {"issueCount": 0, "nodes": []}
        }, "errors": []}"#;
        let inbox = parse_response(stdout, "alice-example", org()).expect("parse");
        assert!(inbox.review_requests.is_empty());
    }

    #[test]
    fn a_response_without_data_is_an_error() {
        for stdout in ["{}", r#"{"data": null}"#] {
            let err = parse_response(stdout, "alice-example", org()).expect_err("no data");
            assert!(matches!(err, InboxError::NoData), "{stdout}: {err:?}");
        }
    }

    #[test]
    fn malformed_output_is_an_error_not_a_panic() {
        let fixture = fixture();
        let cut = &fixture[..fixture.len() / 2];
        for stdout in [
            "",
            "gh: something went sideways",
            "null",
            "[]",
            cut,
            r#"{"data": {"reviews": 5, "prs": 5, "issues": 5}}"#,
            r#"{"data": {"reviews": {"issueCount": 1, "nodes": [{"number": "one"}]},
                         "prs": {"issueCount": 0, "nodes": []},
                         "issues": {"issueCount": 0, "nodes": []}}}"#,
            r#"{"data": {"reviews": {"issueCount": -1, "nodes": []},
                         "prs": {"issueCount": 0, "nodes": []},
                         "issues": {"issueCount": 0, "nodes": []}}}"#,
            r#"{"errors": "nope"}"#,
        ] {
            let err = parse_response(stdout, "alice-example", org()).expect_err("malformed");
            assert!(
                matches!(err, InboxError::Malformed(_)),
                "{stdout:?} gave {err:?}"
            );
            assert!(
                err.to_string().contains("could not parse"),
                "{stdout:?} gave {err}"
            );
        }
    }
}
