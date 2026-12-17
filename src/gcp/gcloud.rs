//! The `gcloud` seam: which executable to run, captured commands through a
//! [`CommandRunner`], interactive pass-through commands, the credential
//! preflight every GCP command runs first, and the project and instance
//! listings.

use std::ffi::OsString;

use anyhow::Context;

use crate::install::{CommandOutput, CommandRunner, command_failure};
use crate::ui::HintExt;

use super::listing::{self, Project, RemoteInstance};
use super::registry::SavedInstance;
use super::remote::{self, InstanceStatus, Unavailable};

/// Where to get the Google Cloud CLI.
pub(crate) const INSTALL_URL: &str = "https://cloud.google.com/sdk/docs/install";

/// The hint for every credential failure.
pub(crate) const LOGIN_HINT: &str = "run `gcloud auth login`, then retry";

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
    override_path
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from("gcloud"))
}

/// A `gcloud` executable and the runner its captured commands go through.
///
/// The credential probe runs `gcloud auth print-access-token --format=none`:
/// `--format=none` keeps the access token off stdout, so the token never
/// reaches the runner (logging or not), and only the exit status counts.
pub(crate) struct Gcloud<'a> {
    program: String,
    runner: &'a (dyn CommandRunner + Sync),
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
        /// The first line of gcloud's complaint, when it gave one.
        detail: Option<String>,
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
        match self {
            GcloudState::NotInstalled => {
                Some("the Google Cloud CLI (`gcloud`) is not installed or not on PATH".to_string())
            }
            GcloudState::NoAccount => Some("gcloud is not logged in to any account".to_string()),
            GcloudState::InvalidCredentials { account, detail } => Some(match detail {
                Some(detail) => format!("gcloud's login for {account} does not work: {detail}"),
                None => {
                    format!("gcloud's login for {account} does not work (it may have expired)")
                }
            }),
            GcloudState::Ready { .. } => None,
        }
    }

    /// The active account when ready, else the hinted error for the state.
    fn into_account(self) -> anyhow::Result<String> {
        let problem = self.problem();
        match (self, problem) {
            (GcloudState::Ready { account }, _) => Ok(account),
            (GcloudState::NotInstalled, problem) => {
                Err(anyhow::anyhow!(problem.unwrap_or_default())).hint(format!(
                    "install it from {INSTALL_URL}, run `gcloud auth login`, then retry"
                ))
            }
            (_, problem) => Err(anyhow::anyhow!(problem.unwrap_or_default())).hint(LOGIN_HINT),
        }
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
    match state {
        GcloudState::Ready { .. } => PreflightStep::Proceed,
        GcloudState::NotInstalled => PreflightStep::Fail,
        GcloudState::NoAccount | GcloudState::InvalidCredentials { .. } if can_prompt => {
            PreflightStep::OfferLogin
        }
        GcloudState::NoAccount | GcloudState::InvalidCredentials { .. } => PreflightStep::Fail,
    }
}

/// Whether `err` is a failure to start a program that does not exist.
fn is_not_found(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

/// The first `ERROR:` line of gcloud's stderr (or, without one, its first
/// non-empty line), without the `ERROR: (gcloud.command)` prefix gcloud
/// puts on its errors. Warnings gcloud prints first, such as one about an
/// unsupported Python version, are skipped that way.
fn first_complaint(stderr: &str) -> Option<String> {
    complaint_lines(stderr, 1).into_iter().next()
}

/// Up to `max` non-empty, trimmed lines of gcloud's stderr, starting at its
/// first `ERROR:` line (or, without one, its first non-empty line). The
/// first line loses the `ERROR: (gcloud.command)` prefix, and every line
/// the identifier of a VPC Service Controls refusal; a line left empty
/// does not count toward `max`.
pub(crate) fn complaint_lines(stderr: &str, max: usize) -> Vec<String> {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with("ERROR:"))
        .unwrap_or(0);
    let mut out: Vec<String> = Vec::new();
    for (index, line) in lines.iter().skip(start).enumerate() {
        if out.len() >= max {
            break;
        }
        let line = if index == 0 {
            let line = line.strip_prefix("ERROR:").map_or(*line, str::trim_start);
            line.strip_prefix("(gcloud")
                .and_then(|rest| rest.split_once(')'))
                .map_or(line, |(_, rest)| rest.trim_start())
        } else {
            line
        };
        let line = without_vpc_sc_identifier(line);
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

/// The label of the long identifier gcloud appends to a VPC Service
/// Controls refusal, in lower case.
const VPC_SC_IDENTIFIER: &str = "vpcservicecontrolsuniqueidentifier";

/// `line` without the identifier gcloud appends to a VPC Service Controls
/// refusal, which says nothing to a reader: the label, its token, and the
/// space around them go, and whatever follows stays.
fn without_vpc_sc_identifier(line: &str) -> String {
    // ASCII lowercasing keeps every byte offset of `line`.
    let Some(at) = line.to_ascii_lowercase().find(VPC_SC_IDENTIFIER) else {
        return line.to_string();
    };
    let before = line.get(..at).unwrap_or_default().trim_end();
    let after = line.get(at + VPC_SC_IDENTIFIER.len()..).unwrap_or_default();
    let token = after.strip_prefix(':').unwrap_or(after).trim_start();
    let rest = token
        .find(char::is_whitespace)
        .and_then(|end| token.get(end..))
        .unwrap_or_default()
        .trim_start();
    match (before.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => before.to_string(),
        (false, false) => format!("{before} {rest}"),
    }
}

/// A gcloud complaint hpds recognizes and explains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Complaint {
    /// VPC Service Controls refused the request because it came from
    /// outside the network the project accepts requests from.
    OutsideNetwork,
}

impl Complaint {
    /// The complaint `lines` make, when hpds recognizes it.
    pub(crate) fn of<S: AsRef<str>>(lines: &[S]) -> Option<Complaint> {
        lines
            .iter()
            .any(|line| {
                let line = line.as_ref().to_ascii_lowercase();
                line.contains("prohibited by organization's policy")
                    || line.contains(VPC_SC_IDENTIFIER)
            })
            .then_some(Complaint::OutsideNetwork)
    }

    /// What the complaint means, in one line.
    pub(crate) fn meaning(self) -> &'static str {
        match self {
            Complaint::OutsideNetwork => {
                "the Nero projects accept requests only from the Stanford network"
            }
        }
    }

    /// What to do about it.
    pub(crate) fn hint(self) -> &'static str {
        match self {
            Complaint::OutsideNetwork => {
                "connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry"
            }
        }
    }
}

/// The first non-empty line of `gcloud auth list --format=value(account)`.
fn active_account(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

impl<'a> Gcloud<'a> {
    /// `program` run through `runner`.
    pub(crate) fn new(program: impl Into<String>, runner: &'a (dyn CommandRunner + Sync)) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    /// The gcloud named by [`gcloud_program`], run through `runner`. The
    /// runner takes program names as text, so a non-UTF-8 `HPDS_GCLOUD`
    /// (an internal test hook) is converted lossily here.
    pub(crate) fn from_env(runner: &'a (dyn CommandRunner + Sync)) -> Self {
        Self::new(gcloud_program().to_string_lossy().into_owned(), runner)
    }

    /// Run gcloud with `args`, capturing its output.
    pub(crate) fn run(&self, args: &[&str]) -> anyhow::Result<CommandOutput> {
        self.runner.run(&self.program, args)
    }

    /// Run gcloud with `args` attached to the terminal (inherited stdin,
    /// stdout, and stderr), for commands the user interacts with. Returns
    /// its exit status, so a caller can pass the exit code on.
    pub(crate) fn run_interactive(
        &self,
        args: &[&str],
    ) -> anyhow::Result<std::process::ExitStatus> {
        self.command(args)
            .status()
            .with_context(|| spawn_failure(args))
            .hint(spawn_hint())
    }

    /// A process for gcloud with `args`. It spawns what the runner's PATH
    /// search resolves, as captured runs do, so `gcloud.cmd` is found on
    /// Windows.
    fn command(&self, args: &[&str]) -> std::process::Command {
        let resolved = self
            .runner
            .which(&self.program)
            .map(std::path::PathBuf::into_os_string)
            .unwrap_or_else(|| OsString::from(&self.program));
        let mut command = std::process::Command::new(resolved);
        command.args(args);
        command
    }

    /// Run gcloud with `args` with its output captured and no input, for a
    /// command whose output is shown only when it fails. Returns its exit
    /// status, so a caller can tell an interruption from a failure, with
    /// the output.
    pub(crate) fn run_captured(
        &self,
        args: &[&str],
    ) -> anyhow::Result<(std::process::ExitStatus, CommandOutput)> {
        let output = self
            .command(args)
            .stdin(std::process::Stdio::null())
            .output()
            .with_context(|| spawn_failure(args))
            .hint(spawn_hint())?;
        Ok((output.status, CommandOutput::from(&output)))
    }

    /// Run gcloud with `args`, handing its stdout and stderr to `on_output`
    /// as they arrive; stdin stays attached to the terminal.
    ///
    /// For a command the user watches while hpds reads its output too:
    /// `on_output` gets every chunk of each pipe in order, as soon as gcloud
    /// writes it, and is expected to show it. Each pipe is drained by its
    /// own thread, so gcloud never blocks on a full pipe while the other
    /// is read, and `on_output` runs on the calling thread. Returns gcloud's
    /// exit status. A failure to read a pipe stops reading that pipe but
    /// still waits for gcloud.
    pub(crate) fn run_watching(
        &self,
        args: &[&str],
        mut on_output: impl FnMut(Pipe, &[u8]),
    ) -> anyhow::Result<std::process::ExitStatus> {
        let mut child = self
            .command(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .with_context(|| spawn_failure(args))
            .hint(spawn_hint())?;
        let mut pipes: Vec<(Pipe, Box<dyn std::io::Read + Send>)> = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            pipes.push((Pipe::Stdout, Box::new(stdout)));
        }
        if let Some(stderr) = child.stderr.take() {
            pipes.push((Pipe::Stderr, Box::new(stderr)));
        }
        let (sender, receiver) = std::sync::mpsc::channel::<(Pipe, Vec<u8>)>();
        let started = std::thread::scope(|scope| -> std::io::Result<()> {
            for (pipe, reader) in pipes {
                let sender = sender.clone();
                let spawned = std::thread::Builder::new()
                    .name("gcloud-output".into())
                    .spawn_scoped(scope, move || forward(pipe, reader, &sender));
                if let Err(err) = spawned {
                    // Nobody would drain the remaining pipes, so gcloud
                    // could block on one forever; stop it instead.
                    let _ = child.kill();
                    return Err(err);
                }
            }
            drop(sender);
            for (pipe, chunk) in receiver.iter() {
                on_output(pipe, &chunk);
            }
            Ok(())
        });
        let status = child
            .wait()
            .with_context(|| format!("could not wait for `gcloud {}`", args.join(" ")))
            .hint("check whether the command finished on the instance, then retry")?;
        started
            .with_context(|| format!("could not read the output of `gcloud {}`", args.join(" ")))
            .hint("check whether the command finished on the instance, then retry")?;
        Ok(status)
    }

    /// Probe gcloud's credentials: an active account must exist and be able
    /// to get an access token.
    pub(crate) fn credentials(&self) -> anyhow::Result<GcloudState> {
        let listed = match self.run(&[
            "auth",
            "list",
            "--filter=status:ACTIVE",
            "--format=value(account)",
        ]) {
            Ok(output) => output,
            Err(err) if is_not_found(&err) => return Ok(GcloudState::NotInstalled),
            Err(err) => {
                return Err(err).hint(format!(
                    "check that the Google Cloud CLI is installed correctly ({INSTALL_URL}), then retry"
                ));
            }
        };
        if !listed.success {
            return Err(command_failure("`gcloud auth list` failed", &listed))
                .hint("check that the Google Cloud CLI works with `gcloud info`, then retry");
        }
        let Some(account) = active_account(&listed.stdout) else {
            return Ok(GcloudState::NoAccount);
        };
        // Only whether gcloud could mint a token matters; `--format=none`
        // keeps the token itself off stdout, so it never reaches hpds.
        let token = self.run(&["auth", "print-access-token", "--format=none"])?;
        Ok(if token.success {
            GcloudState::Ready { account }
        } else {
            GcloudState::InvalidCredentials {
                account,
                detail: first_complaint(&token.stderr),
            }
        })
    }

    /// What gcloud says about the saved instance `entry` (see
    /// [`remote::classify_describe`]). A gcloud that cannot be started
    /// makes the status unavailable rather than an error, so a listing can
    /// still show every saved entry.
    pub(crate) fn status(&self, entry: &SavedInstance) -> InstanceStatus {
        let args = remote::describe_args(entry);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match self.run(&args) {
            Ok(output) => remote::classify_describe(&output),
            Err(err) if is_not_found(&err) => {
                InstanceStatus::Unavailable(Unavailable::gcloud_missing(format!("{err:#}")))
            }
            Err(err) => {
                InstanceStatus::Unavailable(Unavailable::gcloud_unusable(format!("{err:#}")))
            }
        }
    }

    /// Every project the active account can see.
    pub(crate) fn projects(&self) -> anyhow::Result<Vec<Project>> {
        let output = self.run(&["projects", "list", "--format=json"])?;
        if !output.success && Complaint::of(&[&output.stderr]).is_some() {
            return Err(quoted_failure(
                "`gcloud projects list` failed".to_string(),
                &output.stderr,
            ));
        }
        if !output.success {
            return Err(command_failure("`gcloud projects list` failed", &output)).hint(
                "check which projects your account can see with `gcloud projects list`, then retry",
            );
        }
        listing::parse_projects(&output.stdout)
            .hint("update the Google Cloud CLI with `gcloud components update`, then retry")
    }

    /// Every VM instance in `project`, across all zones.
    pub(crate) fn instances(&self, project: &str) -> anyhow::Result<Vec<RemoteInstance>> {
        let output = self.run(&[
            "compute",
            "instances",
            "list",
            "--project",
            project,
            "--format=json",
        ])?;
        if !output.success {
            if Complaint::of(&[&output.stderr]).is_some() {
                return Err(quoted_failure(
                    format!("`gcloud compute instances list` failed for project `{project}`"),
                    &output.stderr,
                ));
            }
            if listing::compute_api_disabled(&output.stderr) {
                return Err(command_failure(
                    &format!(
                        "the Compute Engine API is not enabled in project `{project}`, so it has no VM instances"
                    ),
                    &output,
                ))
                .hint("choose a project that runs VMs with --project, or ask the project's owner to enable compute.googleapis.com");
            }
            return Err(command_failure(
                &format!("`gcloud compute instances list` failed for project `{project}`"),
                &output,
            ))
            .hint("check the project id with `gcloud projects list`, then retry");
        }
        listing::parse_instances(&output.stdout)
            .hint("update the Google Cloud CLI with `gcloud components update`, then retry")
    }
}

/// Which of a watched command's output pipes a chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pipe {
    /// Its standard output.
    Stdout,
    /// Its standard error.
    Stderr,
}

/// Send everything `reader` yields, chunk by chunk and tagged with
/// `pipe`, until it ends, fails, or nobody is listening.
fn forward(
    pipe: Pipe,
    mut reader: impl std::io::Read,
    sender: &std::sync::mpsc::Sender<(Pipe, Vec<u8>)>,
) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let chunk = buffer.get(..read).unwrap_or_default().to_vec();
                if sender.send((pipe, chunk)).is_err() {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// The error for a gcloud command that failed: `headline`, caused by the
/// first lines of gcloud's complaint on `stderr` (see [`complaint_lines`]),
/// when it made one.
pub(crate) fn quoted_failure(headline: String, stderr: &str) -> anyhow::Error {
    quoted_as(
        headline,
        &complaint_lines(stderr, 3),
        Complaint::of(&[stderr]),
    )
}

/// The error for a gcloud command that failed: `headline`, caused by
/// gcloud's complaint `detail`, when it made one. A `complaint` hpds
/// recognized, classified from gcloud's whole output, adds what it means as
/// the last cause, with a hint that wins over any the caller attaches.
pub(crate) fn quoted_as(
    headline: String,
    detail: &[String],
    complaint: Option<Complaint>,
) -> anyhow::Error {
    let meaning = complaint.map(|complaint| {
        Err::<(), _>(anyhow::anyhow!(complaint.meaning()))
            .hint(complaint.hint())
            .unwrap_err()
    });
    let cause = match (meaning, detail.is_empty()) {
        (meaning, true) => meaning,
        (Some(meaning), false) => Some(meaning.context(detail.join("\n"))),
        (None, false) => Some(anyhow::anyhow!(detail.join("\n"))),
    };
    match cause {
        Some(cause) => cause.context(headline),
        None => anyhow::anyhow!(headline),
    }
}

/// The context for a gcloud with `args` that could not be started.
fn spawn_failure(args: &[&str]) -> String {
    format!("could not run `gcloud {}`", args.join(" "))
}

/// The hint for a gcloud that could not be started.
fn spawn_hint() -> String {
    format!("check that the Google Cloud CLI is installed ({INSTALL_URL}), then retry")
}

/// Make sure gcloud is installed and logged in, returning the active
/// account. When credentials are missing or broken and the session can
/// prompt, `ask_login` is asked (with the probed state) whether to log in;
/// on yes, `login` runs and the credentials are checked again. `ask_login`
/// is expected to show the state's problem, so the error for a declined
/// login does not repeat it.
pub(crate) fn ensure_ready(
    gcloud: &Gcloud<'_>,
    can_prompt: bool,
    ask_login: impl FnOnce(&GcloudState) -> anyhow::Result<bool>,
    login: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    let state = gcloud.credentials()?;
    match preflight_step(&state, can_prompt) {
        PreflightStep::Proceed | PreflightStep::Fail => state.into_account(),
        PreflightStep::OfferLogin => {
            if !ask_login(&state)? {
                return Err(anyhow::anyhow!(
                    "hpds needs a working gcloud login to continue"
                ))
                .hint(LOGIN_HINT);
            }
            login()?;
            gcloud
                .credentials()?
                .into_account()
                .context("gcloud still has no working login after `gcloud auth login`")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;
    use crate::gcp::remote::UnavailableCause;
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
    const TOKEN: &str = "gcloud auth print-access-token --format=none";

    /// One scripted answer to a command line.
    #[derive(Clone)]
    enum Answer {
        Output(CommandOutput),
        NotFound,
        PermissionDenied,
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
                Some(Answer::PermissionDenied) => Err(anyhow::Error::new(std::io::Error::from(
                    std::io::ErrorKind::PermissionDenied,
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
            .answer(TOKEN, vec![ok("")]);
        assert_eq!(
            gcloud(&runner).credentials().unwrap(),
            GcloudState::Ready { account: account() }
        );
    }

    #[test]
    fn the_token_probe_prints_no_token_and_counts_only_the_exit_status() {
        for stdout in ["", "unexpected output\n"] {
            let runner = ScriptedRunner::default()
                .answer(AUTH_LIST, vec![ok(ACCOUNT)])
                .answer(TOKEN, vec![ok(stdout)]);
            assert_eq!(
                gcloud(&runner).credentials().unwrap(),
                GcloudState::Ready { account: account() },
                "stdout was {stdout:?}"
            );
            assert_eq!(runner.calls(), [AUTH_LIST, TOKEN]);
        }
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
            assert!(
                matches!(
                    gcloud(&runner).credentials().unwrap(),
                    GcloudState::InvalidCredentials { account: got, .. } if got == account()
                ),
                "stderr was: {stderr}"
            );
        }
    }

    #[test]
    fn invalid_credentials_carry_the_first_line_of_gcloud_stderr() {
        let detail = |stderr: &str| {
            let runner = ScriptedRunner::default()
                .answer(AUTH_LIST, vec![ok(ACCOUNT)])
                .answer(TOKEN, vec![failed(stderr)]);
            match gcloud(&runner).credentials().unwrap() {
                GcloudState::InvalidCredentials { detail, .. } => detail,
                other => panic!("expected invalid credentials, got {other:?}"),
            }
        };
        assert_eq!(
            detail(NO_CREDENTIALS).as_deref(),
            Some(
                "Your current active account [alice-example@example.org] does not have any valid credentials"
            )
        );
        let expired = detail(EXPIRED).unwrap();
        assert!(
            expired.starts_with("There was a problem refreshing your current auth tokens"),
            "detail was: {expired}"
        );
        assert_eq!(detail("\n  \n"), None);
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
        let invalid = GcloudState::InvalidCredentials {
            account: account(),
            detail: None,
        };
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
        let invalid = GcloudState::InvalidCredentials {
            account: account(),
            detail: None,
        }
        .problem()
        .unwrap();
        assert!(invalid.contains(&account()), "problem was: {invalid}");
        let detailed = GcloudState::InvalidCredentials {
            account: account(),
            detail: Some("Max retries exceeded".into()),
        }
        .problem()
        .unwrap();
        assert!(detailed.contains(&account()), "problem was: {detailed}");
        assert!(
            detailed.contains("Max retries exceeded"),
            "problem was: {detailed}"
        );
        assert!(GcloudState::NoAccount.problem().is_some());
        assert!(GcloudState::NotInstalled.problem().is_some());
    }

    #[test]
    fn ensure_ready_returns_the_account_without_asking() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![ok("")]);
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
        // The caller showed the problem when it asked; the error must not
        // repeat the same sentence.
        let problem = GcloudState::NoAccount.problem().unwrap();
        assert!(!out.contains(&problem), "out was: {out}");
    }

    #[test]
    fn ensure_ready_logs_in_and_checks_again() {
        let runner = ScriptedRunner::default()
            .answer(AUTH_LIST, vec![ok(ACCOUNT)])
            .answer(TOKEN, vec![failed(EXPIRED), ok("")]);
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
        assert!(
            out.contains("has not been used in project 209715200456"),
            "gcloud's own output must stay in the error, out was: {out}"
        );
    }

    #[test]
    fn a_quota_error_naming_the_compute_service_is_not_a_disabled_api() {
        let quota = "ERROR: (gcloud.compute.instances.list) Quota exceeded for quota metric \
            'Read requests' of service 'compute.googleapis.com' for consumer 'project_number:1'.";
        let runner = ScriptedRunner::default().answer(
            "gcloud compute instances list --project example-lab-analysis --format=json",
            vec![failed(quota)],
        );
        let err = gcloud(&runner)
            .instances("example-lab-analysis")
            .unwrap_err();
        let out = render_error(&err, false);
        assert!(!out.contains("not enabled"), "out was: {out}");
        assert!(out.contains("Quota exceeded"), "out was: {out}");
    }

    /// A runner whose `which` resolves every program to one path; it
    /// runs nothing.
    #[cfg(unix)]
    struct ResolvingRunner {
        resolves_to: PathBuf,
    }

    #[cfg(unix)]
    impl CommandRunner for ResolvingRunner {
        fn which(&self, _program: &str) -> Option<PathBuf> {
            Some(self.resolves_to.clone())
        }

        fn run(&self, program: &str, _args: &[&str]) -> anyhow::Result<CommandOutput> {
            Err(anyhow::anyhow!("ResolvingRunner does not run `{program}`"))
        }
    }

    #[cfg(unix)]
    fn shim(dir: &std::path::Path, name: &str, exit_code: i32) -> PathBuf {
        let path = dir.join(name);
        crate::tools::test_support::write_executable_shim(
            &path,
            format!("#!/bin/sh\nexit {exit_code}\n"),
        );
        path
    }

    /// `path` as the program string [`Gcloud::new`] takes.
    #[cfg(unix)]
    fn program(path: &std::path::Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn run_interactive_reports_a_successful_exit() {
        let dir = tempfile::tempdir().unwrap();
        let program = program(&shim(dir.path(), "gcloud", 0));
        let status = Gcloud::new(program, &crate::install::SystemRunner)
            .run_interactive(&["auth", "login"])
            .unwrap();
        assert!(status.success());
    }

    #[cfg(unix)]
    #[test]
    fn run_interactive_keeps_the_exit_code_of_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let program = program(&shim(dir.path(), "gcloud", 3));
        let status = Gcloud::new(program, &crate::install::SystemRunner)
            .run_interactive(&["auth", "login"])
            .unwrap();
        assert!(!status.success());
        assert_eq!(status.code(), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn run_interactive_of_a_missing_program_is_an_error_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let err = Gcloud::new(
            program(&dir.path().join("no-such-gcloud")),
            &crate::install::SystemRunner,
        )
        .run_interactive(&["auth", "login"])
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gcloud auth login"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[cfg(unix)]
    #[test]
    fn run_interactive_spawns_what_the_runner_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let runner = ResolvingRunner {
            resolves_to: shim(dir.path(), "gcloud.cmd", 0),
        };
        let status = Gcloud::new("hpds-test-gcloud-not-on-path", &runner)
            .run_interactive(&["auth", "login"])
            .unwrap();
        assert!(status.success());
    }

    /// What `run_watching` handed over, by pipe.
    #[cfg(unix)]
    fn watch(path: &std::path::Path) -> (std::process::ExitStatus, String, String) {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = Gcloud::new(program(path), &crate::install::SystemRunner)
            .run_watching(&["compute", "ssh"], |pipe, chunk| match pipe {
                Pipe::Stdout => stdout.extend_from_slice(chunk),
                Pipe::Stderr => stderr.extend_from_slice(chunk),
            })
            .unwrap();
        (
            status,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    #[cfg(unix)]
    #[test]
    fn run_watching_hands_over_stdout_and_stderr_and_keeps_the_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gcloud");
        crate::tools::test_support::write_executable_shim(
            &path,
            "#!/bin/sh\nprintf 'step one... '\necho 'Updating project ssh metadata...done.' >&2\n\
             printf 'done\\n%s\\n' \"$*\"\necho 'E: boom' >&2\nexit 7\n",
        );
        let (status, stdout, stderr) = watch(&path);
        assert_eq!(status.code(), Some(7));
        assert_eq!(stdout, "step one... done\ncompute ssh\n");
        assert_eq!(stderr, "Updating project ssh metadata...done.\nE: boom\n");
    }

    #[cfg(unix)]
    #[test]
    fn run_watching_drains_both_pipes_without_blocking_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gcloud");
        // Far more than a pipe buffer on stderr before stdout says
        // anything, then far more on stdout: a reader that waits on one
        // pipe while the other fills would hang here.
        crate::tools::test_support::write_executable_shim(
            &path,
            "#!/bin/sh\ni=0\nwhile [ $i -lt 4000 ]; do\n  echo 'stderr line of some length to fill the pipe' >&2\n  i=$((i + 1))\ndone\n\
             i=0\nwhile [ $i -lt 4000 ]; do\n  echo 'stdout line of some length to fill the pipe'\n  i=$((i + 1))\ndone\nexit 0\n",
        );
        let (status, stdout, stderr) = watch(&path);
        assert!(status.success());
        assert_eq!(stdout.lines().count(), 4000);
        assert_eq!(stderr.lines().count(), 4000);
    }

    #[cfg(unix)]
    #[test]
    fn run_captured_keeps_the_output_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gcloud");
        crate::tools::test_support::write_executable_shim(
            &path,
            "#!/bin/sh\nread answer || echo 'no input' >&2\necho 'Created [x].'\n\
             echo 'ERROR: (gcloud.compute.instances.create) quota' >&2\nexit 2\n",
        );
        let (status, output) = Gcloud::new(program(&path), &crate::install::SystemRunner)
            .run_captured(&["compute", "instances", "create"])
            .unwrap();
        assert_eq!(status.code(), Some(2));
        assert!(!output.success);
        assert_eq!(output.stdout, "Created [x].\n");
        assert_eq!(
            output.stderr,
            "no input\nERROR: (gcloud.compute.instances.create) quota\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_captured_of_a_missing_program_is_an_error_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let err = Gcloud::new(
            program(&dir.path().join("no-such-gcloud")),
            &crate::install::SystemRunner,
        )
        .run_captured(&["compute", "instances", "create"])
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(
            out.contains("gcloud compute instances create"),
            "out was: {out}"
        );
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[cfg(unix)]
    #[test]
    fn run_watching_a_missing_program_is_an_error_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let err = Gcloud::new(
            program(&dir.path().join("no-such-gcloud")),
            &crate::install::SystemRunner,
        )
        .run_watching(&["compute", "ssh"], |_, _| {})
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gcloud compute ssh"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    const DESCRIBE: &str = "gcloud compute instances describe alpha-workbench --zone us-west1-b \
        --project example-lab-analysis --format=value(status)";

    fn alpha() -> SavedInstance {
        SavedInstance {
            project: "example-lab-analysis".into(),
            zone: "us-west1-b".into(),
            instance: "alpha-workbench".into(),
        }
    }

    #[test]
    fn status_comes_from_describe() {
        let runner = ScriptedRunner::default().answer(DESCRIBE, vec![ok("TERMINATED\n")]);
        assert_eq!(
            gcloud(&runner).status(&alpha()),
            InstanceStatus::Reported("TERMINATED".into())
        );
        assert_eq!(runner.calls(), [DESCRIBE]);
    }

    #[test]
    fn a_missing_gcloud_makes_the_status_unavailable() {
        let runner = ScriptedRunner::default().answer(DESCRIBE, vec![Answer::NotFound]);
        let InstanceStatus::Unavailable(unavailable) = gcloud(&runner).status(&alpha()) else {
            panic!("a missing gcloud must make the status unavailable");
        };
        assert_eq!(unavailable.cause, UnavailableCause::GcloudMissing);
        assert!(
            unavailable.detail[0].contains("could not run `gcloud`"),
            "detail was: {:?}",
            unavailable.detail
        );
        assert!(unavailable.hint("p").contains(INSTALL_URL));
    }

    #[test]
    fn a_gcloud_that_cannot_start_makes_the_status_unavailable() {
        let runner = ScriptedRunner::default().answer(DESCRIBE, vec![Answer::PermissionDenied]);
        let InstanceStatus::Unavailable(unavailable) = gcloud(&runner).status(&alpha()) else {
            panic!("an unusable gcloud must make the status unavailable");
        };
        assert_eq!(unavailable.cause, UnavailableCause::GcloudUnusable);
        assert!(
            unavailable.detail[0].contains("could not run `gcloud`"),
            "detail was: {:?}",
            unavailable.detail
        );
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

    const VPC_SC: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-describe-vpc-sc.stderr");

    #[test]
    fn the_complaint_drops_the_vpc_service_controls_identifier() {
        assert_eq!(
            complaint_lines(VPC_SC, 3),
            [
                "Could not fetch resource:",
                "- Request is prohibited by organization's policy."
            ]
        );
        let alone = "ERROR: (gcloud.compute.ssh) Request is prohibited by organization's policy.\n\
            vpcServiceControlsUniqueIdentifier: Ex4mpleSynthet1c\n";
        assert_eq!(
            complaint_lines(alone, 3),
            ["Request is prohibited by organization's policy."]
        );
    }

    #[test]
    fn dropping_the_identifier_keeps_what_follows_it() {
        let stderr =
            include_str!("../../tests/fixtures/tool-output/gcloud/instances-stop-vpc-sc.stderr");
        let lines = complaint_lines(stderr, 3);
        assert_eq!(lines.len(), 2, "lines were: {lines:?}");
        assert!(
            lines[1].starts_with(
                "- Request is prohibited by organization's policy. This command is authenticated as alice-example@example.org"
            ),
            "lines were: {lines:?}"
        );
        assert!(
            lines[1].ends_with("specified by the [core/account] property."),
            "lines were: {lines:?}"
        );
        assert_eq!(
            complaint_lines(
                "ERROR: \u{130} vpcServiceControlsUniqueIdentifier: Ex4mple tail\n",
                3
            ),
            ["\u{130} tail"]
        );
    }

    #[test]
    fn a_line_holding_only_the_identifier_takes_no_slot() {
        let stderr = "ERROR: (gcloud.compute.instances.describe) Could not fetch resource:\n\
            vpcServiceControlsUniqueIdentifier: Ex4mple\n\
             - second\n\
             - third\n";
        assert_eq!(
            complaint_lines(stderr, 3),
            ["Could not fetch resource:", "- second", "- third"]
        );
    }

    #[test]
    fn a_refusal_named_only_by_its_identifier_is_still_explained() {
        let stderr = "ERROR: (gcloud.compute.instances.start) Could not fetch resource:\n\
             - Request violates VPC Service Controls. vpcServiceControlsUniqueIdentifier: Ex4mple\n";
        let out = render_error(
            &quoted_failure("could not start `alpha`".into(), stderr),
            false,
        );
        assert!(
            out.contains(
                "caused by: the Nero projects accept requests only from the Stanford network"
            ),
            "out was: {out}"
        );
        assert!(out.contains("Stanford Full Traffic VPN"), "out was: {out}");
        assert!(!out.contains("Ex4mple"), "out was: {out}");
    }

    #[test]
    fn a_refused_project_listing_explains_the_stanford_network() {
        let runner = ScriptedRunner::default()
            .answer("gcloud projects list --format=json", vec![failed(VPC_SC)]);
        let out = render_error(&gcloud(&runner).projects().unwrap_err(), false);
        assert!(
            out.contains("`gcloud projects list` failed"),
            "out was: {out}"
        );
        assert!(out.contains("Stanford network"), "out was: {out}");
        assert!(out.contains("Stanford Full Traffic VPN"), "out was: {out}");
        assert!(
            !out.contains("vpcServiceControlsUniqueIdentifier"),
            "out was: {out}"
        );
    }

    #[test]
    fn a_vpc_service_controls_refusal_is_recognized() {
        assert_eq!(
            Complaint::of(&complaint_lines(VPC_SC, 3)),
            Some(Complaint::OutsideNetwork)
        );
        assert_eq!(
            Complaint::of(&["Could not fetch resource:", "- Quota exceeded."]),
            None
        );
        assert_eq!(Complaint::of::<&str>(&[]), None);
    }

    #[test]
    fn a_quoted_refusal_explains_the_stanford_network() {
        let err = Err::<(), _>(quoted_failure("could not start `alpha`".into(), VPC_SC))
            .hint("fix what gcloud reports, then retry with `hpds gcp start alpha`")
            .unwrap_err();
        let out = render_error(&err, false);
        assert_eq!(
            out,
            "error: could not start `alpha`\n\
             caused by: Could not fetch resource:\n\
             - Request is prohibited by organization's policy.\n\
             caused by: the Nero projects accept requests only from the Stanford network\n\
             hint: connect to the Stanford Full Traffic VPN (or run hpds from a Nero VM), then retry"
        );
    }

    #[test]
    fn a_refused_instance_listing_explains_the_stanford_network() {
        let runner = ScriptedRunner::default().answer(
            "gcloud compute instances list --project nope --format=json",
            vec![failed(VPC_SC)],
        );
        let out = render_error(&gcloud(&runner).instances("nope").unwrap_err(), false);
        assert!(out.contains("Stanford network"), "out was: {out}");
        assert!(out.contains("Stanford Full Traffic VPN"), "out was: {out}");
        assert!(
            !out.contains("vpcServiceControlsUniqueIdentifier"),
            "out was: {out}"
        );
    }

    #[test]
    fn the_complaint_skips_warnings_before_the_error() {
        let stderr = "WARNING: Python 3.8 is no longer officially supported by the Google Cloud CLI\n\
            ERROR: (gcloud.auth.print-access-token) Your current active account [a] does not have any valid credentials\n";
        assert_eq!(
            first_complaint(stderr).as_deref(),
            Some("Your current active account [a] does not have any valid credentials")
        );
        assert_eq!(
            first_complaint("WARNING: only a warning\n").as_deref(),
            Some("WARNING: only a warning")
        );
    }
}
