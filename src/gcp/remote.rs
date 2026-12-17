//! What hpds asks gcloud to do to one saved instance: the command lines
//! for describing, starting, stopping, probing, and connecting to it and
//! for running the lab scripts on it, how a `describe` answer becomes a
//! status, what `hpds gcp start`, `hpds gcp ssh`, and `hpds gcp update` do
//! for each status, and the errors for a lab script run that failed.
//! Everything here is pure; the command layer runs gcloud.

use crate::install::{CommandOutput, shell_word};
use crate::ui::HintExt;

use super::create::ssh_complaint;
use super::gcloud::{self, Complaint, INSTALL_URL, LOGIN_HINT, complaint_lines};
use super::registry::SavedInstance;

/// The local ports `hpds gcp ssh` forwards to the same ports on the
/// instance: RStudio Server (8787) and code-server (8080).
pub(crate) const FORWARDED_PORTS: [u16; 2] = [8787, 8080];

/// The release path of the lab's GCP setup scripts (StanfordHPDS
/// `gcp_setup_script`): `setup.sh` and `update.sh` are both published here.
pub(crate) const LAB_SCRIPTS_URL: &str =
    "https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download";

/// Where the lab scripts write their full log on the instance.
pub(crate) const SETUP_LOG: &str = "~/hpds-setup.log";

/// How many lines of gcloud's complaint a status keeps.
const DETAIL_LINES: usize = 3;

/// A change to an instance's power state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Power {
    /// Start a stopped (TERMINATED) instance.
    Start,
    /// Stop a running instance.
    Stop,
    /// Resume a suspended instance.
    Resume,
}

impl Power {
    /// The gcloud subcommand: `start`, `stop`, or `resume`.
    pub(crate) fn verb(self) -> &'static str {
        match self {
            Power::Start => "start",
            Power::Stop => "stop",
            Power::Resume => "resume",
        }
    }

    /// The gerund, for spinners: `starting`, `stopping`, `resuming`.
    pub(crate) fn gerund(self) -> &'static str {
        match self {
            Power::Start => "starting",
            Power::Stop => "stopping",
            Power::Resume => "resuming",
        }
    }

    /// The past tense, for success lines: `started`, `stopped`, `resumed`.
    pub(crate) fn past(self) -> &'static str {
        match self {
            Power::Start => "started",
            Power::Stop => "stopped",
            Power::Resume => "resumed",
        }
    }
}

/// An `hpds gcp` command that checks the instance's status first: `start`
/// brings the instance up, and the others need it running before they can
/// do their work on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// `hpds gcp start`: bring the instance up.
    Start,
    /// `hpds gcp ssh`: connect to the instance.
    Ssh,
    /// `hpds gcp update`: run the lab update script on the instance.
    Update,
}

impl Action {
    /// The `hpds gcp` subcommand: `start`, `ssh`, or `update`.
    pub(crate) fn subcommand(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Ssh => "ssh",
            Action::Update => "update",
        }
    }

    /// What the command is doing, for notes: `starting`, `connecting`, or
    /// `updating`.
    pub(crate) fn gerund(self) -> &'static str {
        match self {
            Action::Start => "starting",
            Action::Ssh => "connecting",
            Action::Update => "updating",
        }
    }
}

/// The instance, zone, and project arguments every per-instance gcloud
/// command takes.
fn target(entry: &SavedInstance) -> [String; 5] {
    [
        entry.instance.clone(),
        "--zone".into(),
        entry.zone.clone(),
        "--project".into(),
        entry.project.clone(),
    ]
}

/// `parts` followed by [`target`] of `entry`.
fn command(parts: &[&str], entry: &SavedInstance) -> Vec<String> {
    parts
        .iter()
        .map(|part| part.to_string())
        .chain(target(entry))
        .collect()
}

/// `gcloud compute instances describe` for `entry`, printing only its
/// status.
pub(crate) fn describe_args(entry: &SavedInstance) -> Vec<String> {
    let mut args = command(&["compute", "instances", "describe"], entry);
    args.push("--format=value(status)".into());
    args
}

/// `gcloud compute instances start|stop|resume` for `entry`.
pub(crate) fn power_args(power: Power, entry: &SavedInstance) -> Vec<String> {
    command(&["compute", "instances", power.verb()], entry)
}

/// `gcloud compute ssh` for `entry`, forwarding [`FORWARDED_PORTS`]
/// through ssh's `-L` unless `forward_ports` is false.
pub(crate) fn ssh_args(entry: &SavedInstance, forward_ports: bool) -> Vec<String> {
    let mut args = command(&["compute", "ssh"], entry);
    if forward_ports {
        args.push("--".into());
        for port in FORWARDED_PORTS {
            args.push("-L".into());
            args.push(format!("{port}:localhost:{port}"));
        }
    }
    args
}

/// The download URL of the lab script named `script` (`setup.sh` or
/// `update.sh`).
pub(crate) fn script_url(script: &str) -> String {
    format!("{LAB_SCRIPTS_URL}/{script}")
}

/// A lab script hpds runs on an instance over ssh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabScript {
    /// `setup.sh`, run by `hpds gcp setup` on a new instance.
    Setup,
    /// `update.sh`, run by `hpds gcp update`.
    Update,
}

impl LabScript {
    /// The script's file name in the release.
    fn file(self) -> &'static str {
        match self {
            LabScript::Setup => "setup.sh",
            LabScript::Update => "update.sh",
        }
    }

    /// What a run of the script is called in messages: `setup` or
    /// `update`.
    pub(crate) fn noun(self) -> &'static str {
        match self {
            LabScript::Setup => "setup",
            LabScript::Update => "update",
        }
    }
}

/// The command that runs `script` on the instance: download it and pipe it
/// to bash. The pipeline runs under bash with `pipefail` whatever the login
/// shell is, so a failed download fails the command instead of feeding
/// bash an empty script.
pub(crate) fn script_command(script: LabScript) -> String {
    format!(
        "bash -o pipefail -c 'curl -fsSL {} | bash'",
        script_url(script.file())
    )
}

/// `gcloud compute ssh` for `entry`, running [`script_command`]. `--quiet`
/// keeps gcloud from asking anything on a stderr hpds reads through a
/// pipe; like the probe, it creates a missing ssh key without a
/// passphrase.
pub(crate) fn script_args(script: LabScript, entry: &SavedInstance) -> Vec<String> {
    let mut args = command(&["compute", "ssh"], entry);
    args.push("--quiet".into());
    args.push("--command".into());
    args.push(script_command(script));
    args
}

/// The command the ssh probe runs: it prints the instance's boot id, which
/// changes when the instance reboots.
pub(crate) const BOOT_ID_COMMAND: &str = "cat /proc/sys/kernel/random/boot_id";

/// The command that prints the lines of the setup log that tell how its
/// runs went: each run's opening line, its step lines, and its tally, the
/// last 400 of them. A missing log prints nothing.
pub(crate) const LOG_COMMAND: &str = "grep -a -E '^(hpds setup --profile |\\[[0-9]+/[0-9]+\\] |All [0-9]+ step|[0-9]+ of [0-9]+ step)' ~/hpds-setup.log | tail -n 400";

/// `gcloud compute ssh` for `entry` running [`LOG_COMMAND`], with
/// `--quiet` so gcloud asks nothing.
pub(crate) fn log_args(entry: &SavedInstance) -> Vec<String> {
    let mut args = command(&["compute", "ssh"], entry);
    args.push("--quiet".into());
    args.push("--command".into());
    args.push(LOG_COMMAND.into());
    args
}

/// The error for `hpds gcp update` when the ssh probe it runs before the
/// update script failed, quoting what ssh said on `stderr`. `brought_up`
/// says whether hpds just started or resumed the instance.
pub(crate) fn probe_failure(nickname: &str, brought_up: bool, stderr: &str) -> anyhow::Error {
    let nick = shell_word(nickname);
    let headline =
        format!("could not connect to `{nickname}` over ssh, so the update did not start");
    let err = gcloud::quoted_as(headline, &ssh_complaint(stderr), Complaint::of(&[stderr]));
    let hint = ssh_retry_hint(255, brought_up, Action::Update, nickname).unwrap_or_else(|| {
        format!(
            "check the connection with `hpds gcp ssh {nick}`, then rerun `hpds gcp update {nick}`"
        )
    });
    Err::<(), _>(err).hint(hint).unwrap_err()
}

/// `gcloud compute ssh` for `entry` running [`BOOT_ID_COMMAND`], to learn
/// whether the instance accepts ssh connections yet and which boot it is
/// on. `--quiet` keeps gcloud from asking anything (it creates a missing
/// ssh key without a passphrase). When gcloud runs OpenSSH (`openssh`,
/// everywhere but Windows), ssh gives up on a connection after 10 seconds.
/// On Windows gcloud runs PuTTY's plink, which has no `-o` option, and
/// gcloud passes `--ssh-flag` values through unchanged, so the flag is left
/// out there.
pub(crate) fn probe_args(entry: &SavedInstance, openssh: bool) -> Vec<String> {
    let mut args = command(&["compute", "ssh"], entry);
    args.push("--quiet".into());
    if openssh {
        args.push("--ssh-flag=-oConnectTimeout=10".into());
    }
    args.push("--command".into());
    args.push(BOOT_ID_COMMAND.into());
    args
}

/// The command that reboots an instance once the user asked for it. `-n`
/// keeps sudo from waiting on a password nobody can type, since no
/// terminal is allocated.
pub(crate) const REBOOT_COMMAND: &str = "sudo -n reboot";

/// `gcloud compute ssh` for `entry` running [`REBOOT_COMMAND`], with the
/// same flags as [`probe_args`]. The instance closes the connection as it
/// goes down, so ssh often reports a failure even when the reboot began.
pub(crate) fn reboot_args(entry: &SavedInstance, openssh: bool) -> Vec<String> {
    let mut args = probe_args(entry, openssh);
    args.pop();
    args.push(REBOOT_COMMAND.into());
    args
}

/// The error for a reboot of `nickname` that `hpds gcp update` asked for
/// and the instance refused, quoting the `complaint` lines left of its
/// `stderr` once gcloud's chatter is dropped.
pub(crate) fn reboot_failure(nickname: &str, complaint: &[String], stderr: &str) -> anyhow::Error {
    let nick = shell_word(nickname);
    let err = gcloud::quoted_as(
        format!("could not reboot `{nickname}`; the update itself finished"),
        complaint,
        Complaint::of(&[stderr]),
    );
    Err::<(), _>(err)
        .hint(format!(
            "connect with `hpds gcp ssh {nick}` and run `sudo reboot` there"
        ))
        .unwrap_err()
}

/// The error for a run of `script` on `nickname` whose `gcloud compute
/// ssh` ended with the failure `code`, or by a signal when `code` is
/// `None`. `brought_up` says whether hpds just started or resumed the
/// instance.
///
/// Exit code 255 is ssh's own: the connection failed, or an established
/// session dropped while the script ran. The command runs without a
/// terminal, so a dropped session can leave the script running on the
/// instance. Any other code can come from the script, from the download,
/// or from gcloud itself. Every case points at [`SETUP_LOG`] on the
/// instance, which shows whether and how far the script ran, except a
/// connection that failed right after hpds brought the instance up, where
/// sshd is most likely still starting. A setup that did not finish is
/// finished with `hpds gcp update`, whose script installs hpds when it is
/// missing and runs the same server setup.
pub(crate) fn script_failure(
    script: LabScript,
    code: Option<i32>,
    brought_up: bool,
    nickname: &str,
) -> anyhow::Error {
    let nick = shell_word(nickname);
    let noun = script.noun();
    let next = match script {
        LabScript::Update => format!("rerun `hpds gcp update {nick}`"),
        LabScript::Setup => format!("finish the setup with `hpds gcp update {nick}`"),
    };
    let check_log =
        format!("check {SETUP_LOG} on the instance (connect with `hpds gcp ssh {nick}`)");
    let (message, hint) = match code {
        Some(255) => (
            format!(
                "the connection to `{nickname}` failed or was lost during the {noun}: \
                 `gcloud compute ssh` exited with status 255"
            ),
            ssh_retry_hint(255, brought_up, Action::Update, nickname).unwrap_or_else(|| {
                format!(
                    "see ssh's message above; the {noun} script may not have started, or may still be running, \
                     so {check_log} to see whether and how far it ran, then {next} once it has stopped"
                )
            }),
        ),
        Some(code) => (
            format!(
                "the {noun} of `{nickname}` did not finish: `gcloud compute ssh` exited with status {code}"
            ),
            format!("see the messages above, {check_log}, then {next}"),
        ),
        None => (
            format!("the {noun} of `{nickname}` was interrupted"),
            format!(
                "the {noun} script may still be running on the instance; {check_log} to see how far it got, \
                 then {next} once it has stopped"
            ),
        ),
    };
    Err::<(), _>(anyhow::anyhow!(message))
        .hint(hint)
        .unwrap_err()
}

/// The error for a run of `script` on `nickname` whose remote output
/// reported a failed step, which the output already showed; `rebooting`
/// says whether the script is rebooting the instance.
pub(crate) fn steps_failed(script: LabScript, nickname: &str, rebooting: bool) -> anyhow::Error {
    let nick = shell_word(nickname);
    let noun = script.noun();
    let next = match script {
        LabScript::Update => format!("rerun `hpds gcp update {nick}`"),
        LabScript::Setup => format!("finish the setup with `hpds gcp update {nick}`"),
    };
    let check_log =
        format!("check {SETUP_LOG} on the instance (connect with `hpds gcp ssh {nick}`)");
    let hint = if rebooting {
        format!("wait a minute or two for it to come back, {check_log}, then {next}")
    } else {
        format!("{check_log}, then {next}")
    };
    let rebooting = if rebooting {
        ", and the script is rebooting the instance"
    } else {
        ""
    };
    Err::<(), _>(anyhow::anyhow!(
        "the {noun} of `{nickname}` did not finish: a step failed on the instance (marked ✗ above){rebooting}"
    ))
    .hint(hint)
    .unwrap_err()
}

/// What gcloud says about a saved instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstanceStatus {
    /// gcloud reported this status (`RUNNING`, `TERMINATED`, ...).
    Reported(String),
    /// The instance does not exist (any more) in the saved zone and
    /// project.
    NotCreated,
    /// gcloud could not say.
    Unavailable(Unavailable),
}

/// Why gcloud could not report an instance's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unavailable {
    /// The first lines of gcloud's complaint, or of the error starting it.
    pub detail: Vec<String>,
    /// Whether gcloud ran, and if not, why.
    pub cause: UnavailableCause,
}

/// Why a status is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnavailableCause {
    /// gcloud ran and failed; the detail is its complaint.
    Reported,
    /// No gcloud executable was found.
    GcloudMissing,
    /// A gcloud executable was found but could not be started (for
    /// example, it is not executable).
    GcloudUnusable,
    /// gcloud ran and its complaint is one hpds recognizes; the detail is
    /// the complaint.
    Recognized(Complaint),
}

impl Unavailable {
    /// gcloud ran and complained with `detail`.
    pub(crate) fn reported(detail: Vec<String>) -> Self {
        Self {
            detail,
            cause: UnavailableCause::Reported,
        }
    }

    /// gcloud could not be found; `error` says why.
    pub(crate) fn gcloud_missing(error: String) -> Self {
        Self {
            detail: vec![error],
            cause: UnavailableCause::GcloudMissing,
        }
    }

    /// gcloud was found but could not be started; `error` says why.
    pub(crate) fn gcloud_unusable(error: String) -> Self {
        Self {
            detail: vec![error],
            cause: UnavailableCause::GcloudUnusable,
        }
    }

    /// Whether gcloud's complaint is about the login: it uses one of the
    /// phrases gcloud's credential errors use. Single words such as `auth`
    /// would also match resource names in other errors.
    fn mentions_credentials(&self) -> bool {
        const PHRASES: [&str; 5] = [
            "gcloud auth login",
            "credentials",
            "reauthentication",
            "access token",
            "auth tokens",
        ];
        self.detail.iter().any(|line| {
            let line = line.to_lowercase();
            PHRASES.iter().any(|phrase| line.contains(phrase))
        })
    }

    /// The complaint gcloud made, when hpds recognizes it.
    pub(crate) fn complaint(&self) -> Option<Complaint> {
        match self.cause {
            UnavailableCause::Recognized(complaint) => Some(complaint),
            UnavailableCause::Reported => Complaint::of(&self.detail),
            UnavailableCause::GcloudMissing | UnavailableCause::GcloudUnusable => None,
        }
    }

    /// The cause this failure shares with others like it, for saying it
    /// once about many instances: a one-line summary and what to do.
    /// `None` when hpds does not recognize the cause.
    pub(crate) fn shared_cause(&self, project: &str) -> Option<(&'static str, String)> {
        let summary = match (self.cause, self.complaint()) {
            (UnavailableCause::GcloudMissing, _) => {
                "the Google Cloud CLI (`gcloud`) could not be found"
            }
            (UnavailableCause::GcloudUnusable, _) => "the gcloud executable could not be started",
            (_, Some(complaint)) => return Some((complaint.meaning(), complaint.hint().into())),
            _ if self.mentions_credentials() => "gcloud's login does not work",
            _ => return None,
        };
        Some((summary, self.hint(project)))
    }

    /// What to do next, for an instance in `project`: install gcloud, check
    /// the gcloud executable, connect to the network a refusal names, log
    /// in again when the complaint is about credentials, or check the saved
    /// project and zone.
    pub(crate) fn hint(&self, project: &str) -> String {
        if let Some(complaint) = self.complaint() {
            format!("{}: {}", complaint.meaning(), complaint.hint())
        } else if self.cause == UnavailableCause::GcloudMissing {
            format!(
                "install the Google Cloud CLI from {INSTALL_URL}, run `gcloud auth login`, then retry"
            )
        } else if self.cause == UnavailableCause::GcloudUnusable {
            format!(
                "check that the gcloud executable runs with `gcloud --version`, or reinstall the Google Cloud CLI from {INSTALL_URL}"
            )
        } else if self.mentions_credentials() {
            LOGIN_HINT.to_string()
        } else {
            format!(
                "check the saved project and zone with `gcloud compute instances list --project {}`",
                shell_word(project)
            )
        }
    }
}

impl InstanceStatus {
    /// The status as `hpds gcp list` shows it: gcloud's own word, or
    /// `NOT_CREATED` or `UNAVAILABLE`.
    pub(crate) fn label(&self) -> &str {
        match self {
            InstanceStatus::Reported(status) => status,
            InstanceStatus::NotCreated => "NOT_CREATED",
            InstanceStatus::Unavailable(_) => "UNAVAILABLE",
        }
    }
}

/// The status in the answer to [`describe_args`]: the status gcloud
/// printed, `NotCreated` when gcloud says the instance was not found, and
/// `Unavailable` (with gcloud's complaint) for any other failure.
pub(crate) fn classify_describe(output: &CommandOutput) -> InstanceStatus {
    if output.success {
        let status = output
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("UNKNOWN");
        return InstanceStatus::Reported(status.to_string());
    }
    if output.stderr.contains("was not found") {
        return InstanceStatus::NotCreated;
    }
    let mut detail = complaint_lines(&output.stderr, DETAIL_LINES);
    if detail.is_empty() {
        detail.push("gcloud failed without saying why".to_string());
    }
    let mut unavailable = Unavailable::reported(detail);
    if let Some(complaint) = Complaint::of(&[&output.stderr]) {
        unavailable.cause = UnavailableCause::Recognized(complaint);
    }
    InstanceStatus::Unavailable(unavailable)
}

/// What an [`Action`] does after checking the instance's status.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadyStep {
    /// The instance is running: go ahead.
    Proceed,
    /// The instance is on its way up: go ahead, after showing this note.
    ProceedWithNote(String),
    /// The instance is stopped or suspended (`status`): offer to bring it
    /// up with `power`, then go ahead.
    OfferStart {
        /// The status gcloud reported.
        status: String,
        /// How to bring it up.
        power: Power,
    },
    /// `hpds gcp start` only: bring the instance up with this power change
    /// without asking.
    PowerOn(Power),
    /// `hpds gcp start` only: the instance is already up or on its way up;
    /// show this line and change nothing.
    AlreadyUp(String),
}

/// Pure decision for `action` on the instance saved as `nickname`, given
/// its `status`. `hpds gcp start` starts a stopped instance and resumes a
/// suspended one without asking, and has nothing to do for one that is up
/// or on its way up; for any other status it lets gcloud decide. The other
/// actions go ahead on a running instance and offer the start or resume
/// when the session can prompt. For every action, an instance that is
/// missing, unreachable, or on its way down, and for `ssh` and `update` one
/// that is stopped while the session cannot prompt, is an error that says
/// what to do next.
pub(crate) fn ready_step(
    action: Action,
    nickname: &str,
    entry: &SavedInstance,
    status: &InstanceStatus,
    can_prompt: bool,
) -> anyhow::Result<ReadyStep> {
    let nick = shell_word(nickname);
    let again = format!("`hpds gcp {} {nick}`", action.subcommand());
    match status {
        InstanceStatus::Reported(status) => match status.as_str() {
            "RUNNING" if action == Action::Start => Ok(ReadyStep::AlreadyUp(format!(
                "`{nickname}` is already RUNNING; nothing to start"
            ))),
            "RUNNING" => Ok(ReadyStep::Proceed),
            "TERMINATED" | "STOPPED" | "SUSPENDED" => {
                let power = if status == "SUSPENDED" {
                    Power::Resume
                } else {
                    Power::Start
                };
                if action == Action::Start {
                    return Ok(ReadyStep::PowerOn(power));
                }
                if can_prompt {
                    return Ok(ReadyStep::OfferStart {
                        status: status.clone(),
                        power,
                    });
                }
                // `hpds gcp start` resumes a suspended instance too.
                Err(anyhow::anyhow!("`{nickname}` ({entry}) is {status}")).hint(format!(
                    "{} it with `hpds gcp start {nick}`, then retry",
                    power.verb()
                ))
            }
            "STOPPING" | "PENDING_STOP" => Err(anyhow::anyhow!(
                "`{nickname}` ({entry}) is {status}"
            ))
            .hint(format!(
                "wait a minute for it to stop, then run {again} again to start it"
            )),
            "SUSPENDING" => Err(anyhow::anyhow!("`{nickname}` ({entry}) is {status}")).hint(
                format!(
                    "wait a minute for it to finish suspending, then run {again} again to resume it"
                ),
            ),
            "STAGING" | "PROVISIONING" if action == Action::Start => {
                Ok(ReadyStep::AlreadyUp(format!(
                    "`{nickname}` is {status}, already on its way up; nothing to start"
                )))
            }
            _ if action == Action::Start => Ok(ReadyStep::PowerOn(Power::Start)),
            _ => Ok(ReadyStep::ProceedWithNote(format!(
                "`{nickname}` is {status}, not RUNNING yet; {} anyway, which can fail until it is up",
                action.gerund()
            ))),
        },
        InstanceStatus::NotCreated => Err(anyhow::anyhow!(
            "`{nickname}` points at {entry}, which does not exist"
        ))
        .hint(format!(
            "forget it with `hpds gcp remove {nick}`, then save the right instance with `hpds gcp add`"
        )),
        InstanceStatus::Unavailable(unavailable) => Err(gcloud::quoted_as(
            format!("could not get the status of `{nickname}` ({entry})"),
            &unavailable.detail,
            unavailable.complaint(),
        ))
        .hint(unavailable.hint(&entry.project)),
    }
}

/// What to do after `gcloud compute instances start|stop|resume` failed
/// for the instance saved as `nickname`. `offered_by` is the command that
/// offered the start or resume, if any.
pub(crate) fn power_failure_hint(
    power: Power,
    nickname: &str,
    offered_by: Option<Action>,
) -> String {
    let nick = shell_word(nickname);
    match (power, offered_by) {
        // There is no `hpds gcp resume`: a command that offered the resume
        // offers it again, and `hpds gcp start` resumes a suspended
        // instance.
        (Power::Resume, Some(action @ (Action::Ssh | Action::Update))) => format!(
            "fix what gcloud reports, then retry with `hpds gcp {} {nick}`, which offers the resume again",
            action.subcommand()
        ),
        (Power::Resume, Some(Action::Start) | None) => {
            format!("fix what gcloud reports, then retry with `hpds gcp start {nick}`")
        }
        (Power::Start | Power::Stop, _) => format!(
            "fix what gcloud reports, then retry with `hpds gcp {} {nick}`",
            power.verb()
        ),
    }
}

/// The hint to show when the ssh session `action` opened to `nickname`
/// ended with `code`, if any. `brought_up` says whether hpds just started
/// or resumed the instance.
pub(crate) fn ssh_retry_hint(
    code: i32,
    brought_up: bool,
    action: Action,
    nickname: &str,
) -> Option<String> {
    // 255 is ssh's own exit code for a connection that failed; right after
    // a start, sshd on the instance is often not listening yet.
    (brought_up && code == 255).then(|| {
        format!(
            "the instance just came up and sshd may still be starting; rerun `hpds gcp {} {}` in a moment",
            action.subcommand(),
            shell_word(nickname)
        )
    })
}

/// The exit code hpds passes on for a child that exited with `code`: the
/// code itself when it fits an exit code and is a failure, else 1.
pub(crate) fn passthrough_code(code: i32) -> u8 {
    u8::try_from(code)
        .ok()
        .filter(|code| *code != 0)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    const NOT_FOUND: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-describe-not-found.stderr");
    const AUTH: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-describe-auth.stderr");

    fn alpha() -> SavedInstance {
        SavedInstance {
            project: "example-lab-analysis".into(),
            zone: "us-west1-b".into(),
            instance: "alpha-workbench".into(),
        }
    }

    fn output(success: bool, stdout: &str, stderr: &str) -> CommandOutput {
        CommandOutput {
            success,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn reported(status: &str) -> InstanceStatus {
        InstanceStatus::Reported(status.into())
    }

    #[test]
    fn describe_asks_only_for_the_status() {
        assert_eq!(
            describe_args(&alpha()),
            [
                "compute",
                "instances",
                "describe",
                "alpha-workbench",
                "--zone",
                "us-west1-b",
                "--project",
                "example-lab-analysis",
                "--format=value(status)",
            ]
        );
    }

    #[test]
    fn power_commands_name_the_instance_zone_and_project() {
        for (power, verb) in [
            (Power::Start, "start"),
            (Power::Stop, "stop"),
            (Power::Resume, "resume"),
        ] {
            assert_eq!(
                power_args(power, &alpha()),
                [
                    "compute",
                    "instances",
                    verb,
                    "alpha-workbench",
                    "--zone",
                    "us-west1-b",
                    "--project",
                    "example-lab-analysis",
                ]
            );
            assert_eq!(power.verb(), verb);
        }
        assert_eq!(Power::Start.past(), "started");
        assert_eq!(Power::Stop.past(), "stopped");
        assert_eq!(Power::Resume.past(), "resumed");
    }

    #[test]
    fn ssh_forwards_the_rstudio_and_code_server_ports() {
        assert_eq!(
            ssh_args(&alpha(), true),
            [
                "compute",
                "ssh",
                "alpha-workbench",
                "--zone",
                "us-west1-b",
                "--project",
                "example-lab-analysis",
                "--",
                "-L",
                "8787:localhost:8787",
                "-L",
                "8080:localhost:8080",
            ]
        );
    }

    #[test]
    fn ssh_without_ports_passes_nothing_to_ssh() {
        assert_eq!(
            ssh_args(&alpha(), false),
            [
                "compute",
                "ssh",
                "alpha-workbench",
                "--zone",
                "us-west1-b",
                "--project",
                "example-lab-analysis",
            ]
        );
    }

    const UPDATE_URL: &str =
        "https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/update.sh";

    #[test]
    fn lab_scripts_share_one_release_path() {
        assert_eq!(script_url("update.sh"), UPDATE_URL);
        assert_eq!(
            script_url("setup.sh"),
            "https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/setup.sh"
        );
    }

    #[test]
    fn the_update_command_pipes_the_update_script_to_bash() {
        assert_eq!(
            script_command(LabScript::Update),
            format!("bash -o pipefail -c 'curl -fsSL {UPDATE_URL} | bash'")
        );
    }

    #[test]
    fn the_setup_command_pipes_the_setup_script_to_bash() {
        assert_eq!(
            script_command(LabScript::Setup),
            "bash -o pipefail -c 'curl -fsSL \
             https://github.com/StanfordHPDS/gcp_setup_script/releases/latest/download/setup.sh | bash'"
        );
    }

    #[test]
    fn scripts_run_over_ssh() {
        for script in [LabScript::Update, LabScript::Setup] {
            assert_eq!(
                script_args(script, &alpha()),
                [
                    "compute".to_string(),
                    "ssh".into(),
                    "alpha-workbench".into(),
                    "--zone".into(),
                    "us-west1-b".into(),
                    "--project".into(),
                    "example-lab-analysis".into(),
                    "--quiet".into(),
                    "--command".into(),
                    script_command(script),
                ]
            );
        }
    }

    #[test]
    fn the_ssh_probe_is_quiet_and_bounded() {
        assert_eq!(
            probe_args(&alpha(), true),
            [
                "compute",
                "ssh",
                "alpha-workbench",
                "--zone",
                "us-west1-b",
                "--project",
                "example-lab-analysis",
                "--quiet",
                "--ssh-flag=-oConnectTimeout=10",
                "--command",
                "cat /proc/sys/kernel/random/boot_id",
            ]
        );
    }

    #[test]
    fn the_log_is_read_quietly_over_ssh() {
        assert_eq!(
            log_args(&alpha()),
            [
                "compute".to_string(),
                "ssh".into(),
                "alpha-workbench".into(),
                "--zone".into(),
                "us-west1-b".into(),
                "--project".into(),
                "example-lab-analysis".into(),
                "--quiet".into(),
                "--command".into(),
                LOG_COMMAND.into(),
            ]
        );
        assert!(LOG_COMMAND.contains(SETUP_LOG), "{LOG_COMMAND}");
        assert!(LOG_COMMAND.ends_with("| tail -n 400"), "{LOG_COMMAND}");
    }

    #[cfg(unix)]
    #[test]
    fn the_log_read_keeps_matching_past_a_nul_byte() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("hpds-setup.log"),
            "hpds setup --profile server: 1 steps. Full log: x\n\
             garbage \0 from a tool\n\
             [1/1] R (rig) \u{2713}\n\
             All 1 steps succeeded.\n",
        )
        .unwrap();
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(LOG_COMMAND)
            .env("HOME", home.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("[1/1] R (rig)"), "stdout was: {stdout:?}");
        assert!(
            stdout.contains("All 1 steps succeeded."),
            "stdout was: {stdout:?}"
        );
    }

    #[test]
    fn an_update_that_cannot_connect_quotes_ssh_and_says_it_did_not_start() {
        let stderr =
            include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-refused.stderr");
        let out = render_error(&probe_failure("alpha", false, stderr), false);
        assert!(
            out.contains("could not connect to `alpha` over ssh, so the update did not start"),
            "out was: {out}"
        );
        assert!(
            out.contains(
                "caused by: ssh: connect to host 203.0.113.10 port 22: Connection refused"
            ),
            "out was: {out}"
        );
        assert!(out.contains("hpds gcp ssh alpha"), "out was: {out}");
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
        let out = render_error(&probe_failure("alpha", true, stderr), false);
        assert!(out.contains("sshd"), "out was: {out}");
        assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
    }

    #[test]
    fn the_ssh_probe_passes_no_openssh_flag_to_plink() {
        assert_eq!(
            probe_args(&alpha(), false),
            [
                "compute",
                "ssh",
                "alpha-workbench",
                "--zone",
                "us-west1-b",
                "--project",
                "example-lab-analysis",
                "--quiet",
                "--command",
                "cat /proc/sys/kernel/random/boot_id",
            ]
        );
    }

    #[test]
    fn a_failed_update_points_at_the_log() {
        let out = render_error(
            &script_failure(LabScript::Update, Some(1), false, "alpha"),
            false,
        );
        assert!(out.contains("did not finish"), "out was: {out}");
        assert!(!out.contains("script failed"), "out was: {out}");
        assert!(out.contains("status 1"), "out was: {out}");
        assert!(
            out.contains("hint: see the messages above, check ~/hpds-setup.log on the instance"),
            "out was: {out}"
        );
        assert!(!out.contains("the full log:"), "out was: {out}");
        assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
    }

    #[test]
    fn a_failed_or_lost_connection_points_at_the_log_of_a_script_that_may_still_run() {
        let out = render_error(
            &script_failure(LabScript::Update, Some(255), false, "alpha"),
            false,
        );
        assert!(out.contains("failed or was lost"), "out was: {out}");
        assert!(!out.contains("could not connect"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("may still be running"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh alpha"), "out was: {out}");
        assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
    }

    #[test]
    fn a_connection_failure_right_after_a_start_suggests_waiting() {
        let out = render_error(
            &script_failure(LabScript::Update, Some(255), true, "alpha"),
            false,
        );
        assert!(out.contains("failed or was lost"), "out was: {out}");
        assert!(out.contains("sshd"), "out was: {out}");
        assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
    }

    #[test]
    fn an_interrupted_update_points_at_the_log() {
        let out = render_error(
            &script_failure(LabScript::Update, None, false, "alpha"),
            false,
        );
        assert!(out.contains("interrupted"), "out was: {out}");
        assert!(out.contains("may still be running"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
    }

    #[test]
    fn setup_failures_name_the_setup_and_finish_it_with_update() {
        for code in [Some(1), Some(255), None] {
            let out = render_error(
                &script_failure(LabScript::Setup, code, false, "gamma"),
                false,
            );
            assert!(out.contains("setup"), "{code:?}: {out}");
            assert!(!out.contains("the update"), "{code:?}: {out}");
            assert!(out.contains("~/hpds-setup.log"), "{code:?}: {out}");
            assert!(
                out.contains("finish the setup with `hpds gcp update gamma`"),
                "{code:?}: {out}"
            );
        }
    }

    #[test]
    fn a_successful_describe_reports_gcloud_status() {
        assert_eq!(
            classify_describe(&output(true, "RUNNING\n", "")),
            reported("RUNNING")
        );
        assert_eq!(
            classify_describe(&output(true, "  TERMINATED  \n", "")),
            reported("TERMINATED")
        );
        assert_eq!(
            classify_describe(&output(true, "\n", "")),
            reported("UNKNOWN")
        );
    }

    #[test]
    fn a_missing_instance_is_not_created() {
        assert_eq!(
            classify_describe(&output(false, "", NOT_FOUND)),
            InstanceStatus::NotCreated
        );
    }

    #[test]
    fn other_failures_are_unavailable_with_gcloud_complaint() {
        let InstanceStatus::Unavailable(unavailable) = classify_describe(&output(false, "", AUTH))
        else {
            panic!("an auth failure must be unavailable");
        };
        assert_eq!(unavailable.cause, UnavailableCause::Reported);
        assert_eq!(
            unavailable.detail,
            [
                "There was a problem refreshing your current auth tokens: Reauthentication failed. \
                 cannot prompt during non-interactive execution.",
                "Please run:",
                "$ gcloud auth login",
            ]
        );
    }

    #[test]
    fn a_silent_failure_still_says_something() {
        let InstanceStatus::Unavailable(unavailable) = classify_describe(&output(false, "", ""))
        else {
            panic!("a failure must be unavailable");
        };
        assert_eq!(unavailable.detail.len(), 1);
        assert!(!unavailable.detail[0].is_empty());
    }

    #[test]
    fn labels_use_gcloud_words_and_two_of_hpds_own() {
        assert_eq!(reported("RUNNING").label(), "RUNNING");
        assert_eq!(InstanceStatus::NotCreated.label(), "NOT_CREATED");
        assert_eq!(
            InstanceStatus::Unavailable(Unavailable::gcloud_missing("x".into())).label(),
            "UNAVAILABLE"
        );
    }

    #[test]
    fn unavailable_hints_fit_the_cause() {
        let auth = Unavailable {
            detail: vec![
                "Your current active account [a] does not have any valid credentials".into(),
            ],
            cause: UnavailableCause::Reported,
        };
        assert!(auth.hint("p").contains("gcloud auth login"));
        let missing = Unavailable::gcloud_missing("could not run `gcloud`".into());
        assert!(missing.hint("p").contains(INSTALL_URL));
        let denied = Unavailable {
            detail: vec!["Required 'compute.instances.get' permission".into()],
            cause: UnavailableCause::Reported,
        };
        let hint = denied.hint("example-lab-analysis");
        assert!(!hint.contains("gcloud auth login"), "hint was: {hint}");
        assert!(
            hint.contains("gcloud compute instances list --project example-lab-analysis"),
            "hint was: {hint}"
        );
    }

    #[test]
    fn a_running_instance_connects() {
        for can_prompt in [true, false] {
            assert_eq!(
                ready_step(
                    Action::Ssh,
                    "alpha",
                    &alpha(),
                    &reported("RUNNING"),
                    can_prompt
                )
                .unwrap(),
                ReadyStep::Proceed
            );
        }
    }

    #[test]
    fn a_stopped_instance_is_offered_a_start_when_it_can_ask() {
        for status in ["TERMINATED", "STOPPED"] {
            assert_eq!(
                ready_step(Action::Ssh, "alpha", &alpha(), &reported(status), true).unwrap(),
                ReadyStep::OfferStart {
                    status: status.into(),
                    power: Power::Start,
                }
            );
        }
        assert_eq!(
            ready_step(Action::Ssh, "alpha", &alpha(), &reported("SUSPENDED"), true).unwrap(),
            ReadyStep::OfferStart {
                status: "SUSPENDED".into(),
                power: Power::Resume,
            }
        );
    }

    #[test]
    fn a_stopped_instance_without_a_prompt_points_at_start() {
        let err = ready_step(
            Action::Ssh,
            "alpha",
            &alpha(),
            &reported("TERMINATED"),
            false,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("TERMINATED"), "out was: {out}");
        assert!(out.contains("hpds gcp start alpha"), "out was: {out}");
    }

    #[test]
    fn a_suspended_instance_without_a_prompt_points_at_start() {
        for action in [Action::Ssh, Action::Update] {
            let err =
                ready_step(action, "alpha", &alpha(), &reported("SUSPENDED"), false).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("SUSPENDED"), "out was: {out}");
            assert!(out.contains("`hpds gcp start alpha`"), "out was: {out}");
            assert!(!out.contains("gcloud compute"), "out was: {out}");
        }
    }

    #[test]
    fn a_starting_instance_connects_with_a_note() {
        for status in ["STAGING", "PROVISIONING"] {
            match ready_step(Action::Ssh, "alpha", &alpha(), &reported(status), false).unwrap() {
                ReadyStep::ProceedWithNote(note) => {
                    assert!(note.contains(status), "note was: {note}");
                    assert!(note.contains("alpha"), "note was: {note}");
                }
                other => panic!("{status}: expected a note, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_stopping_instance_is_an_error() {
        for status in ["STOPPING", "SUSPENDING"] {
            let err =
                ready_step(Action::Ssh, "alpha", &alpha(), &reported(status), true).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains(status), "out was: {out}");
            assert!(out.contains("hint:"), "out was: {out}");
        }
    }

    #[test]
    fn a_missing_instance_points_at_remove() {
        let err = ready_step(
            Action::Ssh,
            "alpha",
            &alpha(),
            &InstanceStatus::NotCreated,
            true,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("alpha-workbench"), "out was: {out}");
        assert!(out.contains("hpds gcp remove alpha"), "out was: {out}");
    }

    #[test]
    fn an_unavailable_status_carries_gcloud_complaint_and_hint() {
        let status = InstanceStatus::Unavailable(Unavailable {
            detail: vec![
                "Your current active account [a] does not have any valid credentials".into(),
            ],
            cause: UnavailableCause::Reported,
        });
        let err = ready_step(Action::Ssh, "alpha", &alpha(), &status, true).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("valid credentials"), "out was: {out}");
        assert!(out.contains("gcloud auth login"), "out was: {out}");
    }

    const VPC_SC: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-describe-vpc-sc.stderr");

    #[test]
    fn a_refused_status_check_explains_the_stanford_network() {
        let output = CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: VPC_SC.into(),
        };
        let status = classify_describe(&output);
        let InstanceStatus::Unavailable(unavailable) = &status else {
            panic!("expected unavailable, got {status:?}");
        };
        assert_eq!(
            unavailable.detail,
            [
                "Could not fetch resource:",
                "- Request is prohibited by organization's policy."
            ]
        );
        let hint = unavailable.hint("example-lab-analysis");
        assert!(hint.contains("Stanford network"), "hint was: {hint}");
        assert!(
            hint.contains("Stanford Full Traffic VPN"),
            "hint was: {hint}"
        );
        let err = ready_step(Action::Start, "alpha", &alpha(), &status, true).unwrap_err();
        let out = render_error(&err, false);
        assert!(
            out.contains(
                "caused by: the Nero projects accept requests only from the Stanford network"
            ),
            "out was: {out}"
        );
        assert!(
            out.contains("hint: connect to the Stanford Full Traffic VPN"),
            "out was: {out}"
        );
    }

    #[test]
    fn a_status_refused_by_its_identifier_alone_explains_the_stanford_network() {
        let output = CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: "ERROR: (gcloud.compute.instances.describe) Could not fetch resource:\n\
                 - Request violates VPC Service Controls. vpcServiceControlsUniqueIdentifier: Ex4mple\n"
                .into(),
        };
        let status = classify_describe(&output);
        let InstanceStatus::Unavailable(unavailable) = &status else {
            panic!("expected unavailable, got {status:?}");
        };
        let hint = unavailable.hint("example-lab-analysis");
        assert!(
            hint.contains("Stanford Full Traffic VPN"),
            "hint was: {hint}"
        );
        let err = ready_step(Action::Ssh, "alpha", &alpha(), &status, true).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("Stanford network"), "out was: {out}");
        assert!(!out.contains("Ex4mple"), "out was: {out}");
    }

    #[test]
    fn a_refused_update_probe_explains_the_stanford_network() {
        let stderr =
            include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-vpc-sc.stderr");
        let out = render_error(&probe_failure("alpha", false, stderr), false);
        assert!(
            out.contains("could not connect to `alpha` over ssh"),
            "out was: {out}"
        );
        assert!(
            out.contains(
                "caused by: the Nero projects accept requests only from the Stanford network"
            ),
            "out was: {out}"
        );
        assert!(
            out.contains("hint: connect to the Stanford Full Traffic VPN"),
            "out was: {out}"
        );
        assert!(
            !out.contains("vpcServiceControlsUniqueIdentifier"),
            "out was: {out}"
        );
    }

    #[test]
    fn a_permission_error_on_an_instance_named_auth_is_not_a_login_problem() {
        let denied = Unavailable::reported(vec![
            "Required 'compute.instances.get' permission for \
             'projects/example-lab-analysis/zones/us-west1-b/instances/auth-box'"
                .into(),
        ]);
        let hint = denied.hint("example-lab-analysis");
        assert!(!hint.contains("gcloud auth login"), "hint was: {hint}");
    }

    #[test]
    fn gcloud_credential_phrases_get_the_login_hint() {
        for line in [
            "Your current active account [a] does not have any valid credentials",
            "There was a problem refreshing your current auth tokens: Reauthentication failed.",
            "Please run: $ gcloud auth login",
            "could not get an access token",
        ] {
            let hint = Unavailable::reported(vec![line.into()]).hint("p");
            assert!(
                hint.contains("gcloud auth login"),
                "{line}: hint was {hint}"
            );
        }
    }

    #[test]
    fn a_gcloud_that_cannot_be_started_gets_a_hint_about_the_executable() {
        let unusable =
            Unavailable::gcloud_unusable("could not run `gcloud`: Permission denied".into());
        let hint = unusable.hint("example-lab-analysis");
        assert!(hint.contains("gcloud --version"), "hint was: {hint}");
        assert!(!hint.contains("project and zone"), "hint was: {hint}");
    }

    #[test]
    fn a_suspending_instance_is_resumed_next_not_started() {
        let err = ready_step(
            Action::Ssh,
            "alpha",
            &alpha(),
            &reported("SUSPENDING"),
            true,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("resume"), "out was: {out}");
        assert!(!out.contains("start it"), "out was: {out}");
    }

    #[test]
    fn a_pending_stop_is_treated_like_stopping() {
        let err = ready_step(
            Action::Ssh,
            "alpha",
            &alpha(),
            &reported("PENDING_STOP"),
            true,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("PENDING_STOP"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn a_failed_start_or_stop_points_at_the_same_command() {
        assert!(power_failure_hint(Power::Start, "alpha", None).contains("`hpds gcp start alpha`"));
        assert!(power_failure_hint(Power::Stop, "alpha", None).contains("`hpds gcp stop alpha`"));
        assert!(
            power_failure_hint(Power::Start, "alpha", Some(Action::Update))
                .contains("`hpds gcp start alpha`")
        );
    }

    #[test]
    fn a_failed_resume_points_at_ssh_not_a_resume_command() {
        let hint = power_failure_hint(Power::Resume, "alpha", Some(Action::Ssh));
        assert!(hint.contains("`hpds gcp ssh alpha`"), "hint was: {hint}");
        assert!(!hint.contains("hpds gcp resume"), "hint was: {hint}");
    }

    #[test]
    fn power_failure_hints_do_not_point_at_a_message_above() {
        for power in [Power::Start, Power::Stop, Power::Resume] {
            for offered_by in [
                None,
                Some(Action::Start),
                Some(Action::Ssh),
                Some(Action::Update),
            ] {
                let hint = power_failure_hint(power, "alpha", offered_by);
                assert!(!hint.contains("message above"), "hint was: {hint}");
                assert!(hint.contains("gcloud reports"), "hint was: {hint}");
            }
        }
    }

    #[test]
    fn a_setup_with_failed_steps_that_reboots_says_to_wait_and_finish_with_update() {
        let out = render_error(&steps_failed(LabScript::Setup, "gamma", true), false);
        assert!(
            out.contains("the setup of `gamma` did not finish"),
            "out was: {out}"
        );
        assert!(out.contains("failed"), "out was: {out}");
        assert!(out.contains("wait a minute or two"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh gamma"), "out was: {out}");
        assert!(
            out.contains("finish the setup with `hpds gcp update gamma`"),
            "out was: {out}"
        );
    }

    #[test]
    fn failed_steps_without_a_reboot_point_at_the_log_and_update() {
        let out = render_error(&steps_failed(LabScript::Setup, "gamma", false), false);
        assert!(out.contains("did not finish"), "out was: {out}");
        assert!(!out.contains("wait a minute"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
        let out = render_error(&steps_failed(LabScript::Update, "alpha", false), false);
        assert!(
            out.contains("the update of `alpha` did not finish"),
            "out was: {out}"
        );
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
    }

    #[test]
    fn start_brings_a_stopped_or_suspended_instance_up_without_asking() {
        for can_prompt in [true, false] {
            for (status, power) in [
                ("TERMINATED", Power::Start),
                ("STOPPED", Power::Start),
                ("SUSPENDED", Power::Resume),
            ] {
                assert_eq!(
                    ready_step(
                        Action::Start,
                        "alpha",
                        &alpha(),
                        &reported(status),
                        can_prompt
                    )
                    .unwrap(),
                    ReadyStep::PowerOn(power),
                    "{status}"
                );
            }
        }
    }

    #[test]
    fn start_of_a_running_or_starting_instance_has_nothing_to_do() {
        for status in ["RUNNING", "STAGING", "PROVISIONING"] {
            match ready_step(Action::Start, "alpha", &alpha(), &reported(status), true).unwrap() {
                ReadyStep::AlreadyUp(line) => {
                    assert!(line.contains(status), "line was: {line}");
                    assert!(line.contains("`alpha`"), "line was: {line}");
                }
                other => panic!("{status}: expected nothing to do, got {other:?}"),
            }
        }
    }

    #[test]
    fn start_of_an_instance_in_another_state_lets_gcloud_decide() {
        assert_eq!(
            ready_step(
                Action::Start,
                "alpha",
                &alpha(),
                &reported("REPAIRING"),
                true
            )
            .unwrap(),
            ReadyStep::PowerOn(Power::Start)
        );
    }

    #[test]
    fn start_hints_name_the_start_command() {
        for status in ["STOPPING", "PENDING_STOP", "SUSPENDING"] {
            let err =
                ready_step(Action::Start, "alpha", &alpha(), &reported(status), true).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("hpds gcp start alpha"), "out was: {out}");
            assert!(!out.contains("hpds gcp ssh"), "out was: {out}");
        }
    }

    #[test]
    fn a_failed_resume_from_start_points_at_start() {
        let hint = power_failure_hint(Power::Resume, "alpha", Some(Action::Start));
        assert!(hint.contains("`hpds gcp start alpha`"), "hint was: {hint}");
        assert!(!hint.contains("offers"), "hint was: {hint}");
    }

    #[test]
    fn a_failed_resume_offered_by_update_points_at_update() {
        let hint = power_failure_hint(Power::Resume, "alpha", Some(Action::Update));
        assert!(hint.contains("`hpds gcp update alpha`"), "hint was: {hint}");
    }

    #[test]
    fn update_hints_name_the_update_command() {
        for status in ["STOPPING", "SUSPENDING"] {
            let err =
                ready_step(Action::Update, "alpha", &alpha(), &reported(status), true).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("hpds gcp update alpha"), "out was: {out}");
            assert!(!out.contains("hpds gcp ssh"), "out was: {out}");
        }
        match ready_step(
            Action::Update,
            "alpha",
            &alpha(),
            &reported("STAGING"),
            true,
        )
        .unwrap()
        {
            ReadyStep::ProceedWithNote(note) => {
                assert!(note.contains("updating anyway"), "note was: {note}");
            }
            other => panic!("expected a note, got {other:?}"),
        }
    }

    #[test]
    fn a_255_right_after_bringing_the_instance_up_suggests_rerunning() {
        let hint = ssh_retry_hint(255, true, Action::Ssh, "alpha").unwrap();
        assert!(hint.contains("hpds gcp ssh alpha"), "hint was: {hint}");
        assert!(hint.contains("sshd"), "hint was: {hint}");
        assert_eq!(ssh_retry_hint(255, false, Action::Ssh, "alpha"), None);
        assert_eq!(ssh_retry_hint(1, true, Action::Ssh, "alpha"), None);
    }

    #[test]
    fn exit_codes_pass_through_when_they_fit() {
        assert_eq!(passthrough_code(3), 3);
        assert_eq!(passthrough_code(255), 255);
        assert_eq!(passthrough_code(0), 1);
        assert_eq!(passthrough_code(256), 1);
        assert_eq!(passthrough_code(-1), 1);
    }
}
