//! The `gcloud` seam: which executable to run, captured commands through a
//! [`CommandRunner`], interactive pass-through commands, the credential
//! preflight every GCP command runs first, and the project and instance
//! listings.

use std::ffi::OsString;

use crate::install::{CommandOutput, CommandRunner};
use crate::ui::HintExt;

use super::listing::{Project, RemoteInstance};

/// Where to get the Google Cloud CLI.
pub(crate) const INSTALL_URL: &str = "https://cloud.google.com/sdk/docs/install";

/// The hint for every credential failure.
const LOGIN_HINT: &str = "run `gcloud auth login`, then retry";

/// The `gcloud` executable every GCP interaction runs: the `HPDS_GCLOUD`
/// override when set (an internal escape hatch the test suite points at
/// fake gcloud scripts), else `gcloud` resolved from PATH, which finds
/// `gcloud.cmd` on Windows.
pub(crate) fn gcloud_program() -> OsString {
    gcloud_program_from(std::env::var_os("HPDS_GCLOUD"))
}

/// Pure core of [`gcloud_program`], factored out so tests never mutate
/// process-global environment variables.
fn gcloud_program_from(override_path: Option<OsString>) -> OsString {
    todo!()
}

/// A `gcloud` executable and the runner its captured commands go through.
pub(crate) struct Gcloud<'a> {
    program: String,
    runner: &'a dyn CommandRunner,
}

/// What the credential probe found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GcloudState {
    /// No `gcloud` executable could be started.
    NotInstalled,
    /// gcloud runs but has no active account.
    NoAccount,
    /// The active account's credentials do not work (for example an
    /// expired login).
    InvalidCredentials {
        /// The active account.
        account: String,
    },
    /// The active account can get an access token.
    Ready {
        /// The active account.
        account: String,
    },
}

impl GcloudState {
    /// A one-line description of what is wrong; `None` when ready.
    pub(crate) fn problem(&self) -> Option<String> {
        todo!()
    }
}

/// What the preflight does next for a probed state.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PreflightStep {
    /// Credentials work: carry on.
    Proceed,
    /// Offer to run `gcloud auth login`, then check again.
    OfferLogin,
    /// Stop with an error that says what to do.
    Fail,
}

/// Pure preflight decision: a missing gcloud always fails, broken
/// credentials offer a login when the session can prompt.
pub(crate) fn preflight_step(state: &GcloudState, can_prompt: bool) -> PreflightStep {
    todo!()
}

impl<'a> Gcloud<'a> {
    /// `program` run through `runner`.
    pub(crate) fn new(program: impl Into<String>, runner: &'a dyn CommandRunner) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    /// The gcloud named by [`gcloud_program`], run through `runner`.
    pub(crate) fn from_env(runner: &'a dyn CommandRunner) -> Self {
        Self::new(gcloud_program().to_string_lossy().into_owned(), runner)
    }

    /// Run gcloud with `args`, capturing its output.
    pub(crate) fn run(&self, args: &[&str]) -> anyhow::Result<CommandOutput> {
        self.runner.run(&self.program, args)
    }

    /// Run gcloud with `args` attached to the terminal (inherited stdin,
    /// stdout, and stderr), for commands the user interacts with. Returns
    /// whether it exited successfully.
    pub(crate) fn run_interactive(&self, args: &[&str]) -> anyhow::Result<bool> {
        todo!()
    }

    /// Probe gcloud's credentials: an active account must exist and be able
    /// to get an access token.
    pub(crate) fn credentials(&self) -> anyhow::Result<GcloudState> {
        todo!()
    }

    /// Every project the active account can see.
    pub(crate) fn projects(&self) -> anyhow::Result<Vec<Project>> {
        todo!()
    }

    /// Every VM instance in `project`, across all zones.
    pub(crate) fn instances(&self, project: &str) -> anyhow::Result<Vec<RemoteInstance>> {
        todo!()
    }
}

/// Make sure gcloud is installed and logged in, returning the active
/// account. When credentials are missing or broken and the session can
/// prompt, `ask_login` is asked (with the probed state) whether to log in;
/// on yes, `login` runs and the credentials are checked again.
pub(crate) fn ensure_ready(
    gcloud: &Gcloud<'_>,
    can_prompt: bool,
    ask_login: impl FnOnce(&GcloudState) -> anyhow::Result<bool>,
    login: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    todo!()
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;
    use crate::ui::render_error;

    const ACCOUNT: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/auth-list-active.txt");
    const NO_CREDENTIALS: &str = include_str!(
        "../../tests/fixtures/tool-output/gcloud/auth-print-access-token-no-credentials.stderr"
    );
    const EXPIRED: &str = include_str!(
        "../../tests/fixtures/tool-output/gcloud/auth-print-access-token-expired.stderr"
    );
    const PROJECTS: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/projects-list.json");
    const INSTANCES: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-list.json");
    const COMPUTE_DISABLED: &str = include_str!(
        "../../tests/fixtures/tool-output/gcloud/instances-list-compute-disabled.stderr"
    );

    const AUTH_LIST: &str = "gcloud auth list --filter=status:ACTIVE --format=value(account)";
    const TOKEN: &str = "gcloud auth print-access-token";

    /// One scripted answer to a command line.
    #[derive(Clone)]
    enum Answer {
        Output(CommandOutput),
        NotFound,
    }

    fn ok(stdout: &str) -> Answer {
        Answer::Output(CommandOutput {
            success: true,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    fn failed(stderr: &str) -> Answer {
        Answer::Output(CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: stderr.into(),
        })
    }

    /// A runner answering each command line from a queue; the last answer
    /// repeats once the queue is down to one.
    #[derive(Default)]
    struct ScriptedRunner {
        answers: Mutex<HashMap<String, VecDeque<Answer>>>,
        calls: Mutex<Vec<String>>,
    }

    impl ScriptedRunner {
        fn answer(self, line: &str, answers: Vec<Answer>) -> Self {
            self.answers
                .lock()
                .unwrap()
                .insert(line.to_string(), answers.into());
            self
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for ScriptedRunner {
        fn which(&self, _program: &str) -> Option<PathBuf> {
            None
        }

        fn run(&self, program: &str, args: &[&str]) -> anyhow::Result<CommandOutput> {
            let line = format!("{program} {}", args.join(" "));
            self.calls.lock().unwrap().push(line.clone());
            let mut answers = self.answers.lock().unwrap();
            let queue = answers
                .get_mut(&line)
                .ok_or_else(|| anyhow::anyhow!("no scripted answer for `{line}`"))?;
            let answer = if queue.len() > 1 {
                queue.pop_front()
            } else {
                queue.front().cloned()
            };
            match answer {
                Some(Answer::Output(output)) => Ok(output),
                Some(Answer::NotFound) => Err(anyhow::Error::new(std::io::Error::from(
                    std::io::ErrorKind::NotFound,
                ))
                .context(format!("could not run `{program}`"))),
                None => Err(anyhow::anyhow!("empty script for `{line}`")),
            }
        }
    }

    fn gcloud(runner: &ScriptedRunner) -> Gcloud<'_> {
        Gcloud::new("gcloud", runner)
    }

    fn account() -> String {
        ACCOUNT.trim().to_string()
    }

    #[test]
    fn gcloud_program_defaults_to_path_lookup() {
        assert_eq!(gcloud_program_from(None), OsString::from("gcloud"));
    }

    #[test]
    fn gcloud_program_override_replaces_the_path_lookup() {
        assert_eq!(
            gcloud_program_from(Some("/fixtures/fake-gcloud".into())),
            OsString::from("/fixtures/fake-gcloud")
        );
    }

    #[test]
    fn empty_gcloud_program_override_is_ignored() {
        assert_eq!(
            gcloud_program_from(Some(OsString::new())),
            OsString::from("gcloud")
        );
    }

    #[test]
    fn working_credentials_are_ready() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![ok("fake-token\n")]);
        assert_eq!(
            gcloud(&runner).credentials().unwrap(),
            GcloudState::Ready { account: account() }
        );
    }

    #[test]
    fn no_active_account_is_reported_without_asking_for_a_token() {
        let runner = ScriptedRunner::default().answer(AUTH_LIST, vec![ok("\n")]);
        assert_eq!(
            gcloud(&runner).credentials().unwrap(),
            GcloudState::NoAccount
        );
        assert_eq!(runner.calls(), [AUTH_LIST]);
    }

    #[test]
    fn a_failing_token_means_invalid_credentials() {
        for stderr in [NO_CREDENTIALS, EXPIRED] {
            let runner = ScriptedRunner::default()
                .answer(AUTH_LIST, vec![ok(ACCOUNT)])
                .answer(TOKEN, vec![failed(stderr)]);
            assert_eq!(
                gcloud(&runner).credentials().unwrap(),
                GcloudState::InvalidCredentials { account: account() }
            );
        }
    }

    #[test]
    fn a_gcloud_that_cannot_start_is_not_installed() {
        let runner = ScriptedRunner::default().answer(AUTH_LIST, vec![Answer::NotFound]);
        assert_eq!(
            gcloud(&runner).credentials().unwrap(),
            GcloudState::NotInstalled
        );
    }

    #[test]
    fn a_failing_auth_list_is_an_error() {
        let runner = ScriptedRunner::default().answer(AUTH_LIST, vec![failed("ERROR: boom")]);
        let err = gcloud(&runner).credentials().unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("boom"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn preflight_decisions() {
        let ready = GcloudState::Ready { account: account() };
        let invalid = GcloudState::InvalidCredentials { account: account() };
        for can_prompt in [true, false] {
            assert_eq!(preflight_step(&ready, can_prompt), PreflightStep::Proceed);
            assert_eq!(
                preflight_step(&GcloudState::NotInstalled, can_prompt),
                PreflightStep::Fail
            );
        }
        assert_eq!(
            preflight_step(&GcloudState::NoAccount, true),
            PreflightStep::OfferLogin
        );
        assert_eq!(preflight_step(&invalid, true), PreflightStep::OfferLogin);
        assert_eq!(
            preflight_step(&GcloudState::NoAccount, false),
            PreflightStep::Fail
        );
        assert_eq!(preflight_step(&invalid, false), PreflightStep::Fail);
    }

    #[test]
    fn problems_describe_each_failure() {
        assert_eq!(GcloudState::Ready { account: account() }.problem(), None);
        let invalid = GcloudState::InvalidCredentials { account: account() }
            .problem()
            .unwrap();
        assert!(invalid.contains(&account()), "problem was: {invalid}");
        assert!(GcloudState::NoAccount.problem().is_some());
        assert!(GcloudState::NotInstalled.problem().is_some());
    }

    #[test]
    fn ensure_ready_returns_the_account_without_asking() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![ok("fake-token\n")]);
        let got = ensure_ready(
            &gcloud(&runner),
            true,
            |_| panic!("must not ask"),
            || panic!("must not log in"),
        )
        .unwrap();
        assert_eq!(got, account());
    }

    #[test]
    fn ensure_ready_without_gcloud_points_at_the_installer() {
        let runner = ScriptedRunner::default().answer(AUTH_LIST, vec![Answer::NotFound]);
        let err = ensure_ready(
            &gcloud(&runner),
            true,
            |_| panic!("must not ask"),
            || panic!("must not log in"),
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(INSTALL_URL), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn ensure_ready_non_interactive_fails_with_the_login_hint() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![failed(NO_CREDENTIALS)]);
        let err = ensure_ready(
            &gcloud(&runner),
            false,
            |_| panic!("must not ask"),
            || panic!("must not log in"),
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gcloud auth login"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn ensure_ready_declined_login_fails_with_the_login_hint() {
        let runner = ScriptedRunner::default().answer(AUTH_LIST, vec![ok("")]);
        let mut asked = None;
        let err = ensure_ready(
            &gcloud(&runner),
            true,
            |state| {
                asked = Some(state.clone());
                Ok(false)
            },
            || panic!("must not log in"),
        )
        .unwrap_err();
        assert_eq!(asked, Some(GcloudState::NoAccount));
        let out = render_error(&err, false);
        assert!(out.contains("gcloud auth login"), "out was: {out}");
    }

    #[test]
    fn ensure_ready_logs_in_and_checks_again() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![failed(EXPIRED), ok("fake-token\n")]);
        let mut logged_in = false;
        let got = ensure_ready(
            &gcloud(&runner),
            true,
            |_| Ok(true),
            || {
                logged_in = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(logged_in);
        assert_eq!(got, account());
        assert_eq!(runner.calls(), [AUTH_LIST, TOKEN, AUTH_LIST, TOKEN]);
    }

    #[test]
    fn ensure_ready_still_broken_after_login_fails() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![failed(EXPIRED)]);
        let err = ensure_ready(&gcloud(&runner), true, |_| Ok(true), || Ok(())).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gcloud auth login"), "out was: {out}");
    }

    #[test]
    fn projects_come_from_the_json_listing() {
        let runner = ScriptedRunner::default()
            .answer("gcloud projects list --format=json", vec![ok(PROJECTS)]);
        let projects = gcloud(&runner).projects().unwrap();
        assert_eq!(projects.len(), 3);
    }

    #[test]
    fn a_failing_project_listing_is_an_error_with_a_hint() {
        let runner = ScriptedRunner::default().answer(
            "gcloud projects list --format=json",
            vec![failed("ERROR: denied")],
        );
        let out = render_error(&gcloud(&runner).projects().unwrap_err(), false);
        assert!(out.contains("denied"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn instances_list_every_zone_of_the_project() {
        let runner = ScriptedRunner::default().answer(
            "gcloud compute instances list --project example-lab-analysis --format=json",
            vec![ok(INSTANCES)],
        );
        let instances = gcloud(&runner).instances("example-lab-analysis").unwrap();
        assert_eq!(instances.len(), 3);
    }

    #[test]
    fn a_disabled_compute_api_is_explained() {
        let runner = ScriptedRunner::default().answer(
            "gcloud compute instances list --project sandbox-project-42 --format=json",
            vec![failed(COMPUTE_DISABLED)],
        );
        let err = gcloud(&runner).instances("sandbox-project-42").unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("Compute Engine API"), "out was: {out}");
        assert!(out.contains("sandbox-project-42"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn other_instance_listing_failures_carry_gcloud_output() {
        let runner = ScriptedRunner::default().answer(
            "gcloud compute instances list --project nope --format=json",
            vec![failed("ERROR: project nope not found")],
        );
        let out = render_error(&gcloud(&runner).instances("nope").unwrap_err(), false);
        assert!(out.contains("project nope not found"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }
}
