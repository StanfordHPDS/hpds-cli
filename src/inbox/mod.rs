//! The core behind `hpds inbox`: open GitHub work waiting on the signed-in
//! user, gathered in a single GraphQL request.
//!
//! Three searches (pull requests requesting the user's review, pull
//! requests assigned to the user, and issues assigned to the user) travel
//! in one `gh api graphql` call, because several `gh search` calls in a
//! burst trip GitHub's secondary rate limit. A search of one organization
//! asks for the owner of that login in the same call, because a search
//! scoped to a login GitHub cannot resolve matches nothing without saying
//! why.
//! This module builds the search strings and the GraphQL document, parses
//! the response into an [`Inbox`], and renders it as text, markdown, or
//! JSON. It never spawns `gh` and never prints; the command layer does
//! both.

mod age;
pub mod render;

use serde::Deserialize;
use serde::de::{DeserializeOwned, Error as _, IgnoredAny};

/// How many results each search returns. A search reporting more matches
/// than this marks the inbox as truncated.
pub const PAGE_SIZE: u64 = 100;

/// The GraphQL document sent to `gh api graphql` for a search in `scope`.
/// It takes the three search strings from [`search_queries`] as the
/// `$reviews`, `$prs`, and `$issues` variables and returns one aliased
/// search per section. For [`Scope::Org`] it also takes the login as
/// `$org` and asks for the repository owner with that login, which comes
/// back as `null` in the same request when GitHub cannot resolve it. The
/// owner may be an organization or a user, as the `org:` search qualifier
/// matches both.
pub fn graphql_query(scope: &Scope) -> String {
    let (variables, owner) = match scope {
        Scope::Org(_) => (
            "$org: String!, ",
            "  repositoryOwner(login: $org) { login }\n",
        ),
        Scope::All => ("", ""),
    };
    format!(
        "query({variables}$reviews: String!, $prs: String!, $issues: String!) {{\n\
         {owner}{SEARCHES_AND_FRAGMENT}"
    )
}

/// The part of the GraphQL document every scope shares: the three aliased
/// searches, the brace closing the query, and the pull request fragment.
const SEARCHES_AND_FRAGMENT: &str = r#"  reviews: search(query: $reviews, type: ISSUE, first: 100) { issueCount nodes { ...pr } }
  prs: search(query: $prs, type: ISSUE, first: 100) { issueCount nodes { ...pr } }
  issues: search(query: $issues, type: ISSUE, first: 100) {
    issueCount
    nodes { ... on Issue { number title url updatedAt repository { name nameWithOwner } author { login } } }
  }
}
fragment pr on PullRequest {
  number title url updatedAt isDraft reviewDecision
  repository { name nameWithOwner }
  author { login }
  reviewRequests(first: 50) {
    nodes { requestedReviewer { __typename ... on User { login } ... on Team { slug } } }
  }
}
"#;

/// Where the searches look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Repositories owned by one GitHub organization, or by one user:
    /// the login names either kind of account.
    Org(String),
    /// Every repository on GitHub the user can see.
    All,
}

impl Scope {
    /// The name shown in report headers: the login searched, or `GitHub`.
    pub fn label(&self) -> &str {
        match self {
            Scope::Org(org) => org,
            Scope::All => "GitHub",
        }
    }
}

/// The three GitHub search strings, one per inbox section, and the scope
/// they search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQueries {
    /// Where the searches look.
    pub scope: Scope,
    /// Open pull requests requesting the user's review.
    pub reviews: String,
    /// Open pull requests assigned to the user.
    pub prs: String,
    /// Open issues assigned to the user.
    pub issues: String,
}

impl SearchQueries {
    /// The arguments to pass to `gh` for the single GraphQL request:
    /// `api graphql` with the document for the scope, the login when the
    /// scope is one organization, and each search string, all as raw
    /// (`-f`) fields.
    pub fn gh_args(&self) -> Vec<String> {
        let mut fields = vec![format!("query={}", graphql_query(&self.scope))];
        if let Scope::Org(org) = &self.scope {
            fields.push(format!("org={org}"));
        }
        fields.extend([
            format!("reviews={}", self.reviews),
            format!("prs={}", self.prs),
            format!("issues={}", self.issues),
        ]);

        let mut args = vec!["api".to_string(), "graphql".to_string()];
        for field in fields {
            args.push("-f".to_string());
            args.push(field);
        }
        args
    }
}

/// Build the three search strings for `login` in `scope`. Archived
/// repositories are excluded.
pub fn search_queries(login: &str, scope: &Scope) -> SearchQueries {
    let prefix = match scope {
        Scope::Org(org) => format!("org:{org} "),
        Scope::All => String::new(),
    };
    let search = |kind: &str, qualifier: &str| {
        format!("{prefix}is:{kind} is:open archived:false {qualifier}:{login}")
    };
    SearchQueries {
        scope: scope.clone(),
        reviews: search("pr", "review-requested"),
        prs: search("pr", "assignee"),
        issues: search("issue", "assignee"),
    }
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
    /// Why the sections may be incomplete: GitHub's messages for errors
    /// that came back alongside usable data, such as an organization that
    /// hides its results behind SAML single sign-on. The sections still
    /// list what GitHub did return. The command layer adds what only `gh`
    /// said about the same response (see [`gh_stderr_extras`]). No entry
    /// carries a control character.
    pub warnings: Vec<String>,
}

/// Why a `gh api graphql` response could not become an [`Inbox`].
#[derive(Debug, thiserror::Error)]
pub enum InboxError {
    /// The output is not JSON, or not the shape the query asks for.
    #[error("could not parse the GitHub GraphQL response")]
    Malformed(#[source] serde_json::Error),
    /// GitHub answered with GraphQL errors and no search results. The
    /// messages carry no control characters.
    #[error("GitHub returned an error: {}", .0.join("; "))]
    Api(Vec<String>),
    /// GitHub did not return the owner the searches are scoped to. It
    /// reports no error for a login that belongs to no organization or
    /// user, so the `null` owner is the only sign, and `messages` is
    /// empty; errors beside a `null` owner mean GitHub withheld it. The
    /// searches match nothing either way, so their empty results say
    /// nothing about the user's work. Neither the login nor GitHub's
    /// messages carry control characters.
    #[error("{}", owner_not_found(.org, .messages))]
    OrgNotFound {
        /// The login the searches were scoped to.
        org: String,
        /// GitHub's messages for the errors in the response, if any.
        messages: Vec<String>,
    },
    /// The response carries neither search results nor errors.
    #[error("the GitHub GraphQL response has no data")]
    NoData,
}

impl InboxError {
    /// GitHub's messages for the errors in the response, when the failure
    /// carries any.
    pub fn messages(&self) -> &[String] {
        match self {
            InboxError::Api(messages) | InboxError::OrgNotFound { messages, .. } => messages,
            InboxError::Malformed(_) | InboxError::NoData => &[],
        }
    }
}

/// The message for [`InboxError::OrgNotFound`]: no account has the login
/// when GitHub gave no reason, and GitHub's reasons when it gave some.
fn owner_not_found(org: &str, messages: &[String]) -> String {
    if messages.is_empty() {
        format!("GitHub has no user or organization `{org}`")
    } else {
        format!(
            "GitHub did not return the user or organization `{org}`: {}",
            messages.join("; ")
        )
    }
}

/// Parse the stdout of `gh api graphql` (run with [`graphql_query`] and
/// the strings from [`search_queries`]) into an [`Inbox`] for `login` in
/// `scope`.
///
/// GitHub can answer with errors alongside data, for example when an
/// organization's SAML single sign-on hides some results: each hidden
/// result is a `null` node with an error of its own. While at least one
/// search came back, the inbox holds what did, and GitHub's messages
/// become its [`Inbox::warnings`]. With no search results at all, errors
/// make this an [`InboxError::Api`].
///
/// A response must name every field the document asks for. A field that
/// is missing from a response without errors makes it
/// [`InboxError::Malformed`]. In [`Scope::Org`], a repository owner that
/// came back as `null` makes it [`InboxError::OrgNotFound`], whatever the
/// searches returned.
pub fn parse_response(stdout: &str, login: &str, scope: Scope) -> Result<Inbox, InboxError> {
    // Read an object first: serde would also accept a JSON array as the
    // fields of `RawResponse` in order.
    let object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(stdout).map_err(InboxError::Malformed)?;
    let response: RawResponse =
        serde_json::from_value(serde_json::Value::Object(object)).map_err(InboxError::Malformed)?;
    let errors = error_messages(response.errors.as_deref().unwrap_or_default());
    let no_results = |errors: Vec<String>| {
        if errors.is_empty() {
            InboxError::NoData
        } else {
            InboxError::Api(errors)
        }
    };
    let mut data: serde_json::Map<String, serde_json::Value> = match response.data {
        None | Some(serde_json::Value::Null) => return Err(no_results(errors)),
        Some(data) => serde_json::from_value(data).map_err(InboxError::Malformed)?,
    };

    let has_errors = !errors.is_empty();
    let reviews: Option<RawSearch> = field(&mut data, "reviews", has_errors)?;
    let prs: Option<RawSearch> = field(&mut data, "prs", has_errors)?;
    let issues: Option<RawSearch> = field(&mut data, "issues", has_errors)?;
    if reviews.is_none() && prs.is_none() && issues.is_none() {
        return Err(no_results(errors));
    }
    if let Scope::Org(org) = &scope {
        let owner: Option<IgnoredAny> = field(&mut data, "repositoryOwner", has_errors)?;
        if owner.is_none() {
            return Err(InboxError::OrgNotFound {
                org: printable(org),
                messages: errors,
            });
        }
    }

    let [reviews, prs, issues] = [reviews, prs, issues].map(Option::unwrap_or_default);
    let truncated = [&reviews, &prs, &issues]
        .iter()
        .any(|search| search.issue_count > PAGE_SIZE);

    let mut review_requests = nodes::<RawPr>(reviews.nodes)?
        .into_iter()
        .map(|raw| review_request(raw, login))
        .collect::<Vec<_>>();
    let mut assigned_prs = nodes::<RawPr>(prs.nodes)?
        .into_iter()
        .map(pull_request)
        .collect::<Vec<_>>();
    let mut assigned_issues = nodes::<RawIssue>(issues.nodes)?
        .into_iter()
        .map(RawIssue::into_item)
        .collect::<Vec<_>>();

    sort_newest_first(&mut review_requests, |request| &request.pr.item);
    sort_newest_first(&mut assigned_prs, |pr| &pr.item);
    sort_newest_first(&mut assigned_issues, |item| item);

    Ok(Inbox {
        user: login.to_string(),
        scope,
        truncated,
        review_requests,
        assigned_prs,
        assigned_issues,
        warnings: errors,
    })
}

/// `text` with every control character replaced by U+FFFD, so text from
/// GitHub cannot carry escape sequences, carriage returns, or line breaks
/// into the output.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect()
}

/// What `gh` printed on stderr about a response that `known` does not
/// already say: each line made [`printable`], without the `gh: ` prefix
/// gh puts before its own messages, and kept once. gh repeats GitHub's
/// GraphQL messages there, which `known` (the messages read from the
/// response) filters out, and adds lines of its own, such as the URL that
/// authorizes a token for an organization's single sign-on.
pub fn gh_stderr_extras(stderr: &str, known: &[String]) -> Vec<String> {
    let mut extras: Vec<String> = Vec::new();
    for line in stderr.lines() {
        let line = line.trim();
        let line = printable(line.strip_prefix("gh:").unwrap_or(line).trim());
        if !(line.is_empty() || known.contains(&line) || extras.contains(&line)) {
            extras.push(line);
        }
    }
    extras
}

/// The login GitHub shows for an account that no longer exists.
const GHOST: &str = "ghost";

/// GitHub's message for each GraphQL error, or the whole error object
/// when it carries none, made [`printable`]. A message repeated across
/// errors (one per hidden result, say) is kept once.
fn error_messages(errors: &[serde_json::Value]) -> Vec<String> {
    let mut messages: Vec<String> = Vec::new();
    for error in errors {
        let message = printable(
            &error
                .get("message")
                .and_then(serde_json::Value::as_str)
                .map_or_else(|| error.to_string(), str::to_string),
        );
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    messages
}

/// Take the field `key` out of the response's `data` object, where `null`
/// is `None`.
///
/// GitHub's schema makes `search` non-null, so a search that fails takes
/// the whole of `data` with it and never arrives as a `null` of its own;
/// a `null` is accepted all the same, so that a change on GitHub's side
/// empties a section instead of failing the command. A missing key is
/// accepted the same way while the response carries errors
/// (`has_errors`), which then explain it; without errors it means the
/// response is not an answer to the document, which is an error.
fn field<T: DeserializeOwned>(
    data: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    has_errors: bool,
) -> Result<Option<T>, InboxError> {
    match data.remove(key) {
        None if !has_errors => Err(InboxError::Malformed(serde_json::Error::custom(format!(
            "missing field `{key}`"
        )))),
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value)
            .map(Some)
            .map_err(InboxError::Malformed),
    }
}

/// The search result nodes of type `T`, where `null` or a missing list is
/// empty. GitHub returns `null` for a node it cannot show and `{}` for a
/// node of a type the query does not select fields on; both are skipped.
/// Any other node must have the shape `T`.
fn nodes<T: DeserializeOwned>(raw: Option<Vec<serde_json::Value>>) -> Result<Vec<T>, InboxError> {
    raw.unwrap_or_default()
        .into_iter()
        .filter(|node| !(node.is_null() || node.as_object().is_some_and(|o| o.is_empty())))
        .map(|node| serde_json::from_value(node).map_err(InboxError::Malformed))
        .collect()
}

/// Sort entries by update time, newest first. Entries whose timestamp does
/// not parse go last, in their original order.
fn sort_newest_first<T>(entries: &mut [T], item: impl Fn(&T) -> &Item) {
    entries
        .sort_by_cached_key(|entry| std::cmp::Reverse(age::parse_rfc3339(&item(entry).updated_at)));
}

fn review_request(raw: RawPr, login: &str) -> ReviewRequest {
    let mut direct = false;
    let mut teams = Vec::new();
    let reviewers = raw
        .review_requests
        .iter()
        .flat_map(|requests| requests.nodes.iter().flatten().flatten())
        .filter_map(|request| request.requested_reviewer.as_ref());
    for reviewer in reviewers {
        match reviewer {
            RawReviewer::User { login: reviewer } => {
                direct |= reviewer.eq_ignore_ascii_case(login);
            }
            RawReviewer::Team { slug } => teams.push(slug.clone()),
            RawReviewer::Other => {}
        }
    }
    ReviewRequest {
        pr: pull_request(raw),
        direct,
        teams,
    }
}

fn pull_request(raw: RawPr) -> PullRequest {
    PullRequest {
        item: Item {
            number: raw.number,
            title: raw.title,
            url: raw.url,
            repo: raw.repository.into_repo(),
            author: author_login(raw.author),
            updated_at: raw.updated_at,
        },
        is_draft: raw.is_draft,
        review_decision: raw.review_decision,
    }
}

fn author_login(author: Option<RawAuthor>) -> String {
    author.map_or_else(|| GHOST.to_string(), |author| author.login)
}

// ---- the response as GitHub sends it ----------------------------------

#[derive(Deserialize)]
struct RawResponse {
    #[serde(default)]
    data: Option<serde_json::Value>,
    #[serde(default)]
    errors: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize, Default)]
struct RawSearch {
    #[serde(rename = "issueCount")]
    issue_count: u64,
    #[serde(default)]
    nodes: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPr {
    number: u64,
    title: String,
    url: String,
    updated_at: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: Option<String>,
    repository: RawRepo,
    #[serde(default)]
    author: Option<RawAuthor>,
    #[serde(default)]
    review_requests: Option<RawReviewRequests>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    number: u64,
    title: String,
    url: String,
    updated_at: String,
    repository: RawRepo,
    #[serde(default)]
    author: Option<RawAuthor>,
}

impl RawIssue {
    fn into_item(self) -> Item {
        Item {
            number: self.number,
            title: self.title,
            url: self.url,
            repo: self.repository.into_repo(),
            author: author_login(self.author),
            updated_at: self.updated_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRepo {
    name: String,
    name_with_owner: String,
}

impl RawRepo {
    fn into_repo(self) -> Repo {
        Repo {
            name: self.name,
            name_with_owner: self.name_with_owner,
        }
    }
}

#[derive(Deserialize)]
struct RawAuthor {
    login: String,
}

#[derive(Deserialize)]
struct RawReviewRequests {
    #[serde(default)]
    nodes: Option<Vec<Option<RawReviewRequest>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReviewRequest {
    #[serde(default)]
    requested_reviewer: Option<RawReviewer>,
}

/// A requested reviewer, told apart by its GraphQL `__typename`. Bots,
/// mannequins, and any future reviewer type are ignored.
#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum RawReviewer {
    User {
        login: String,
    },
    Team {
        slug: String,
    },
    #[serde(other)]
    Other,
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
                "repositoryOwner": {{"login": "example-org"}},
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
        let queries = search_queries("alice-example", &Scope::All);
        assert_eq!(queries.scope, Scope::All);
        let args = queries.gh_args();
        assert_eq!(
            args,
            [
                "api".to_string(),
                "graphql".to_string(),
                "-f".to_string(),
                format!("query={}", graphql_query(&Scope::All)),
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
    fn gh_args_for_an_org_send_its_login_and_the_org_document() {
        let queries = search_queries("alice-example", &org());
        assert_eq!(queries.scope, org());
        let args = queries.gh_args();
        assert_eq!(
            args,
            [
                "api".to_string(),
                "graphql".to_string(),
                "-f".to_string(),
                format!("query={}", graphql_query(&org())),
                "-f".to_string(),
                "org=example-org".to_string(),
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
        for document in [graphql_query(&org()), graphql_query(&Scope::All)] {
            for needle in [
                "$reviews: String!",
                "$prs: String!",
                "$issues: String!",
                "reviews: search(query: $reviews, type: ISSUE, first: 100)",
                "prs: search(query: $prs, type: ISSUE, first: 100)",
                "issues: search(query: $issues, type: ISSUE, first: 100)",
            ] {
                assert!(document.contains(needle), "missing {needle:?}");
            }
            assert_eq!(document.matches("issueCount").count(), 3);
            assert!(document.contains(&format!("first: {PAGE_SIZE}")));
        }
    }

    #[test]
    fn the_org_document_asks_for_the_owner_in_the_same_query() {
        let document = graphql_query(&org());
        assert!(
            document.starts_with(
                "query($org: String!, $reviews: String!, $prs: String!, $issues: String!) {\n  \
                 repositoryOwner(login: $org) { login }\n  \
                 reviews: search("
            ),
            "{document}"
        );
        // One operation: the owner rides in the request that carries the
        // searches.
        assert_eq!(document.matches("query(").count(), 1, "{document}");
        // `organization(login:)` resolves no user account, which the
        // `org:` search qualifier does match.
        assert!(!document.contains("organization("), "{document}");
    }

    #[test]
    fn the_all_document_names_no_owner() {
        // GraphQL rejects a declared variable that the document never
        // uses, so `$org` must go when the owner field does.
        let document = graphql_query(&Scope::All);
        assert!(
            document.starts_with(
                "query($reviews: String!, $prs: String!, $issues: String!) {\n  \
                 reviews: search("
            ),
            "{document}"
        );
        assert!(!document.contains("repositoryOwner"), "{document}");
        assert!(!document.contains("$org"), "{document}");
    }

    #[test]
    fn graphql_document_selects_every_field_the_parser_reads() {
        let document = graphql_query(&org());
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
            assert!(document.contains(needle), "missing {needle:?}");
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
    fn an_unparsable_timestamp_sorts_last() {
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
    fn errors_with_every_search_null_are_an_error() {
        let stdout = r#"{"data": {"reviews": null, "prs": null, "issues": null},
                         "errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded"}]}"#;
        let err = parse_response(stdout, "alice-example", org()).expect_err("errors array");
        assert!(matches!(err, InboxError::Api(_)), "{err:?}");
        assert!(err.to_string().contains("API rate limit exceeded"), "{err}");
    }

    #[test]
    fn a_null_search_beside_errors_leaves_its_section_empty() {
        // GitHub's schema does not allow a search to be `null` beside
        // data; the parser accepts one all the same.
        let node = pr_node("2026-12-09T06:21:52Z", "");
        let stdout = format!(
            r#"{{"data": {{
                "reviews": {{"issueCount": 1, "nodes": [{node}]}},
                "prs": null,
                "issues": {{"issueCount": 0, "nodes": []}}
            }},
            "errors": [
                {{"type": "FORBIDDEN", "path": ["prs"],
                  "message": "Resource protected by organization SAML enforcement."}},
                {{"type": "FORBIDDEN"}}
            ]}}"#
        );
        let inbox = parse_response(&stdout, "alice-example", Scope::All).expect("usable data");
        assert_eq!(inbox.review_requests.len(), 1);
        assert!(inbox.assigned_prs.is_empty());
        assert!(inbox.assigned_issues.is_empty());
        assert_eq!(inbox.warnings.len(), 2, "{:?}", inbox.warnings);
        assert_eq!(
            inbox.warnings[0],
            "Resource protected by organization SAML enforcement."
        );
        assert!(
            inbox.warnings[1].contains("FORBIDDEN"),
            "{:?}",
            inbox.warnings
        );
    }

    #[test]
    fn errors_for_hidden_nodes_become_warnings() {
        let stdout = r#"{"data": {
            "reviews": {"issueCount": 1, "nodes": [null]},
            "prs": {"issueCount": 0, "nodes": []},
            "issues": {"issueCount": 0, "nodes": []}
        }, "errors": [{"path": ["reviews", "nodes", 0], "message": "Could not resolve a node"}]}"#;
        let inbox = parse_response(stdout, "alice-example", Scope::All).expect("usable data");
        assert!(inbox.review_requests.is_empty());
        assert_eq!(inbox.warnings, ["Could not resolve a node"]);
    }

    #[test]
    fn a_successful_response_has_no_warnings() {
        let inbox = parse_response(&fixture(), "alice-example", org()).expect("parse fixture");
        assert!(inbox.warnings.is_empty(), "{:?}", inbox.warnings);
    }

    #[test]
    fn every_search_null_without_errors_is_no_data() {
        let stdout = r#"{"data": {"reviews": null, "prs": null, "issues": null}}"#;
        let err = parse_response(stdout, "alice-example", org()).expect_err("no data");
        assert!(matches!(err, InboxError::NoData), "{err:?}");
    }

    #[test]
    fn null_or_missing_nodes_are_an_empty_list() {
        let node = r#"{"number": 1, "title": "A change", "url": "https://github.com/example-org/demo/pull/1",
            "updatedAt": "2026-12-09T06:21:52Z", "isDraft": false, "reviewDecision": null,
            "repository": {"name": "demo", "nameWithOwner": "example-org/demo"},
            "author": {"login": "bob-example"},
            "reviewRequests": {"nodes": null}}"#;
        let stdout = format!(
            r#"{{"data": {{
                "repositoryOwner": {{"login": "example-org"}},
                "reviews": {{"issueCount": 1, "nodes": [{node}]}},
                "prs": {{"issueCount": 0, "nodes": null}},
                "issues": {{"issueCount": 0}}
            }}}}"#
        );
        let inbox = parse_response(&stdout, "alice-example", org()).expect("parse");
        assert_eq!(inbox.review_requests.len(), 1);
        assert!(!inbox.review_requests[0].direct);
        assert!(inbox.review_requests[0].teams.is_empty());
        assert!(inbox.assigned_prs.is_empty());
        assert!(inbox.assigned_issues.is_empty());
        assert!(inbox.warnings.is_empty());
    }

    #[test]
    fn github_error_messages_carry_no_control_characters() {
        let failing = r#"{"errors": [{"message": "bad\u001b[2J news\r\nmore"}]}"#;
        let err = parse_response(failing, "alice-example", org()).expect_err("errors array");
        let message = err.to_string();
        assert!(!message.chars().any(char::is_control), "{message:?}");
        assert!(message.contains("bad"), "{message}");

        let partial = r#"{"data": {
            "repositoryOwner": {"login": "example-org"},
            "reviews": {"issueCount": 0, "nodes": []},
            "prs": null,
            "issues": {"issueCount": 0, "nodes": []}
        }, "errors": [{"message": "denied\u001b]8;;https://evil.example\u0007"},
                      {"type": "FORBIDDEN\u001b[31m"}]}"#;
        let inbox = parse_response(partial, "alice-example", org()).expect("usable data");
        assert_eq!(inbox.warnings.len(), 2);
        for warning in &inbox.warnings {
            assert!(!warning.chars().any(char::is_control), "{warning:?}");
        }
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
            "repositoryOwner": {"login": "example-org"},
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
    fn a_missing_search_without_errors_is_malformed() {
        let search = r#"{"issueCount": 0, "nodes": []}"#;
        for present in [["prs", "issues"], ["reviews", "issues"], ["reviews", "prs"]] {
            let stdout = format!(
                r#"{{"data": {{"{}": {search}, "{}": {search}}}}}"#,
                present[0], present[1]
            );
            let err = parse_response(&stdout, "alice-example", Scope::All).expect_err("missing");
            assert!(
                matches!(err, InboxError::Malformed(_)),
                "{stdout} gave {err:?}"
            );
        }
        let err = parse_response(r#"{"data": {}}"#, "alice-example", Scope::All)
            .expect_err("no searches");
        assert!(matches!(err, InboxError::Malformed(_)), "{err:?}");
    }

    #[test]
    fn a_missing_search_beside_errors_is_tolerated_like_a_null_one() {
        let stdout = r#"{"data": {
            "reviews": {"issueCount": 0, "nodes": []},
            "issues": {"issueCount": 0, "nodes": []}
        }, "errors": [{"message": "Something went wrong"}]}"#;
        let inbox = parse_response(stdout, "alice-example", Scope::All).expect("usable data");
        assert!(inbox.assigned_prs.is_empty());
        assert_eq!(inbox.warnings, ["Something went wrong"]);
    }

    // ---- the owner of the repositories searched ---------------------------

    fn unknown_org_fixture() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/tool-output/gh/inbox-graphql-unknown-org.json"),
        )
        .expect("read recorded gh api graphql output")
    }

    /// A response with three empty searches and the given `repositoryOwner`
    /// member (`""` leaves the key out) and `errors` array.
    fn owner_response(owner: &str, errors: &str) -> String {
        format!(
            r#"{{"data": {{{owner}
                "reviews": {{"issueCount": 0, "nodes": []}},
                "prs": {{"issueCount": 0, "nodes": []}},
                "issues": {{"issueCount": 0, "nodes": []}}
            }}, "errors": {errors}}}"#
        )
    }

    #[test]
    fn an_unresolved_owner_is_an_error_not_an_empty_inbox() {
        // GitHub reports no error for a login it cannot resolve: the
        // `null` owner is the only sign.
        let scope = Scope::Org("no-such-org-example".to_string());
        let err = parse_response(&unknown_org_fixture(), "alice-example", scope)
            .expect_err("unknown owner");
        let InboxError::OrgNotFound { org, messages } = &err else {
            panic!("expected OrgNotFound, got {err:?}");
        };
        assert_eq!(org, "no-such-org-example");
        assert!(messages.is_empty(), "{messages:?}");
        assert!(err.messages().is_empty());
        assert_eq!(
            err.to_string(),
            "GitHub has no user or organization `no-such-org-example`"
        );
    }

    #[test]
    fn a_null_owner_beside_errors_reports_githubs_messages() {
        let stdout = owner_response(
            r#""repositoryOwner": null,"#,
            r#"[{"path": ["repositoryOwner"], "message": "Resource protected by SAML."}]"#,
        );
        let err = parse_response(&stdout, "alice-example", org()).expect_err("null owner");
        assert!(matches!(err, InboxError::OrgNotFound { .. }), "{err:?}");
        assert_eq!(err.messages(), ["Resource protected by SAML."]);
        assert_eq!(
            err.to_string(),
            "GitHub did not return the user or organization `example-org`: \
             Resource protected by SAML."
        );
    }

    #[test]
    fn a_user_account_as_the_owner_parses_normally() {
        // `repositoryOwner` resolves users as well as organizations, so a
        // user's login in `--org` searches that user's repositories.
        for owner in [
            r#""repositoryOwner": {"login": "alice-example"},"#,
            r#""repositoryOwner": {"login": "alice-example", "__typename": "User"},"#,
        ] {
            let scope = Scope::Org("alice-example".to_string());
            let inbox = parse_response(&owner_response(owner, "[]"), "alice-example", scope)
                .expect("a user owns repositories too");
            assert_eq!(inbox.scope, Scope::Org("alice-example".to_string()));
            assert!(inbox.warnings.is_empty());
        }
    }

    #[test]
    fn a_missing_owner_without_errors_is_malformed() {
        let err = parse_response(&owner_response("", "[]"), "alice-example", org())
            .expect_err("no owner");
        assert!(matches!(err, InboxError::Malformed(_)), "{err:?}");
    }

    #[test]
    fn all_of_github_needs_no_owner_in_the_response() {
        let inbox =
            parse_response(&owner_response("", "[]"), "alice-example", Scope::All).expect("parse");
        assert!(inbox.warnings.is_empty());
    }

    #[test]
    fn the_owner_in_an_error_carries_no_control_characters() {
        let scope = Scope::Org("no-such\u{1b}[2J-org".to_string());
        let err = parse_response(&unknown_org_fixture(), "alice-example", scope)
            .expect_err("unknown owner");
        let message = err.to_string();
        assert!(!message.chars().any(char::is_control), "{message:?}");
    }

    // ---- what gh adds on stderr -------------------------------------------

    #[test]
    fn gh_stderr_extras_drop_what_github_already_said() {
        let known = ["Resource protected by organization SAML enforcement.".to_string()];
        let stderr = "gh: Resource protected by organization SAML enforcement.\n\
                      Resource protected by organization SAML enforcement.\n\
                      Authorize in your web browser:  https://sso.example/authorize\n";
        assert_eq!(
            gh_stderr_extras(stderr, &known),
            ["Authorize in your web browser:  https://sso.example/authorize"]
        );
    }

    #[test]
    fn gh_stderr_extras_keep_each_line_once_without_ghs_prefix() {
        let stderr = "gh: first\r\n\n  gh: second  \nfirst\ngh:\nsecond\n";
        assert_eq!(gh_stderr_extras(stderr, &[]), ["first", "second"]);
        assert!(gh_stderr_extras("", &[]).is_empty());
        assert!(gh_stderr_extras(" \n\n", &[]).is_empty());
    }

    #[test]
    fn gh_stderr_extras_carry_no_control_characters() {
        let extras = gh_stderr_extras("gh: bad\u{1b}[2J\u{7} news", &[]);
        assert_eq!(extras.len(), 1);
        assert!(!extras[0].chars().any(char::is_control), "{extras:?}");
        assert!(extras[0].starts_with("bad"), "{extras:?}");
    }

    #[test]
    fn only_errors_from_github_carry_messages() {
        assert_eq!(InboxError::Api(vec!["a".to_string()]).messages(), ["a"]);
        assert!(InboxError::NoData.messages().is_empty());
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
            r#"{"data": {"repositoryOwner": {"login": "example-org"},
                         "reviews": {"issueCount": 1, "nodes": [{"number": "one"}]},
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
