//! `hpds gcp`: the command layer for lab GCP VM instances. It loads and
//! saves the registry, runs the gcloud preflight, asks the questions flags
//! did not answer, and prints the outcome.

use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Subcommand, ValueEnum};

use anyhow::Context;
use rayon::prelude::*;

use crate::gcp::create::{self, MachineChoice, NewInstance, RebootWatch, SetupEnd};
use crate::gcp::gcloud::{self, Gcloud, GcloudState, Pipe};
use crate::gcp::layout;
use crate::gcp::listing::{self, InstanceChoice};
use crate::gcp::output::{self, LineSplitter, RemoteRender, Shown, StderrFilter};
use crate::gcp::registry::{self, Registry, ReplaceStep, SavedInstance};
use crate::gcp::remote::{self, Action, LabScript, Power, ReadyStep};
use crate::gcp::table::{self, StatusRow};
use crate::gcp::verdict::{self, Verdict};
use crate::install::{SystemRunner, shell_word};
use crate::ui::{self, HintExt};

use super::GlobalArgs;

#[derive(Debug, Args)]
pub struct GcpArgs {
    #[command(subcommand)]
    pub command: GcpCommand,
}

#[derive(Debug, Subcommand)]
pub enum GcpCommand {
    /// Create a new lab VM instance and install the lab software on it
    ///
    /// Creates a VM instance with `gcloud compute instances create` from the
    /// lab's recipe (Ubuntu 24.04 LTS; n1-standard-8, with 8 vCPUs and 30 GB
    /// of memory, and a 200 GB disk in us-west1-c unless flags say
    /// otherwise), saves it under a nickname, waits until it accepts ssh
    /// connections, and runs the lab's setup script (`setup.sh` from the
    /// StanfordHPDS/gcp_setup_script releases) on it, showing each of these
    /// as a numbered phase and the script's steps as they finish. It shows
    /// a short summary of the new instance and asks before creating
    /// anything, since the instance is billed until it is stopped or
    /// deleted. Flags answer the matching questions; --yes uses the
    /// defaults for the rest and skips the confirmation, --plan prints the
    /// summary and the full `gcloud` create command and exits without
    /// creating anything, and --verbose also shows the create command
    /// before running it. Outside an interactive terminal, --project,
    /// --instance, and --yes (or --plan) are required. The instance is saved as soon as it exists, so a setup
    /// that does not finish can be finished with `hpds gcp update`. When
    /// the script reboots the instance at the end to finish the system
    /// updates, hpds waits for it to come back and reads the script's log
    /// there to say whether every step succeeded.
    Setup(SetupArgs),
    /// Save a GCP VM instance under a nickname
    ///
    /// Picks a project and one of its VM instances through `gcloud` and
    /// saves them under a nickname. Flags skip the matching prompts: with
    /// --project and --instance the zone is looked up from the project's
    /// instances. With --project, --instance, and --zone nothing is listed
    /// and no nickname is asked for: the nickname is the instance name
    /// unless --name gives another. Otherwise, without --name, hpds asks
    /// for a nickname, offering the instance name. A nickname that is already saved for a
    /// different instance is replaced only after you confirm, or with
    /// --force, and when gcloud is not logged in hpds offers to run `gcloud
    /// auth login`.
    Add(AddArgs),
    /// Forget a saved GCP VM instance
    ///
    /// Removes a nickname from the saved instances. The VM itself is never
    /// touched. Without a nickname, pick one of the saved instances.
    Remove(RemoveArgs),
    /// List saved GCP VM instances with their status
    ///
    /// Shows every saved nickname with its instance, zone, project, and the
    /// status gcloud reports (RUNNING, TERMINATED, ...). NOT_CREATED means
    /// the instance no longer exists; UNAVAILABLE means gcloud could not say,
    /// and the reason is printed after the table. The gcloud login is
    /// checked first: when it does not work, hpds offers to run `gcloud
    /// auth login`, or outside an interactive terminal stops with an error
    /// before listing anything. --format json prints the same rows for
    /// scripts.
    List(ListArgs),
    /// Start a saved GCP VM instance
    ///
    /// Runs `gcloud compute instances start` for a saved nickname, or
    /// `gcloud compute instances resume` when the instance is suspended,
    /// with a spinner while gcloud works; a failure quotes gcloud and says
    /// what to do. An instance that is already running
    /// is left as it is. Without a nickname, pick one of the saved
    /// instances.
    Start(StartArgs),
    /// Stop a saved GCP VM instance
    ///
    /// Runs `gcloud compute instances stop` for a saved nickname, with a
    /// spinner while gcloud works; a failure quotes gcloud and says what to
    /// do. Without a nickname, pick one of the saved
    /// instances. --all stops every saved instance, carries on past
    /// failures, and exits non-zero if any could not be stopped.
    Stop(StopArgs),
    /// Connect to a saved GCP VM instance over ssh
    ///
    /// Runs `gcloud compute ssh` for a saved nickname and forwards local
    /// ports 8787 (RStudio Server) and 8080 (code-server) to the instance,
    /// so they open at http://localhost:8787 and http://localhost:8080.
    /// --no-ports connects without forwarding. A stopped instance is offered
    /// a start first, and a suspended one a resume. hpds exits with ssh's
    /// exit code.
    Ssh(SshArgs),
    /// Update the lab software on a saved GCP VM instance
    ///
    /// Runs the lab's update script (`update.sh` from the
    /// StanfordHPDS/gcp_setup_script releases) on the instance through
    /// `gcloud compute ssh`, showing the script's steps as they finish. The
    /// script's full log is ~/hpds-setup.log on the instance. When the
    /// script reboots the instance to finish the system updates, hpds waits
    /// for it to come back and reads that log to say whether every step
    /// succeeded. When the update instead leaves a reboot pending, hpds
    /// asks whether to reboot now, defaulting to no because a reboot
    /// interrupts anything running on the instance; without a terminal to
    /// ask in, it never reboots. A stopped instance is offered a start
    /// first, and a suspended one a resume. Without a nickname, pick one of
    /// the saved instances.
    Update(UpdateArgs),
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// GCP project id (skips the project picker)
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    pub project: Option<String>,

    /// VM instance name (skips the instance picker)
    #[arg(long, value_name = "INSTANCE", value_parser = NonEmptyStringValueParser::new())]
    pub instance: Option<String>,

    /// Zone of the instance (looked up from the project when omitted)
    #[arg(long, value_name = "ZONE", value_parser = NonEmptyStringValueParser::new())]
    pub zone: Option<String>,

    /// Nickname to save the instance under [default: the instance name]
    #[arg(long, value_name = "NICK")]
    pub name: Option<String>,

    /// Replace an instance already saved under the same nickname without asking
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct SetupArgs {
    /// GCP project id to create the instance in (skips the project picker)
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    pub project: Option<String>,

    /// Name of the new VM instance (skips its question)
    #[arg(long, value_name = "INSTANCE", value_parser = NonEmptyStringValueParser::new())]
    pub instance: Option<String>,

    /// Zone to create the instance in [default: us-west1-c]
    #[arg(long, value_name = "ZONE", value_parser = NonEmptyStringValueParser::new())]
    pub zone: Option<String>,

    /// Machine type [default: n1-standard-8, with 8 vCPUs and 30 GB of memory]
    #[arg(long, value_name = "TYPE", value_parser = NonEmptyStringValueParser::new())]
    pub machine_type: Option<String>,

    /// Boot disk size in GB, from 10 to 65536 [default: 200]
    #[arg(long, value_name = "GB", value_parser = create::parse_disk_size)]
    pub disk_size: Option<u32>,

    /// Nickname to save the instance under [default: the instance name]
    #[arg(long, value_name = "NICK")]
    pub name: Option<String>,

    /// Replace an instance already saved under the same nickname without asking
    #[arg(long)]
    pub force: bool,

    /// Use the defaults for every setting not given and create the instance without asking
    #[arg(short = 'y', long)]
    pub yes: bool,

    /// Print the summary and the create command and exit without creating anything
    #[arg(long)]
    pub plan: bool,
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// Nickname of the saved instance to forget (omit to pick one)
    #[arg(value_name = "NICK")]
    pub nickname: Option<String>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Args)]
pub struct StartArgs {
    /// Nickname of the saved instance to start (omit to pick one)
    #[arg(value_name = "NICK")]
    pub nickname: Option<String>,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    /// Nickname of the saved instance to stop (omit to pick one)
    #[arg(value_name = "NICK")]
    pub nickname: Option<String>,

    /// Stop every saved instance
    #[arg(long, conflicts_with = "nickname")]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct SshArgs {
    /// Nickname of the saved instance to connect to (omit to pick one)
    #[arg(value_name = "NICK")]
    pub nickname: Option<String>,

    /// Connect without forwarding the RStudio Server and code-server ports
    #[arg(long)]
    pub no_ports: bool,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Nickname of the saved instance to update (omit to pick one)
    #[arg(value_name = "NICK")]
    pub nickname: Option<String>,
}

pub fn run(args: GcpArgs, global: &GlobalArgs) -> anyhow::Result<()> {
    match args.command {
        GcpCommand::Setup(args) => setup(args, global.verbose),
        GcpCommand::Add(args) => add(args),
        GcpCommand::Remove(args) => remove(args),
        GcpCommand::List(args) => list(args),
        GcpCommand::Start(args) => start(args),
        GcpCommand::Stop(args) => stop(args),
        GcpCommand::Ssh(args) => ssh(args),
        GcpCommand::Update(args) => update(args),
    }
}

/// How many `gcloud compute instances describe` calls `hpds gcp list` runs
/// at once; each is a separate gcloud process.
const MAX_CONCURRENT_DESCRIBES: usize = 8;

/// `hpds gcp list`: every saved instance with the status gcloud reports.
///
/// The gcloud preflight runs first, so a missing gcloud or a broken login
/// is one error (or, interactively, an offer to log in) rather than a
/// table of unavailable rows. Each instance gcloud still cannot describe
/// is shown as UNAVAILABLE, and a note after the table says why and what
/// to do.
fn list(args: ListArgs) -> anyhow::Result<()> {
    let path = Registry::path()?;
    let saved = Registry::load(&path)?;
    let entries: Vec<(&str, &SavedInstance)> = saved.iter().collect();
    if entries.is_empty() {
        match args.format {
            OutputFormat::Text => {
                ui::println("no GCP instances are saved; save one with `hpds gcp add`");
            }
            OutputFormat::Json => ui::data(&table::render_json(&[])?),
        }
        return Ok(());
    }

    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    // One clear login error beats a table of unavailable rows.
    preflight(&gcloud)?;
    // A dedicated pool caps the gcloud processes running at once.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(MAX_CONCURRENT_DESCRIBES.min(entries.len()))
        .build()
        .context("could not start the status worker threads")
        .hint("re-run `hpds gcp list`; if this keeps happening, report it")?;
    let spinner = ui::spinner(format!(
        "checking the status of {} saved {}",
        entries.len(),
        if entries.len() == 1 {
            "instance"
        } else {
            "instances"
        }
    ));
    // The parallel map preserves input order, so rows stay in registry
    // order.
    let rows: Vec<StatusRow> = pool.install(|| {
        entries
            .par_iter()
            .map(|(nickname, entry)| StatusRow {
                nickname: nickname.to_string(),
                entry: (*entry).clone(),
                status: gcloud.status(entry),
            })
            .collect()
    });
    spinner.finish_and_clear();

    match args.format {
        OutputFormat::Text => ui::println(&table::render_table(&rows, ui::stdout_colors())),
        OutputFormat::Json => ui::data(&table::render_json(&rows)?),
    }
    if let Some(note) = table::unavailable_note(&rows) {
        ui::warn(&note.message);
        ui::hint_line(&note.hint);
    }
    Ok(())
}

/// The nickname named or picked with `prompt` (see
/// [`registry::pick_saved`]) and the entry it points at.
fn saved_entry(
    nickname: Option<&str>,
    prompt: &str,
    usage: &str,
) -> anyhow::Result<(String, SavedInstance)> {
    let saved = Registry::load(&Registry::path()?)?;
    let nickname = registry::pick_saved(&saved, nickname, prompt, usage)?;
    let entry = saved
        .get(&nickname)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no saved GCP instance is named `{nickname}`"))
        .hint("run `hpds gcp list` to see the saved instances")?;
    Ok((nickname, entry))
}

/// Make sure gcloud is installed and logged in, offering a login when the
/// session can prompt.
fn preflight(gcloud: &Gcloud<'_>) -> anyhow::Result<()> {
    gcloud::ensure_ready(gcloud, ui::can_prompt(), ask_login, || login(gcloud)).map(|_| ())
}

/// `hpds gcp start`: start one saved instance, or resume it when it is
/// suspended. An instance that is already up is left as it is.
fn start(args: StartArgs) -> anyhow::Result<()> {
    let (nickname, entry) = saved_entry(
        args.nickname.as_deref(),
        "Instance to start",
        "hpds gcp start <NICK>",
    )?;
    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    preflight(&gcloud)?;
    bring_up(&gcloud, Action::Start, &nickname, &entry).map(|_| ())
}

/// `hpds gcp stop`: stop one saved instance, or every one with `--all`.
fn stop(args: StopArgs) -> anyhow::Result<()> {
    if !args.all {
        let (nickname, entry) = saved_entry(
            args.nickname.as_deref(),
            "Instance to stop",
            "hpds gcp stop <NICK>",
        )?;
        let runner = SystemRunner;
        let gcloud = Gcloud::from_env(&runner);
        preflight(&gcloud)?;
        return change_power(&gcloud, Power::Stop, &nickname, &entry, None);
    }

    let saved = Registry::load(&Registry::path()?)?;
    if saved.is_empty() {
        return Err(anyhow::anyhow!("no GCP instances are saved"))
            .hint("save one with `hpds gcp add`");
    }
    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    preflight(&gcloud)?;
    let mut failed: Vec<(&str, anyhow::Error)> = Vec::new();
    for (nickname, entry) in saved.iter() {
        if let Err(err) = change_power(&gcloud, Power::Stop, nickname, entry, None) {
            failed.push((nickname, err));
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    // Each failure is shown without its hint; the hints come once, below.
    for (_, err) in &failed {
        ui::warn(&without_hint(err));
    }
    let hints: Vec<Option<String>> = failed.iter().map(|(_, err)| ui::hint_of(err)).collect();
    let shared = hints
        .first()
        .cloned()
        .flatten()
        .filter(|first| hints.iter().all(|hint| hint.as_ref() == Some(first)));
    let total = saved.nicknames().len();
    let names: Vec<String> = failed.iter().map(|(name, _)| format!("`{name}`")).collect();
    Err(anyhow::anyhow!(
        "could not stop {} of {total} saved instances: {}",
        failed.len(),
        names.join(", ")
    ))
    .hint(shared.unwrap_or_else(|| {
        "see the messages above, then retry one with `hpds gcp stop <NICK>`".to_string()
    }))
}

/// `err` as [`ui::render_error`] shows it, without the `error:` label and
/// the hint, for a warning about one of several failures.
fn without_hint(err: &anyhow::Error) -> String {
    let rendered = ui::render_error(err, false);
    let lines: Vec<&str> = rendered
        .lines()
        .filter(|line| !line.starts_with("hint:"))
        .collect();
    let text = lines.join("\n");
    text.strip_prefix("error: ").unwrap_or(&text).to_string()
}

/// Run `gcloud compute instances start|stop|resume` for `entry` under a
/// spinner and report the outcome; a failure quotes gcloud's complaint (see
/// [`change_power_captured`]). `offered_by` is the command that offered the
/// change, if any.
fn change_power(
    gcloud: &Gcloud<'_>,
    power: Power,
    nickname: &str,
    entry: &SavedInstance,
    offered_by: Option<Action>,
) -> anyhow::Result<()> {
    let spinner = (!ui::is_quiet()).then(|| {
        ui::spinner(layout::action_text(
            &format!("{} `{nickname}`", power.gerund()),
            Some("gcloud can take a minute"),
            ui::stderr_colors(),
        ))
    });
    let changed = change_power_captured(gcloud, power, nickname, entry, offered_by);
    drop(spinner);
    changed?;
    ui::success(&layout::action_text(
        &format!("{} `{nickname}`", power.past()),
        Some(&format!("{} in {}", entry.instance, entry.zone)),
        ui::stdout_colors(),
    ));
    Ok(())
}

/// `exited with status N`, or `was interrupted` for a process ended by a
/// signal.
fn exit_how(status: &std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exited with status {code}"),
        None => "was interrupted".to_string(),
    }
}

/// Whether a command that needs the instance running goes ahead.
#[derive(Debug, PartialEq, Eq)]
enum Readiness {
    /// The instance is up or on its way up; `brought_up` says whether hpds
    /// just started or resumed it.
    Ready { brought_up: bool },
    /// The user declined to bring the instance up; stop without an error.
    Declined,
}

/// What a command that needs the instance running does after checking
/// its status.
#[derive(Debug, PartialEq, Eq)]
enum Prepared {
    /// The instance is up or on its way up: go ahead.
    Ready,
    /// Bring the instance up with this power change first.
    PowerOn(Power),
    /// The user declined to bring the instance up; stop without an error.
    Declined,
}

/// Check that `entry` is running before `action` works on it, offering a
/// start for a stopped instance and a resume for a suspended one (see
/// [`remote::ready_step`]). Nothing is changed yet: a start or resume the
/// user agreed to, or one `hpds gcp start` makes without asking, comes back
/// as [`Prepared::PowerOn`].
fn prepare(
    gcloud: &Gcloud<'_>,
    action: Action,
    nickname: &str,
    entry: &SavedInstance,
) -> anyhow::Result<Prepared> {
    let step = remote::ready_step(
        action,
        nickname,
        entry,
        &gcloud.status(entry),
        ui::can_prompt(),
    )?;
    match step {
        ReadyStep::Proceed => Ok(Prepared::Ready),
        ReadyStep::ProceedWithNote(note) => {
            ui::warn(&note);
            Ok(Prepared::Ready)
        }
        ReadyStep::OfferStart { status, power } => {
            let question = format!(
                "`{nickname}` is {status}. {} it now?",
                capitalized(power.verb())
            );
            if ui::confirm(&question, true)? {
                Ok(Prepared::PowerOn(power))
            } else {
                ui::println(&format!(
                    "left `{nickname}` {status}; not {}",
                    action.gerund()
                ));
                Ok(Prepared::Declined)
            }
        }
        ReadyStep::PowerOn(power) => Ok(Prepared::PowerOn(power)),
        ReadyStep::AlreadyUp(line) => {
            ui::println(&line);
            Ok(Prepared::Ready)
        }
    }
}

/// Check that `entry` is running before `action` works on it, and bring it
/// up under a spinner when it needs to be (see [`prepare`] and
/// [`change_power`]).
fn bring_up(
    gcloud: &Gcloud<'_>,
    action: Action,
    nickname: &str,
    entry: &SavedInstance,
) -> anyhow::Result<Readiness> {
    match prepare(gcloud, action, nickname, entry)? {
        Prepared::Ready => Ok(Readiness::Ready { brought_up: false }),
        Prepared::PowerOn(power) => {
            change_power(gcloud, power, nickname, entry, Some(action))?;
            Ok(Readiness::Ready { brought_up: true })
        }
        Prepared::Declined => Ok(Readiness::Declined),
    }
}

/// Run `gcloud compute instances start|stop|resume` for `entry` with its
/// output captured, so a spinner never fights gcloud's progress; a failure
/// quotes gcloud's complaint (see [`gcloud::quoted_failure`]). `offered_by`
/// is the command that offered the change, if any.
fn change_power_captured(
    gcloud: &Gcloud<'_>,
    power: Power,
    nickname: &str,
    entry: &SavedInstance,
    offered_by: Option<Action>,
) -> anyhow::Result<()> {
    let args = remote::power_args(power, entry);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (status, output) = gcloud.run_captured(&args)?;
    if status.success() {
        return Ok(());
    }
    let verb = power.verb();
    let headline = format!(
        "could not {verb} `{nickname}`: `gcloud compute instances {verb}` {}",
        exit_how(&status)
    );
    Err(gcloud::quoted_failure(headline, &output.stderr))
        .hint(remote::power_failure_hint(power, nickname, offered_by))
}

/// `hpds gcp ssh`: connect to a saved instance, starting it first when it
/// is stopped and the user agrees, and exit with ssh's exit code.
fn ssh(args: SshArgs) -> anyhow::Result<()> {
    let (nickname, entry) = saved_entry(
        args.nickname.as_deref(),
        "Instance to connect to",
        "hpds gcp ssh <NICK>",
    )?;
    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    preflight(&gcloud)?;
    let brought_up = match bring_up(&gcloud, Action::Ssh, &nickname, &entry)? {
        Readiness::Ready { brought_up } => brought_up,
        Readiness::Declined => return Ok(()),
    };

    let forward_ports = !args.no_ports;
    if forward_ports {
        ui::println(
            "forwarding http://localhost:8787 (RStudio Server) and http://localhost:8080 (code-server)",
        );
    }
    let ssh_args = remote::ssh_args(&entry, forward_ports);
    let ssh_args: Vec<&str> = ssh_args.iter().map(String::as_str).collect();
    let status = gcloud.run_interactive(&ssh_args)?;
    if status.success() {
        return Ok(());
    }
    match status.code() {
        // ssh (or gcloud) has already said what went wrong.
        Some(code) => {
            if let Some(hint) = remote::ssh_retry_hint(code, brought_up, Action::Ssh, &nickname) {
                ui::hint_line(&hint);
            }
            Err(anyhow::Error::new(crate::cli::SilentExit {
                code: remote::passthrough_code(code),
            }))
        }
        None => Err(anyhow::anyhow!("`gcloud compute ssh` was interrupted")).hint(format!(
            "reconnect with `hpds gcp ssh {}`",
            shell_word(&nickname)
        )),
    }
}

/// `hpds gcp update`: run the lab update script on a saved instance over
/// ssh, starting the instance first when it is stopped and the user agrees.
/// Bringing the instance up, when it is needed, and the update are its
/// counted phases. When the update leaves a reboot pending, the user is
/// asked whether to reboot now; a yes adds a reboot phase past the counted
/// ones, since nobody knows it will be needed when the first phase line
/// shows.
fn update(args: UpdateArgs) -> anyhow::Result<()> {
    let (nickname, entry) = saved_entry(
        args.nickname.as_deref(),
        "Instance to update",
        "hpds gcp update <NICK>",
    )?;
    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    preflight(&gcloud)?;
    let power = match prepare(&gcloud, Action::Update, &nickname, &entry)? {
        Prepared::Ready => None,
        Prepared::PowerOn(power) => Some(power),
        Prepared::Declined => return Ok(()),
    };

    // The run's next steps, once its outcome says which still apply. They
    // close the final block, or come just before the error.
    let mut held: Vec<String> = Vec::new();
    // A blank line sets the block or error that closes the run apart from
    // the phases.
    let ran = (|| -> anyhow::Result<()> {
        let power_title = power.map(|power| format!("{} instance", power.verb()));
        let names: Vec<&str> = power_title
            .iter()
            .map(String::as_str)
            .chain([UPDATE_SOFTWARE])
            .collect();
        let phases = Phases::new(&names);
        let watch = ScriptWatch {
            gcloud: &gcloud,
            script: LabScript::Update,
            nickname: &nickname,
            entry: &entry,
            wait: create::ssh_wait(),
        };
        let mut number = 1;
        if let (Some(power), Some(title)) = (power, &power_title) {
            let spinner = phases.spinner(number, title, Some("gcloud can take a minute"));
            let started =
                change_power_captured(&gcloud, power, &nickname, &entry, Some(Action::Update));
            drop(spinner);
            phases.done(number, title, started.is_ok());
            started?;
            number += 1;
        }

        let boot = match probe_before_update(&gcloud, &phases, number, &nickname, &entry) {
            Ok(output) if output.success => verdict::parse_boot_id(&output.stdout),
            Ok(output) => {
                phases.done(number, UPDATE_SOFTWARE, false);
                return Err(remote::probe_failure(
                    &nickname,
                    power.is_some(),
                    &output.stderr,
                ));
            }
            Err(err) => {
                phases.done(number, UPDATE_SOFTWARE, false);
                return Err(err);
            }
        };

        let run = run_lab_script(&gcloud, &phases, number, LabScript::Update, &entry);
        let run = match run {
            Ok(run) => run,
            Err(err) => {
                phases.done(number, UPDATE_SOFTWARE, false);
                return Err(err);
            }
        };
        let tail = UpdateTail {
            watch,
            phases,
            number,
            brought_up: power.is_some(),
        };
        tail.finish(&run, boot.as_deref(), &mut held, ask_to_reboot)
    })();
    if ran.is_err() {
        show_next_steps(&held);
        ui::println("");
    }
    ran
}

/// The answer the reboot offer after an update starts on: no, since a
/// reboot interrupts whatever runs on the instance.
const OFFER_REBOOT_DEFAULT: bool = false;

/// Ask `question`, whether to reboot the instance after an update,
/// starting on [`OFFER_REBOOT_DEFAULT`]. Without a terminal to ask in the
/// answer is no, and Esc answers no too: the update itself has finished.
fn ask_to_reboot(question: &str) -> anyhow::Result<bool> {
    if !ui::can_prompt() {
        return Ok(false);
    }
    ui::confirm_or_decline(question, OFFER_REBOOT_DEFAULT)
}

/// The update phase of `hpds gcp update` once its script has run: phase
/// `number` among `phases`, on the instance `watch` follows. `brought_up`
/// says whether hpds just started or resumed the instance.
struct UpdateTail<'a> {
    watch: ScriptWatch<'a>,
    phases: Phases,
    number: usize,
    brought_up: bool,
}

impl UpdateTail<'_> {
    /// Decide how `run` ended and close the update phase, following a
    /// reboot the script made from the boot `boot` the instance was on, or
    /// offering one it left pending (see [`ScriptWatch::reboot_on_request`],
    /// answered by `ask`), then show the closing block. `held` gets the next
    /// steps that still apply as soon as each outcome is known, so the
    /// caller can show them before an error: those a reboot did are left
    /// out only once the instance came back from a new boot.
    fn finish(
        &self,
        run: &ScriptRun,
        boot: Option<&str>,
        held: &mut Vec<String>,
        ask: impl FnOnce(&str) -> anyhow::Result<bool>,
    ) -> anyhow::Result<()> {
        let UpdateTail {
            watch,
            phases,
            number,
            brought_up,
        } = self;
        let (phases, number) = (phases, *number);
        let nickname = watch.nickname;
        *held = run.next_steps_block(false);
        let end = create::script_outcome(
            LabScript::Update,
            run.status.code(),
            run.reboot,
            *brought_up,
            nickname,
        );
        let end = match end {
            Ok(end) => end,
            Err(err) => {
                phases.done_with(number, UPDATE_SOFTWARE, run.summary.as_deref(), false);
                return Err(err);
            }
        };
        let watched = match (end, boot) {
            (SetupEnd::Finished, _) | (_, None) => false,
            (_, Some(old)) => {
                let verdict = match watch.after_reboot(phases, number, UPDATE_SOFTWARE, run, old) {
                    Ok(verdict) => verdict,
                    Err(err) => {
                        phases.done_with(number, UPDATE_SOFTWARE, run.summary.as_deref(), false);
                        return Err(err);
                    }
                };
                // The instance came back from a new boot: the reboot did
                // the steps that needed one.
                *held = run.next_steps_block(true);
                phases.done_with(
                    number,
                    UPDATE_SOFTWARE,
                    run.detail_after(&verdict),
                    verdict == Verdict::Succeeded,
                );
                if let Some(err) = verdict::verdict_error(LabScript::Update, nickname, &verdict) {
                    return Err(err);
                }
                true
            }
        };
        if !watched {
            // Without a watch, only the output can say how the steps ended.
            if end != SetupEnd::Finished && !run.failed && !run.finished {
                phases.done_with(number, UPDATE_SOFTWARE, run.summary.as_deref(), false);
                return Err(verdict::cut_short_error(LabScript::Update, nickname));
            }
            phases.done_with(number, UPDATE_SOFTWARE, run.summary.as_deref(), !run.failed);
            if run.failed {
                return Err(remote::steps_failed(
                    LabScript::Update,
                    nickname,
                    end != SetupEnd::Finished,
                ));
            }
        }
        // A reboot the run left pending, made only on an explicit yes. Its
        // own phase line says how it went, so the block below repeats
        // nothing about it.
        let asked = end == SetupEnd::Finished
            && watch.reboot_on_request(phases, number + 1, run, boot, ask)?;
        if asked {
            // The instance came back from a new boot.
            *held = run.next_steps_block(true);
        }
        let reboot = if watched {
            Some(BACK_UP)
        } else if end != SetupEnd::Finished {
            Some(REBOOTING)
        } else {
            None
        };
        ui::println("");
        ui::success(&format!("updated `{nickname}`"));
        for row in layout::key_values(&update_rows(nickname, reboot), ui::stdout_colors()) {
            ui::println(&row);
        }
        show_next_steps(held);
        Ok(())
    }
}

/// Show the next steps left for the user on the instance (see
/// [`ScriptRun::next_steps_block`]). Like a failure they show even under
/// `--quiet`.
fn show_next_steps(lines: &[String]) {
    for line in lines {
        ui::report(line);
    }
}

/// The rows under the line saying the instance saved as `nickname` was
/// updated: how its `reboot` went, when it rebooted, how to connect, and
/// where the log is.
fn update_rows(nickname: &str, reboot: Option<&str>) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(reboot) = reboot {
        rows.push(("reboot", reboot.to_string()));
    }
    rows.push(("connect", format!("hpds gcp ssh {}", shell_word(nickname))));
    rows.push((
        "setup log",
        format!("{} on the instance", remote::SETUP_LOG),
    ));
    rows
}

/// Probe `entry` over ssh once before `hpds gcp update` runs its script,
/// announced under phase `number`, to learn whether it accepts ssh
/// and which boot it is on (see [`remote::probe_args`]).
fn probe_before_update(
    gcloud: &Gcloud<'_>,
    phases: &Phases,
    number: usize,
    nickname: &str,
    entry: &SavedInstance,
) -> anyhow::Result<crate::install::CommandOutput> {
    let probe = remote::probe_args(entry, !cfg!(windows));
    let probe: Vec<&str> = probe.iter().map(String::as_str).collect();
    // A plain line, not a spinner: ssh may ask for the key's passphrase.
    phases.pending(number, UPDATE_SOFTWARE, Some("connecting over ssh"));
    gcloud.run(&probe).hint(format!(
        "check that the Google Cloud CLI works with `gcloud --version`, then rerun `hpds gcp update {}`",
        shell_word(nickname)
    ))
}

/// A lab script run on an instance, for following it through the reboot
/// it announced, or one the user asked for once it ended.
struct ScriptWatch<'a> {
    gcloud: &'a Gcloud<'a>,
    script: LabScript,
    nickname: &'a str,
    entry: &'a SavedInstance,
    /// How long to keep probing for the instance's new boot.
    wait: create::SshWait,
}

impl ScriptWatch<'_> {
    /// Wait for the instance to come back from the reboot `run` announced,
    /// probing it over ssh until it answers from a boot other than
    /// `old_boot`, then decide how `run` ended from its output and, unless
    /// that showed a failure or never opened, the setup log on the instance (see
    /// [`verdict::decide`]). The spinner of phase `number`, called `title`,
    /// says what it is waiting for meanwhile. The error says the instance
    /// did not come back in time (see [`create::ssh_wait`]), or that gcloud
    /// could not run.
    fn after_reboot(
        &self,
        phases: &Phases,
        number: usize,
        title: &str,
        run: &ScriptRun,
        old_boot: &str,
    ) -> anyhow::Result<Verdict> {
        let nickname = self.nickname;
        let spinner = phases.spinner(number, title, Some(WAITING_FOR_REBOOT));
        if let Some(attempts) =
            self.wait_for_new_boot(phases, number, title, spinner.as_ref(), old_boot)?
        {
            drop(spinner);
            return Err(verdict::reboot_timeout_error(
                self.script,
                nickname,
                attempts,
                run.failed,
            ));
        }
        if run.failed {
            return Ok(Verdict::Failed(Vec::new()));
        }
        // Without this run's opening line in the output, the last run in
        // the log may be an earlier one.
        if !run.opened {
            drop(spinner);
            return Ok(if run.finished {
                Verdict::Succeeded
            } else {
                Verdict::Unattributed
            });
        }
        if let Some(spinner) = &spinner {
            spinner.set_message(phases.text(number, title, Some("reading the setup log")));
        }
        let log = remote::log_args(self.entry);
        let log: Vec<&str> = log.iter().map(String::as_str).collect();
        let log = match self.gcloud.run(&log) {
            Ok(output) if output.success => verdict::log_verdict(&output.stdout),
            _ => None,
        };
        drop(spinner);
        Ok(verdict::decide(run.failed, run.finished, log))
    }

    /// Probe the instance over ssh until it answers from a boot other than
    /// `old_boot`, updating `spinner`, the spinner of phase `number` called
    /// `title`, with each try. `None` once it has; otherwise how many probes
    /// ran before the wait gave up. The error says gcloud could not run.
    fn wait_for_new_boot(
        &self,
        phases: &Phases,
        number: usize,
        title: &str,
        spinner: Option<&ui::Spinner>,
        old_boot: &str,
    ) -> anyhow::Result<Option<u32>> {
        let wait = self.wait;
        let probe = remote::probe_args(self.entry, !cfg!(windows));
        let probe: Vec<&str> = probe.iter().map(String::as_str).collect();
        let started = std::time::Instant::now();
        let mut attempts = 0;
        loop {
            // The instance takes a while to shut down and start again.
            std::thread::sleep(wait.delay);
            attempts += 1;
            let output = self.gcloud.run(&probe).hint(format!(
                "check that the Google Cloud CLI works with `gcloud --version`, then check on the instance with `hpds gcp ssh {}`",
                shell_word(self.nickname)
            ))?;
            if output.success && verdict::is_new_boot(old_boot, &output.stdout) {
                return Ok(None);
            }
            if !wait.keep_trying(attempts, started.elapsed()) {
                return Ok(Some(attempts));
            }
            if let Some(spinner) = spinner {
                spinner.set_message(phases.text(
                    number,
                    title,
                    Some(&format!(
                        "{WAITING_FOR_REBOOT}, try {} of {}",
                        attempts + 1,
                        wait.attempts
                    )),
                ));
            }
        }
    }

    /// Offer to reboot the instance when `run`, which finished without a
    /// reboot of its own, left one pending to finish the system updates,
    /// and reboot it only when `ask` answers yes to the question. The
    /// reboot is phase `number`, past the counted ones, and is watched
    /// until the instance answers from a boot other than `old_boot`. Without
    /// a known boot a reboot could not be confirmed, so none is offered.
    /// `true` once the instance came back from the reboot; `false` when
    /// none was pending, offered, or wanted. The error says the instance
    /// refused the reboot, did not come back in time, or that gcloud could
    /// not run.
    fn reboot_on_request(
        &self,
        phases: &Phases,
        number: usize,
        run: &ScriptRun,
        old_boot: Option<&str>,
        ask: impl FnOnce(&str) -> anyhow::Result<bool>,
    ) -> anyhow::Result<bool> {
        let nickname = self.nickname;
        let pending = run
            .next_steps
            .iter()
            .any(|item| output::reboot_pending(item));
        let Some(old_boot) = old_boot.filter(|_| pending && !run.failed) else {
            return Ok(false);
        };
        if !ask(&format!(
            "Reboot `{nickname}` now to finish the system updates?"
        ))? {
            return Ok(false);
        }
        // A plain line, not a spinner: ssh may ask for the key's passphrase.
        phases.pending(number, REBOOT, Some("connecting over ssh"));
        let args = remote::reboot_args(self.entry, !cfg!(windows));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let sent = self.gcloud.run(&args).hint(format!(
            "check that the Google Cloud CLI works with `gcloud --version`, then connect with `hpds gcp ssh {}` and run `sudo reboot` there",
            shell_word(nickname)
        ));
        let sent = match sent {
            Ok(sent) => sent,
            Err(err) => {
                phases.done(number, REBOOT, false);
                return Err(err);
            }
        };
        // The instance closing the connection as it goes down is expected;
        // anything else it said means the reboot did not start.
        let mut filter = output::StderrFilter::default();
        let mut complaint = filter.feed(sent.stderr.as_bytes());
        complaint.extend(filter.finish());
        if !sent.success && !complaint.is_empty() {
            phases.done(number, REBOOT, false);
            return Err(remote::reboot_failure(nickname, &complaint, &sent.stderr));
        }
        let spinner = phases.spinner(number, REBOOT, Some(WAITING_FOR_REBOOT));
        let late = self.wait_for_new_boot(phases, number, REBOOT, spinner.as_ref(), old_boot);
        drop(spinner);
        match late {
            Ok(None) => {
                phases.done_with(number, REBOOT, Some(BACK_UP), true);
                Ok(true)
            }
            Ok(Some(attempts)) => {
                phases.done(number, REBOOT, false);
                Err(verdict::requested_reboot_timeout_error(nickname, attempts))
            }
            Err(err) => {
                phases.done(number, REBOOT, false);
                Err(err)
            }
        }
    }
}

/// The detail of a reboot phase while it waits for the instance's new
/// boot.
const WAITING_FOR_REBOOT: &str = "waiting for the reboot";

/// The detail of a reboot phase once the instance answered from its new
/// boot.
const BACK_UP: &str = "back up";

/// The title of the phase that runs the lab setup script.
const INSTALL_SOFTWARE: &str = "install software";

/// The title of the phase that runs the lab update script.
const UPDATE_SOFTWARE: &str = "update software";

/// The phases of `hpds gcp setup` or `hpds gcp update` (see [`layout`]):
/// a spinner while a phase runs, showing `n/N name  detail` beside its
/// frame, then the phase's `✓`/`✗` line in the same columns. A finished
/// phase's line is human output, hidden by `--quiet` like the spinner; a
/// failed phase's line always shows.
#[derive(Clone, Copy)]
struct Phases {
    columns: layout::Columns,
    quiet: bool,
    /// Whether stdout, where finished lines go, is styled.
    use_color: bool,
    /// Whether stderr, where spinners draw, is styled.
    spinner_color: bool,
}

impl Phases {
    /// The phases called `names`, styled as stdout and stderr allow.
    fn new(names: &[&str]) -> Self {
        Phases {
            columns: layout::Columns::new(names),
            quiet: ui::is_quiet(),
            use_color: ui::stdout_colors(),
            spinner_color: ui::stderr_colors(),
        }
    }

    /// The text beside the spinner of phase `number` while it runs.
    fn text(&self, number: usize, title: &str, detail: Option<&str>) -> String {
        layout::phase_text(self.columns, number, title, detail, self.spinner_color)
    }

    /// A spinner marking phase `number` while it runs, unless `--quiet`.
    fn spinner(&self, number: usize, title: &str, detail: Option<&str>) -> Option<ui::Spinner> {
        (!self.quiet).then(|| ui::spinner(self.text(number, title, detail)))
    }

    /// A line for phase `number` with a blank mark column: a header over
    /// the phase's child lines, with a note printed before its spinner can
    /// start, if any.
    fn pending(&self, number: usize, title: &str, detail: Option<&str>) {
        ui::println(&layout::pending_line(
            self.columns,
            number,
            title,
            detail,
            self.use_color,
        ));
    }

    /// Close phase `number` with its `✓` (when `ok`) or `✗` line.
    fn done(&self, number: usize, title: &str, ok: bool) {
        self.done_with(number, title, None, ok);
    }

    /// Close phase `number` with its `✓` (when `ok`) or `✗` line, followed
    /// by a short `detail`.
    fn done_with(&self, number: usize, title: &str, detail: Option<&str>, ok: bool) {
        let line = layout::phase_line(self.columns, number, title, detail, ok, self.use_color);
        if ok {
            ui::println(&line);
        } else {
            ui::report(&line);
        }
    }
}

/// The spinner beside a lab script's phase. It starts only once the
/// remote output begins, so it never draws over a prompt ssh shows first,
/// such as a passphrase prompt for the ssh key.
struct LabSpinner {
    phases: Phases,
    number: usize,
    title: &'static str,
    spinner: Option<ui::Spinner>,
}

impl LabSpinner {
    /// A spinner for phase `number`, called `title`, drawn unless the
    /// phases are quiet.
    fn new(phases: Phases, number: usize, title: &'static str) -> Self {
        LabSpinner {
            phases,
            number,
            title,
            spinner: None,
        }
    }

    /// Show `progress` as the phase's detail, starting the spinner if
    /// needed.
    fn update(&mut self, progress: &str) {
        if self.phases.quiet {
            return;
        }
        let message = self.phases.text(self.number, self.title, Some(progress));
        match &self.spinner {
            Some(spinner) => spinner.set_message(message),
            None => self.spinner = Some(ui::spinner(message)),
        }
    }
}

/// Show one re-rendered line of the remote output: an essential line
/// always, any other line unless `--quiet`.
fn show_remote(shown: Shown) {
    if shown.essential {
        ui::report(&shown.text);
    } else {
        ui::println(&shown.text);
    }
}

/// How a run of a lab script went.
struct ScriptRun {
    /// The exit status of its `gcloud compute ssh`.
    status: std::process::ExitStatus,
    /// Whether the remote output reported a failed step.
    failed: bool,
    /// Whether the run's opening line appeared in its output.
    opened: bool,
    /// Whether the run reported its end: a zero exit status, or the
    /// closing tally in its output.
    finished: bool,
    /// Whether the remote output announced a reboot.
    reboot: bool,
    /// How many steps ended and failed, once the run's opening line
    /// arrived (see [`RemoteRender::summary`]).
    summary: Option<String>,
    /// The items of the run's `Next steps:` lists, held until the run's
    /// outcome is known (see [`ScriptRun::next_steps_block`]).
    next_steps: Vec<String>,
}

impl ScriptRun {
    /// The run's next steps as lines to show, leaving out those a reboot
    /// did when `rebooted` (see [`output::next_steps_block`]).
    fn next_steps_block(&self, rebooted: bool) -> Vec<String> {
        output::next_steps_block(&self.next_steps, rebooted, ui::stdout_colors())
    }

    /// The detail of the phase line that closes this run once `verdict`
    /// decided how it ended: when the output was cut before it said and
    /// the log decided, that the log was read; otherwise the step counts
    /// from the output.
    fn detail_after(&self, verdict: &Verdict) -> Option<&str> {
        let cut = !self.finished && !self.failed;
        match verdict {
            Verdict::Succeeded | Verdict::Failed(_) if cut => Some("checked in the setup log"),
            _ => self.summary.as_deref(),
        }
    }
}

/// Run `script` on `entry` over ssh as phase `number`, re-rendering its
/// output line by line under the phase (see [`RemoteRender`]) while a
/// spinner shows how many steps have ended, and passing on gcloud's stderr
/// without its own chatter (see [`StderrFilter`]). The phase's closing line
/// is left to the caller, which knows how the run ended. No terminal is
/// allocated on the instance, so a dropped connection does not stop the
/// script there.
fn run_lab_script(
    gcloud: &Gcloud<'_>,
    phases: &Phases,
    number: usize,
    script: LabScript,
    entry: &SavedInstance,
) -> anyhow::Result<ScriptRun> {
    let title = match script {
        LabScript::Setup => INSTALL_SOFTWARE,
        LabScript::Update => UPDATE_SOFTWARE,
    };
    let mut render = RemoteRender::new("starting", phases.use_color);
    let mut spinner = LabSpinner::new(*phases, number, title);
    let mut lines = LineSplitter::default();
    let mut complaints = StderrFilter::default();
    let mut watch = RebootWatch::default();
    let args = remote::script_args(script, entry);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let status = gcloud.run_watching(&args, |pipe, chunk| match pipe {
        Pipe::Stdout => {
            watch.feed(chunk);
            for line in lines.feed(chunk) {
                render.line(&line).into_iter().for_each(show_remote);
            }
            spinner.update(&render.progress());
        }
        Pipe::Stderr => {
            for line in complaints.feed(chunk) {
                ui::child_stderr(&line);
            }
        }
    })?;
    if let Some(line) = lines.finish() {
        render.line(&line).into_iter().for_each(show_remote);
    }
    if let Some(line) = complaints.finish() {
        ui::child_stderr(&line);
    }
    drop(spinner);
    Ok(ScriptRun {
        status,
        failed: render.failed(),
        opened: render.opened(),
        finished: status.success() || render.tallied(),
        reboot: watch.seen(),
        summary: render.summary(),
        next_steps: render.next_steps().to_vec(),
    })
}

/// `hpds gcp setup`: resolve the new instance's settings from flags and
/// prompts, show a summary of the instance and confirm, create the
/// instance, save it, wait for ssh, and run the lab setup script on it.
/// The full create command is shown with `--plan`, or with `verbose`.
///
/// Nothing is saved until the instance exists. Once it does it is saved
/// right away, so when a later step fails the error can point at `hpds gcp
/// update` (which runs the same server setup) and `hpds gcp ssh`.
fn setup(args: SetupArgs, verbose: bool) -> anyhow::Result<()> {
    let path = Registry::path()?;
    // Fail on an unusable registry before any gcloud call; it is read
    // again before creating and before saving.
    Registry::load(&path)?;
    let project_flag = args
        .project
        .map(|value| registry::validate_field("--project", &value))
        .transpose()?;
    let instance_flag = args
        .instance
        .map(|value| create::validate_instance_name("--instance", &value))
        .transpose()?;
    let zone_flag = args
        .zone
        .map(|value| create::validate_zone("--zone", &value))
        .transpose()?;
    let machine_type_flag = args
        .machine_type
        .map(|value| create::validate_machine_type("--machine-type", &value))
        .transpose()?;
    let name_flag = args
        .name
        .as_deref()
        .map(registry::validate_nickname)
        .transpose()?;
    let can_prompt = ui::can_prompt();
    if !can_prompt
        && let Some(err) = create::missing_answers(
            project_flag.is_some(),
            instance_flag.is_some(),
            args.yes,
            args.plan,
        )
    {
        return Err(err);
    }

    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    // A plan creates nothing, so it needs gcloud only to list projects.
    if !args.plan || project_flag.is_none() {
        preflight(&gcloud)?;
    }
    // --yes takes the defaults; otherwise a session that can prompt asks,
    // offering them.
    let ask = can_prompt && !args.yes;
    let suggested = ask
        && (zone_flag.is_none()
            || machine_type_flag.is_none()
            || args.disk_size.is_none()
            || name_flag.is_none());
    let project = match project_flag {
        Some(project) => project,
        None => pick_project(&gcloud, Some(create::PROJECT_EXPLANATION))?,
    };
    // Only once the project is known, so a failed or empty project listing
    // is not announced as the start of the questions; the project picker
    // has its own explanation.
    if let Some(intro) = setup_intro(instance_flag.is_none(), suggested) {
        ui::println(intro);
    }
    let instance = match instance_flag {
        Some(instance) => instance,
        None => ask_until_valid(
            "Instance name",
            None,
            create::INSTANCE_NAME_EXPLANATION,
            Some(create::INSTANCE_NAME_RULES),
            |raw| create::validate_instance_name("the instance name", raw),
        )?,
    };
    let zone = match zone_flag {
        Some(zone) => zone,
        None if ask => ask_until_valid(
            "Zone",
            Some(create::DEFAULT_ZONE),
            create::ZONE_EXPLANATION,
            Some(create::ZONE_GUIDANCE),
            |raw| create::validate_zone("the zone", raw),
        )?,
        None => create::DEFAULT_ZONE.to_string(),
    };
    let machine_type = match machine_type_flag {
        Some(machine_type) => machine_type,
        None if ask => ask_machine_type(&zone)?,
        None => create::DEFAULT_MACHINE_TYPE.to_string(),
    };
    let disk_size_gb = match args.disk_size {
        Some(size) => size,
        None if ask => ask_until_valid(
            "Disk size in GB",
            Some(&create::DEFAULT_DISK_SIZE_GB.to_string()),
            create::DISK_SIZE_EXPLANATION,
            // The warning already gives the allowed range.
            None,
            |raw| {
                create::parse_disk_size(raw)
                    .map_err(|reason| anyhow::anyhow!("the disk size {:?} {reason}", raw.trim()))
            },
        )?,
        None => create::DEFAULT_DISK_SIZE_GB,
    };
    // A valid instance name is always a valid nickname.
    let nickname = match name_flag {
        Some(name) => name,
        None if ask => ask_until_valid(
            "Nickname",
            Some(&instance),
            create::NICKNAME_EXPLANATION,
            Some(create::NICKNAME_GUIDANCE),
            registry::validate_nickname,
        )?,
        None => instance.clone(),
    };

    let new = NewInstance {
        project,
        zone,
        instance,
        machine_type,
        disk_size_gb,
    };
    let entry = new.saved();
    let create_args = create::create_args(&new);
    if args.plan {
        // The plan is what was asked for, so --quiet does not hide it.
        show_plan(&new, &nickname, Some(&create_args), ui::data);
        ui::data(
            "--plan: nothing was created; run the same command without --plan to create it, \
             adding --yes when it runs outside an interactive terminal",
        );
        return Ok(());
    }

    let replace_approved = match approve_nickname(&path, &nickname, &entry, args.force, can_prompt)?
    {
        Some(approved) => approved,
        None => return Ok(()),
    };
    // The confirmation needs the plan on screen, even under --quiet.
    let print: fn(&str) = if args.yes { ui::println } else { ui::data };
    show_plan(&new, &nickname, verbose.then_some(&create_args[..]), print);
    if !args.yes && !ui::confirm("Create this instance now?", true)? {
        ui::println("nothing was created");
        return Ok(());
    }

    // Recovery guidance for a Ctrl-C mid-create, so --quiet does not hide it.
    ui::data(&create::interrupt_note(
        &new,
        &nickname,
        ui::stdout_colors(),
    ));
    // The phases stand apart from the summary above and from the block or
    // error that closes the run.
    ui::println("");
    // The lab script's next steps, once the reboot's outcome says which
    // still apply. They close the final block, or come just before the
    // error.
    let mut held: Vec<String> = Vec::new();
    let ran = (|| -> anyhow::Result<()> {
        let phases = Phases::new(&[CREATE_INSTANCE, WAIT_FOR_SSH, INSTALL_SOFTWARE, REBOOT]);
        let spinner = phases.spinner(1, CREATE_INSTANCE, Some(&new.instance));
        let create_refs: Vec<&str> = create_args.iter().map(String::as_str).collect();
        let created = gcloud.run_captured(&create_refs);
        drop(spinner);
        let (status, create_output) = match created {
            Ok(created) => created,
            Err(err) => {
                phases.done(1, CREATE_INSTANCE, false);
                return Err(err);
            }
        };
        if !status.success() {
            phases.done(1, CREATE_INSTANCE, false);
            return Err(create::create_failure(
                &new,
                status.code(),
                &create_output.stderr,
            ));
        }
        let saved = save_new_instance(&path, &nickname, &entry, replace_approved);
        let created = if nickname == new.instance {
            format!("saved as {nickname}")
        } else {
            format!("{}, saved as {nickname}", new.instance)
        };
        phases.done_with(
            1,
            CREATE_INSTANCE,
            saved.is_ok().then_some(created.as_str()),
            saved.is_ok(),
        );
        saved?;

        let boot = wait_for_ssh(&gcloud, &phases, &nickname, &entry)?;
        // A header, so the remote steps below read as this phase's.
        phases.pending(3, INSTALL_SOFTWARE, None);
        let run = match run_lab_script(&gcloud, &phases, 3, LabScript::Setup, &entry) {
            Ok(run) => run,
            Err(err) => {
                phases.done(3, INSTALL_SOFTWARE, false);
                return Err(err);
            }
        };
        held = run.next_steps_block(false);
        let end = match create::setup_outcome(run.status.code(), run.reboot, &nickname) {
            Ok(end) => end,
            Err(err) => {
                phases.done_with(3, INSTALL_SOFTWARE, run.summary.as_deref(), false);
                return Err(err);
            }
        };
        // When the reboot cut the output before it said how the steps ended,
        // only the log can tell, so the phase closes once it has been read.
        let cut = end == SetupEnd::Rebooting && !run.finished && !run.failed;
        if !cut {
            phases.done_with(3, INSTALL_SOFTWARE, run.summary.as_deref(), !run.failed);
        }
        let Some(old_boot) = boot.filter(|_| end != SetupEnd::Finished) else {
            if cut {
                // Without a watch there is no log to read.
                phases.done_with(3, INSTALL_SOFTWARE, run.summary.as_deref(), false);
                phases.done_with(4, REBOOT, Some(REBOOTING), true);
                return Err(verdict::cut_short_error(LabScript::Setup, &nickname));
            }
            reboot_phase(&phases, 4, end);
            // The failed steps are on screen already; the error says how to finish.
            if run.failed {
                return Err(remote::steps_failed(
                    LabScript::Setup,
                    &nickname,
                    end != SetupEnd::Finished,
                ));
            }
            // Unless the run finished, the instance is still rebooting.
            let state = if end == SetupEnd::Finished {
                "is ready"
            } else {
                "is set up"
            };
            say_ready(&nickname, state, &held);
            return Ok(());
        };

        let watch = ScriptWatch {
            gcloud: &gcloud,
            script: LabScript::Setup,
            nickname: &nickname,
            entry: &entry,
            wait: create::ssh_wait(),
        };
        let verdict = match watch.after_reboot(&phases, 4, REBOOT, &run, &old_boot) {
            Ok(verdict) => verdict,
            Err(err) => {
                if cut {
                    phases.done_with(3, INSTALL_SOFTWARE, run.summary.as_deref(), false);
                }
                phases.done(4, REBOOT, false);
                return Err(err);
            }
        };
        // The instance came back from a new boot: the reboot did the steps
        // that needed one.
        held = run.next_steps_block(true);
        if cut {
            phases.done_with(
                3,
                INSTALL_SOFTWARE,
                run.detail_after(&verdict),
                verdict == Verdict::Succeeded,
            );
        }
        phases.done_with(4, REBOOT, Some(BACK_UP), true);
        if let Some(err) = verdict::verdict_error(LabScript::Setup, &nickname, &verdict) {
            return Err(err);
        }
        say_ready(&nickname, "is ready", &held);
        Ok(())
    })();
    if ran.is_err() {
        show_next_steps(&held);
        ui::println("");
    }
    ran
}

/// Say, after a blank line, that the instance saved as `nickname` is in
/// `state` (`is ready`, or `is set up` while it still reboots), then list
/// how to reach it in aligned rows (see [`ready_rows`]), and last the
/// `next_steps` left on the instance (see [`show_next_steps`]).
fn say_ready(nickname: &str, state: &str, next_steps: &[String]) {
    ui::println("");
    ui::success(&format!("`{nickname}` {state}"));
    for row in layout::key_values(&ready_rows(nickname), ui::stdout_colors()) {
        ui::println(&row);
    }
    show_next_steps(next_steps);
}

/// The rows under the line saying the new instance saved as `nickname` is
/// ready: where RStudio Server and code-server open once `hpds gcp ssh`
/// forwards their ports, how to connect and stop it, and where the log is.
fn ready_rows(nickname: &str) -> Vec<(&'static str, String)> {
    let nick = shell_word(nickname);
    vec![
        ("RStudio", "http://localhost:8787".to_string()),
        ("code-server", "http://localhost:8080".to_string()),
        ("connect", format!("hpds gcp ssh {nick}")),
        ("stop", format!("hpds gcp stop {nick}")),
        (
            "setup log",
            format!("{} on the instance", remote::SETUP_LOG),
        ),
    ]
}

/// The detail of the reboot phase while the instance is still rebooting.
const REBOOTING: &str = "rebooting, give it a minute";

/// The title of the phase that follows the reboot the setup script makes
/// when the system updates need one.
const REBOOT: &str = "reboot";

/// The title of the phase that creates the instance.
const CREATE_INSTANCE: &str = "create instance";

/// Report phase `number` of `hpds gcp setup`, the reboot the setup script
/// makes when the system updates need one, from how the script's run
/// `end`ed, when the reboot is not watched: none was needed, or the
/// instance's boot could not be told apart.
fn reboot_phase(phases: &Phases, number: usize, end: SetupEnd) {
    let detail = match end {
        SetupEnd::Finished => "not needed",
        SetupEnd::FinishedRebooting | SetupEnd::Rebooting => REBOOTING,
    };
    phases.done_with(number, REBOOT, Some(detail), true);
}

/// The line that opens `hpds gcp setup`'s questions after the project is
/// known, if any will be asked: `instance` says whether the instance name
/// will be asked, and `suggested` whether any question offering a
/// suggestion will be.
fn setup_intro(instance: bool, suggested: bool) -> Option<&'static str> {
    if suggested {
        Some(
            "A few questions about the new instance. Press Enter to keep each suggested answer, or edit it.",
        )
    } else if instance {
        Some("A few questions about the new instance.")
    } else {
        None
    }
}

/// Ask `prompt` until `check` accepts the answer (see [`keep_asking`]).
fn ask_until_valid<T>(
    prompt: &str,
    suggestion: Option<&str>,
    explanation: &str,
    guidance: Option<&str>,
    check: impl Fn(&str) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    keep_asking(
        prompt,
        suggestion,
        explanation,
        guidance,
        check,
        ui::text_explained,
    )
}

/// Ask `prompt` through `ask` until `check` accepts the answer.
/// `explanation` is printed above the question the first time it is
/// asked; the answer starts as `suggestion`, if any, and a re-asked
/// question starts as [`next_prefill`] says.
///
/// Each refused answer gets a warning with what was wrong, then
/// `guidance`, when given, as a hint worded for the prompt. The checks are
/// shared with the flags, whose hints name a flag to pass, so their hints
/// are not shown here.
fn keep_asking<T>(
    prompt: &str,
    suggestion: Option<&str>,
    explanation: &str,
    guidance: Option<&str>,
    check: impl Fn(&str) -> anyhow::Result<T>,
    mut ask: impl FnMut(&str, Option<&str>, Option<&str>) -> anyhow::Result<String>,
) -> anyhow::Result<T> {
    let mut prefill = suggestion.map(str::to_string);
    let mut explanation = Some(explanation);
    loop {
        let answer = ask(prompt, prefill.as_deref(), explanation.take())?;
        match check(&answer) {
            Ok(value) => return Ok(value),
            Err(err) => {
                ui::warn(&format!("{err:#}"));
                if let Some(guidance) = guidance {
                    ui::hint_line(guidance);
                }
                prefill = next_prefill(suggestion, &answer);
            }
        }
    }
}

/// What a re-asked question starts with after `rejected` was refused: the
/// `suggestion` again when the answer was left empty, otherwise the refused
/// answer as typed, to fix in place.
fn next_prefill(suggestion: Option<&str>, rejected: &str) -> Option<String> {
    if rejected.trim().is_empty() {
        suggestion.map(str::to_string)
    } else {
        Some(rejected.to_string())
    }
}

/// Pick the machine type from the known ones, the default first, or type
/// another, which is asked until it passes the machine type check; a
/// refused one is told how to list the types in `zone`.
fn ask_machine_type(zone: &str) -> anyhow::Result<String> {
    let choice = ui::select_explained(
        "Machine type",
        create::machine_type_choices(),
        create::MACHINE_TYPE_EXPLANATION,
    )?;
    match choice {
        MachineChoice::Known(known) => Ok(known.name.to_string()),
        MachineChoice::Other => ask_until_valid(
            "Machine type",
            None,
            create::OTHER_MACHINE_TYPE_EXPLANATION,
            Some(&create::machine_type_guidance(zone)),
            |raw| create::validate_machine_type("the machine type", raw),
        ),
    }
}

/// Print a summary of what `hpds gcp setup` is about to create with
/// `print`, followed by the create command when `create_args` is given.
fn show_plan(new: &NewInstance, nickname: &str, create_args: Option<&[String]>, print: fn(&str)) {
    print(&create::plan_summary(new, nickname, ui::stdout_colors()));
    if let Some(create_args) = create_args {
        print(&create::render_command(create_args));
    }
}

/// Check, before anything is created, that `nickname` can be saved for
/// `entry`: free, already pointing at `entry`, or replaceable (with
/// `--force`, or after the user agrees). `Some(true)` means replacing was
/// approved, `Some(false)` that nothing needed replacing, and `None` that
/// the user declined, so nothing is created.
fn approve_nickname(
    path: &std::path::Path,
    nickname: &str,
    entry: &SavedInstance,
    force: bool,
    can_prompt: bool,
) -> anyhow::Result<Option<bool>> {
    let saved = Registry::load(path)?;
    let Some(existing) = saved.get(nickname).filter(|existing| *existing != entry) else {
        return Ok(Some(false));
    };
    match registry::replace_step(force, can_prompt) {
        ReplaceStep::Replace => Ok(Some(true)),
        ReplaceStep::Refuse => Err(registry::nickname_taken_error(nickname, existing)),
        ReplaceStep::Ask => {
            let question = format!(
                "`{nickname}` is already saved ({existing}). Save the new instance under it instead?"
            );
            if ui::confirm(&question, false)? {
                Ok(Some(true))
            } else {
                ui::println(&format!(
                    "kept the saved `{nickname}`; nothing was created. Choose another nickname with --name"
                ));
                Ok(None)
            }
        }
    }
}

/// Save the just-created `entry` as `nickname`, reading the registry again
/// so entries saved meanwhile are kept. A nickname taken meanwhile by
/// another instance is replaced only when `replace_approved`. Any failure
/// says that the instance exists and how to save it by hand, after the
/// failure's own advice (such as how to fix an unreadable registry).
fn save_new_instance(
    path: &std::path::Path,
    nickname: &str,
    entry: &SavedInstance,
    replace_approved: bool,
) -> anyhow::Result<()> {
    let save = || -> anyhow::Result<()> {
        let mut saved = Registry::load(path)?;
        if let Some(existing) = saved.get(nickname).filter(|existing| *existing != entry)
            && !replace_approved
        {
            anyhow::bail!("`{nickname}` was saved for another instance meanwhile ({existing})");
        }
        saved.insert(nickname.to_string(), entry.clone())?;
        saved.save(path)
    };
    save().map_err(|err| {
        let hint = save_by_hand_hint(ui::hint_of(&err).as_deref(), entry);
        Err::<(), _>(anyhow::anyhow!(
            "created `{}` but could not save it as `{nickname}`: {err:#}",
            entry.instance
        ))
        .hint(hint)
        .unwrap_err()
    })
}

/// What to do when saving the new `entry` failed: the failure's own
/// `advice`, if any, leading straight into saving the instance by hand
/// with `hpds gcp add`. A "then retry" in the advice is dropped, since
/// rerunning `hpds gcp setup` would try to create the instance again.
fn save_by_hand_hint(advice: Option<&str>, entry: &SavedInstance) -> String {
    let add = format!(
        "`hpds gcp add --project {} --instance {} --zone {} --name <NICK>`",
        shell_word(&entry.project),
        shell_word(&entry.instance),
        shell_word(&entry.zone)
    );
    let update = "`hpds gcp update <NICK>`";
    match advice {
        Some(advice) => {
            let advice = advice.strip_suffix(", then retry").unwrap_or(advice);
            format!("{advice}, then save it with {add} and finish its setup with {update}")
        }
        None => format!("save it with {add}, then finish its setup with {update}"),
    }
}

/// The title of the phase that waits for ssh on the new instance.
const WAIT_FOR_SSH: &str = "wait for ssh";

/// Probe the new instance over ssh until it answers, as phase 2 of
/// `phases`, or fail with what the last probe said once the wait runs out
/// (see [`create::ssh_wait`]). The instance's boot id comes back when its
/// answer has one (see [`verdict::parse_boot_id`]).
fn wait_for_ssh(
    gcloud: &Gcloud<'_>,
    phases: &Phases,
    nickname: &str,
    entry: &SavedInstance,
) -> anyhow::Result<Option<String>> {
    let wait = create::ssh_wait();
    let probe = remote::probe_args(entry, !cfg!(windows));
    let probe: Vec<&str> = probe.iter().map(String::as_str).collect();
    let spinner = phases.spinner(2, WAIT_FOR_SSH, Some("can take a few minutes"));
    let started = std::time::Instant::now();
    let mut attempts = 0;
    let last = loop {
        attempts += 1;
        let output = gcloud.run(&probe).hint(format!(
            "check that the Google Cloud CLI works with `gcloud --version`, then install the software with `hpds gcp update {}`",
            shell_word(nickname)
        ));
        let output = match output {
            Ok(output) => output,
            Err(err) => {
                drop(spinner);
                phases.done(2, WAIT_FOR_SSH, false);
                return Err(err);
            }
        };
        if output.success {
            drop(spinner);
            phases.done(2, WAIT_FOR_SSH, true);
            return Ok(verdict::parse_boot_id(&output.stdout));
        }
        // A refusal is not something waiting fixes.
        let refused = gcloud::Complaint::of(&[&output.stderr]).is_some();
        if refused || !wait.keep_trying(attempts, started.elapsed()) {
            break output;
        }
        if let Some(spinner) = &spinner {
            spinner.set_message(phases.text(
                2,
                WAIT_FOR_SSH,
                Some(&format!("try {} of {}", attempts + 1, wait.attempts)),
            ));
        }
        std::thread::sleep(wait.delay);
    };
    drop(spinner);
    phases.done(2, WAIT_FOR_SSH, false);
    Err(create::ssh_timeout_error(nickname, attempts, Some(&last)))
}

/// `word` with its first letter in upper case.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `hpds gcp add`: resolve project, instance, zone, and nickname from flags
/// and prompts, then save the entry.
fn add(args: AddArgs) -> anyhow::Result<()> {
    let path = Registry::path()?;
    // Fail on an unusable registry before any gcloud call; it is read
    // again just before saving.
    Registry::load(&path)?;
    let flag = |label: &str, value: Option<String>| {
        value
            .map(|value| registry::validate_field(label, &value))
            .transpose()
    };
    let project_flag = flag("--project", args.project)?;
    let instance_flag = flag("--instance", args.instance)?;
    let zone_flag = flag("--zone", args.zone)?;
    let fully_flagged = project_flag.is_some() && instance_flag.is_some() && zone_flag.is_some();
    let name = args
        .name
        .as_deref()
        .map(registry::validate_nickname)
        .transpose()?;

    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    let can_prompt = ui::can_prompt();
    gcloud::ensure_ready(&gcloud, can_prompt, ask_login, || login(&gcloud))?;

    let project = match project_flag {
        Some(project) => project,
        None => pick_project(&gcloud, None)?,
    };
    let (instance, zone) = match (instance_flag, zone_flag) {
        (Some(instance), Some(zone)) => (instance, zone),
        (instance, zone) => {
            let instances = gcloud.instances(&project)?;
            let chosen = match listing::choose_instance(
                &project,
                &instances,
                instance.as_deref(),
                zone.as_deref(),
                can_prompt,
            )? {
                InstanceChoice::Chosen(chosen) => chosen,
                InstanceChoice::Pick(options) => ui::select("Instance", options)?,
            };
            (chosen.name, chosen.zone)
        }
    };
    let nickname = match (
        nickname_step(name.is_some(), fully_flagged, can_prompt),
        name,
    ) {
        (NicknameStep::Flag, Some(name)) => name,
        (NicknameStep::Prompt, _) => {
            let offered = if registry::is_valid_nickname(&instance) {
                instance.as_str()
            } else {
                ""
            };
            registry::validate_nickname(&ui::text("Nickname", offered)?)?
        }
        _ => match default_nickname(&instance) {
            Some(nickname) => nickname,
            None => {
                return Err(anyhow::anyhow!(
                    "the instance name {instance:?} cannot be used as a nickname"
                ))
                .hint("pass a nickname with --name");
            }
        },
    };

    let entry = SavedInstance {
        project,
        zone,
        instance,
    };
    // Reload: the login and pickers above can take a while, and another
    // `hpds gcp add` may have saved an entry meanwhile.
    let mut saved = Registry::load(&path)?;
    if let Some(existing) = saved.get(&nickname).filter(|existing| **existing != entry) {
        match registry::replace_step(args.force, can_prompt) {
            ReplaceStep::Replace => {}
            ReplaceStep::Refuse => return Err(registry::nickname_taken_error(&nickname, existing)),
            ReplaceStep::Ask => {
                let question = format!("`{nickname}` is already saved ({existing}). Replace it?");
                if !ui::confirm(&question, false)? {
                    ui::println(&format!("kept the saved `{nickname}`; nothing changed"));
                    return Ok(());
                }
            }
        }
    }

    let summary = entry.to_string();
    saved.insert(nickname.clone(), entry)?;
    saved.save(&path)?;
    ui::success(&format!(
        "saved `{nickname}` ({summary}); connect with `hpds gcp ssh {}`",
        shell_word(&nickname)
    ));
    Ok(())
}

/// Where the nickname for a new entry comes from.
#[derive(Debug, PartialEq, Eq)]
enum NicknameStep {
    /// `--name` gave it.
    Flag,
    /// Ask, with the instance name as the default.
    Prompt,
    /// Use the instance name without asking.
    InstanceName,
}

/// Pure decision for the nickname: `--name` wins, and otherwise the session
/// asks only when it can prompt and the instance did not come entirely from
/// flags.
fn nickname_step(name_given: bool, fully_flagged: bool, can_prompt: bool) -> NicknameStep {
    if name_given {
        NicknameStep::Flag
    } else if can_prompt && !fully_flagged {
        NicknameStep::Prompt
    } else {
        NicknameStep::InstanceName
    }
}

/// The instance name as the nickname when nobody typed one, if it follows
/// the nickname rules; otherwise `--name` is needed. There is no prompt to
/// fall back on: a session that can prompt only gets here for a fully
/// flagged add, whose `--instance` already passed the same rules.
fn default_nickname(instance: &str) -> Option<String> {
    registry::is_valid_nickname(instance).then(|| instance.to_string())
}

/// Say what is wrong with gcloud's credentials and ask whether to log in.
fn ask_login(state: &GcloudState) -> anyhow::Result<bool> {
    if let Some(problem) = state.problem() {
        ui::warn(&problem);
    }
    ui::confirm("Run `gcloud auth login` now?", true)
}

/// Run `gcloud auth login` attached to the terminal.
fn login(gcloud: &Gcloud<'_>) -> anyhow::Result<()> {
    let status = gcloud.run_interactive(&["auth", "login"])?;
    if status.success() {
        return Ok(());
    }
    Err(anyhow::anyhow!("`gcloud auth login` {}", exit_how(&status)))
        .hint("run `gcloud auth login`, then retry")
}

/// Pick a project from every project the account can see, with
/// `explanation` (when given) printed above the question.
fn pick_project(gcloud: &Gcloud<'_>, explanation: Option<&str>) -> anyhow::Result<String> {
    let projects = gcloud.projects()?;
    if projects.is_empty() {
        return Err(anyhow::anyhow!(
            "your gcloud account cannot see any GCP projects"
        ))
        .hint("ask for access to the lab's project, or check the account with `gcloud auth list`");
    }
    let project = match explanation {
        Some(explanation) => ui::select_explained("Project", projects, explanation)?,
        None => ui::select("Project", projects)?,
    };
    Ok(project.id)
}

/// `hpds gcp remove`: forget one saved entry. GCP is never contacted.
fn remove(args: RemoveArgs) -> anyhow::Result<()> {
    let path = Registry::path()?;
    let mut saved = Registry::load(&path)?;
    let nickname = registry::pick_saved(
        &saved,
        args.nickname.as_deref(),
        "Instance to forget",
        "hpds gcp remove <NICK>",
    )?;
    let entry = saved
        .remove(&nickname)
        .ok_or_else(|| anyhow::anyhow!("no saved GCP instance is named `{nickname}`"))
        .hint("run `hpds gcp remove` without a nickname to pick one")?;
    saved.save(&path)?;
    ui::success(&format!(
        "forgot `{nickname}` ({entry}); the VM itself is unchanged"
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gamma_entry() -> SavedInstance {
        SavedInstance {
            project: "example-lab-analysis".into(),
            zone: "us-east1-b".into(),
            instance: "gamma-box".into(),
        }
    }

    /// A gcloud that answers every command with a boot id, noting the
    /// spinner shown while each command runs.
    struct SpinnerSpy {
        seen: std::sync::Mutex<Vec<Option<String>>>,
    }

    impl crate::install::CommandRunner for SpinnerSpy {
        fn which(&self, _program: &str) -> Option<std::path::PathBuf> {
            None
        }

        fn run(
            &self,
            _program: &str,
            _args: &[&str],
        ) -> anyhow::Result<crate::install::CommandOutput> {
            self.seen.lock().unwrap().push(ui::active_spinner_message());
            Ok(crate::install::CommandOutput {
                success: true,
                stdout: "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60\n".into(),
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn the_probe_before_an_update_runs_without_a_spinner() {
        let spy = SpinnerSpy {
            seen: std::sync::Mutex::new(Vec::new()),
        };
        let gcloud = Gcloud::new("gcloud", &spy);
        let phases = Phases {
            columns: layout::Columns::new(&[UPDATE_SOFTWARE]),
            quiet: false,
            use_color: false,
            spinner_color: false,
        };
        let output = probe_before_update(&gcloud, &phases, 1, "alpha", &gamma_entry()).unwrap();
        assert!(output.success);
        assert_eq!(
            *spy.seen.lock().unwrap(),
            [None],
            "a spinner would draw over a passphrase prompt"
        );
    }

    const ADD: &str = "`hpds gcp add --project example-lab-analysis --instance gamma-box --zone us-east1-b --name <NICK>`";

    #[test]
    fn a_save_failure_without_advice_points_at_add_and_update() {
        let hint = save_by_hand_hint(None, &gamma_entry());
        assert_eq!(
            hint,
            format!("save it with {ADD}, then finish its setup with `hpds gcp update <NICK>`")
        );
    }

    #[test]
    fn a_save_failure_leads_from_its_advice_to_add_without_a_retry() {
        let hint = save_by_hand_hint(
            Some("check that `/home/alice-example/.config/hpds` is writable, then retry"),
            &gamma_entry(),
        );
        assert_eq!(
            hint,
            format!(
                "check that `/home/alice-example/.config/hpds` is writable, then save it with \
                 {ADD} and finish its setup with `hpds gcp update <NICK>`"
            )
        );
        assert!(!hint.contains("retry"), "hint was: {hint}");
    }

    fn phases(total: usize, quiet: bool) -> Phases {
        let names = [CREATE_INSTANCE, WAIT_FOR_SSH, INSTALL_SOFTWARE, REBOOT];
        let names = if total == 1 {
            &[UPDATE_SOFTWARE][..]
        } else {
            &names[..total]
        };
        Phases {
            columns: layout::Columns::new(names),
            quiet,
            use_color: false,
            spinner_color: false,
        }
    }

    #[test]
    fn the_lab_spinner_waits_for_the_remote_output() {
        let mut spinner = LabSpinner::new(phases(4, false), 3, INSTALL_SOFTWARE);
        assert_eq!(ui::active_spinner_message(), None);
        spinner.update("starting");
        assert_eq!(
            ui::active_spinner_message().as_deref(),
            Some("3/4 install software  starting")
        );
        spinner.update("1 of 4 steps");
        assert_eq!(
            ui::active_spinner_message().as_deref(),
            Some("3/4 install software  1 of 4 steps")
        );
        drop(spinner);
        assert_eq!(ui::active_spinner_message(), None);
    }

    const OLD_BOOT: &str = "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60";
    const NEW_BOOT: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
    const PENDING: &str =
        "a reboot is pending to finish the system updates; run `sudo reboot` when convenient";

    /// A gcloud for an instance asked to reboot: the reboot command gets
    /// `reboot`, and each boot id probe the next of `boots` (the last one
    /// once they run out). Every command's last argument is noted.
    struct RebootingInstance {
        reboot: crate::install::CommandOutput,
        boots: std::sync::Mutex<Vec<&'static str>>,
        commands: std::sync::Mutex<Vec<String>>,
        /// The spinner shown while each command ran.
        spinners: std::sync::Mutex<Vec<Option<String>>>,
    }

    impl RebootingInstance {
        fn new(boots: &[&'static str]) -> Self {
            RebootingInstance {
                reboot: crate::install::CommandOutput {
                    success: false,
                    stdout: String::new(),
                    stderr: "Connection to 203.0.113.7 closed by remote host.\n\
                             ERROR: (gcloud.compute.ssh) [/usr/bin/ssh] exited with return code [255].\n"
                        .into(),
                },
                boots: std::sync::Mutex::new(boots.iter().rev().copied().collect()),
                commands: std::sync::Mutex::new(Vec::new()),
                spinners: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn commands(&self) -> Vec<String> {
            self.commands.lock().unwrap().clone()
        }
    }

    impl crate::install::CommandRunner for RebootingInstance {
        fn which(&self, _program: &str) -> Option<std::path::PathBuf> {
            None
        }

        fn run(
            &self,
            _program: &str,
            args: &[&str],
        ) -> anyhow::Result<crate::install::CommandOutput> {
            let command = args.last().unwrap().to_string();
            self.commands.lock().unwrap().push(command.clone());
            self.spinners
                .lock()
                .unwrap()
                .push(ui::active_spinner_message());
            if command == remote::REBOOT_COMMAND {
                return Ok(self.reboot.clone());
            }
            let mut boots = self.boots.lock().unwrap();
            let boot = if boots.len() > 1 {
                boots.pop().unwrap()
            } else {
                boots[0]
            };
            Ok(crate::install::CommandOutput {
                success: true,
                stdout: format!("{boot}\n"),
                stderr: String::new(),
            })
        }
    }

    /// A finished update run whose next steps are `next_steps`.
    fn finished_update(next_steps: &[&str]) -> ScriptRun {
        ScriptRun {
            status: std::process::ExitStatus::default(),
            failed: false,
            opened: true,
            finished: true,
            reboot: false,
            summary: Some("2 of 2 steps".into()),
            next_steps: next_steps.iter().map(|item| item.to_string()).collect(),
        }
    }

    /// A watch on `gamma` through `gcloud` that gives up after 3 probes.
    fn quick_watch<'a>(gcloud: &'a Gcloud<'a>, entry: &'a SavedInstance) -> ScriptWatch<'a> {
        ScriptWatch {
            gcloud,
            script: LabScript::Update,
            nickname: "gamma",
            entry,
            wait: create::SshWait {
                attempts: 3,
                delay: std::time::Duration::ZERO,
                limit: std::time::Duration::from_secs(60),
            },
        }
    }

    /// Offer the reboot after `run` on `instance`, phase 2 past the single
    /// counted one, with `answer` as the user's answer; the question asked,
    /// if any, the result, and the lines shown.
    fn offer(
        instance: &RebootingInstance,
        run: &ScriptRun,
        old_boot: Option<&str>,
        answer: bool,
    ) -> (Option<String>, anyhow::Result<bool>, Vec<String>) {
        let gcloud = Gcloud::new("gcloud", instance);
        let entry = gamma_entry();
        let watch = ScriptWatch {
            gcloud: &gcloud,
            script: LabScript::Update,
            nickname: "gamma",
            entry: &entry,
            wait: create::SshWait {
                attempts: 3,
                delay: std::time::Duration::ZERO,
                limit: std::time::Duration::from_secs(60),
            },
        };
        let mut asked = None;
        let (result, transcript) = ui::capture(|| {
            watch.reboot_on_request(&phases(1, false), 2, run, old_boot, |question| {
                asked = Some(question.to_string());
                Ok(answer)
            })
        });
        let lines = transcript
            .lines()
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        (asked, result, lines)
    }

    #[test]
    fn a_yes_reboots_the_instance_and_waits_for_its_new_boot() {
        let instance = RebootingInstance::new(&[OLD_BOOT, NEW_BOOT]);
        let run = finished_update(&["set your git identity", PENDING]);
        let (asked, result, lines) = offer(&instance, &run, Some(OLD_BOOT), true);
        assert_eq!(
            asked.as_deref(),
            Some("Reboot `gamma` now to finish the system updates?")
        );
        assert!(result.unwrap());
        assert_eq!(
            lines,
            [
                "  reboot           connecting over ssh",
                "✓ reboot           back up"
            ]
        );
        assert_eq!(
            instance.commands(),
            [
                remote::REBOOT_COMMAND,
                remote::BOOT_ID_COMMAND,
                remote::BOOT_ID_COMMAND
            ]
        );
        assert_eq!(
            run.next_steps_block(true),
            ["    on the instance:", "      - set your git identity"]
        );
    }

    #[test]
    fn a_no_leaves_the_instance_and_its_pending_reboot_alone() {
        let instance = RebootingInstance::new(&[NEW_BOOT]);
        let run = finished_update(&[PENDING]);
        let (asked, result, lines) = offer(&instance, &run, Some(OLD_BOOT), false);
        assert!(asked.is_some());
        assert!(!result.unwrap());
        assert!(lines.is_empty(), "{lines:?}");
        assert!(instance.commands().is_empty());
    }

    #[test]
    fn without_a_pending_reboot_or_a_known_boot_nothing_is_asked() {
        let instance = RebootingInstance::new(&[NEW_BOOT]);
        for (run, boot) in [
            (finished_update(&["set your git identity"]), Some(OLD_BOOT)),
            (finished_update(&[]), Some(OLD_BOOT)),
            (finished_update(&[PENDING]), None),
        ] {
            let (asked, result, lines) = offer(&instance, &run, boot, true);
            assert_eq!(asked, None);
            assert!(!result.unwrap());
            assert!(lines.is_empty(), "{lines:?}");
        }
        let mut failed = finished_update(&[PENDING]);
        failed.failed = true;
        let (asked, result, _) = offer(&instance, &failed, Some(OLD_BOOT), true);
        assert_eq!(asked, None);
        assert!(!result.unwrap());
        assert!(instance.commands().is_empty());
    }

    #[test]
    fn a_reboot_that_never_comes_back_after_a_yes_is_an_error() {
        let instance = RebootingInstance::new(&[OLD_BOOT]);
        let run = finished_update(&[PENDING]);
        let (_, result, lines) = offer(&instance, &run, Some(OLD_BOOT), true);
        let err = result.unwrap_err();
        assert_eq!(
            err.to_string(),
            "`gamma` did not come back from its reboot after 3 tries; the update itself finished"
        );
        assert_eq!(
            crate::ui::hint_of(&err).as_deref(),
            Some("give it a few more minutes, then connect with `hpds gcp ssh gamma`")
        );
        assert_eq!(
            lines,
            ["  reboot           connecting over ssh", "✗ reboot"]
        );
        assert_eq!(
            run.next_steps_block(false),
            [
                "    on the instance:".to_string(),
                format!("      - {PENDING}")
            ]
        );
    }

    #[test]
    fn a_refused_reboot_quotes_the_instance_and_is_not_watched() {
        let mut instance = RebootingInstance::new(&[NEW_BOOT]);
        instance.reboot.stderr = "sudo: a password is required\n".into();
        let run = finished_update(&[PENDING]);
        let (_, result, lines) = offer(&instance, &run, Some(OLD_BOOT), true);
        let err = result.unwrap_err();
        let chain = format!("{err:#}");
        assert!(
            chain.starts_with("could not reboot `gamma`; the update itself finished"),
            "{chain}"
        );
        assert!(chain.contains("sudo: a password is required"), "{chain}");
        assert_eq!(
            lines,
            ["  reboot           connecting over ssh", "✗ reboot"]
        );
        assert_eq!(instance.commands(), [remote::REBOOT_COMMAND]);
    }

    #[test]
    fn the_reboot_command_runs_without_a_spinner() {
        let instance = RebootingInstance::new(&[OLD_BOOT, NEW_BOOT]);
        let run = finished_update(&[PENDING]);
        let (_, result, _) = offer(&instance, &run, Some(OLD_BOOT), true);
        assert!(result.unwrap());
        let spinners = instance.spinners.lock().unwrap().clone();
        assert_eq!(
            spinners.first(),
            Some(&None),
            "a spinner would draw over a passphrase prompt; spinners were {spinners:?}"
        );
        assert_eq!(
            spinners[1..],
            [
                Some("reboot           waiting for the reboot".to_string()),
                Some("reboot           waiting for the reboot, try 2 of 3".to_string())
            ]
        );
    }

    #[test]
    fn the_reboot_offer_defaults_to_no() {
        // Checked when the tests compile: a default of yes fails the build.
        const { assert!(!OFFER_REBOOT_DEFAULT) };
    }

    /// Finish an update run on `instance` with `answer` as the answer to the
    /// reboot offer: the result, the next steps held for an error, and the
    /// lines shown.
    fn finish_update(
        instance: &RebootingInstance,
        run: &ScriptRun,
        answer: bool,
    ) -> (anyhow::Result<()>, Vec<String>, Vec<String>) {
        let gcloud = Gcloud::new("gcloud", instance);
        let entry = gamma_entry();
        let tail = UpdateTail {
            watch: quick_watch(&gcloud, &entry),
            phases: phases(1, true),
            number: 1,
            brought_up: false,
        };
        let mut held = Vec::new();
        let (result, transcript) =
            ui::capture(|| tail.finish(run, Some(OLD_BOOT), &mut held, |_| Ok(answer)));
        let lines = transcript
            .lines()
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        (result, held, lines)
    }

    #[test]
    fn a_confirmed_reboot_after_an_update_drops_the_steps_it_did() {
        let instance = RebootingInstance::new(&[OLD_BOOT, NEW_BOOT]);
        let run = finished_update(&["set your git identity", PENDING]);
        let (result, held, lines) = finish_update(&instance, &run, true);
        result.unwrap();
        let left = ["    on the instance:", "      - set your git identity"];
        assert_eq!(held, left);
        assert_eq!(
            lines,
            [
                "✓ update software  2 of 2 steps",
                "  reboot           connecting over ssh",
                "✓ reboot           back up",
                "",
                "✓ updated `gamma`",
                "    connect    hpds gcp ssh gamma",
                "    setup log  ~/hpds-setup.log on the instance",
                left[0],
                left[1],
            ]
        );
    }

    #[test]
    fn a_declined_reboot_after_an_update_keeps_every_step() {
        let instance = RebootingInstance::new(&[NEW_BOOT]);
        let run = finished_update(&["set your git identity", PENDING]);
        let (result, held, lines) = finish_update(&instance, &run, false);
        result.unwrap();
        let kept = [
            "    on the instance:".to_string(),
            "      - set your git identity".to_string(),
            format!("      - {PENDING}"),
        ];
        assert_eq!(held, kept);
        assert!(lines.ends_with(&kept), "{lines:?}");
        assert!(
            !lines.iter().any(|line| line.contains("reboot  ")),
            "{lines:?}"
        );
        assert!(instance.commands().is_empty());
    }

    #[test]
    fn a_reboot_that_times_out_after_an_update_keeps_every_step() {
        let instance = RebootingInstance::new(&[OLD_BOOT]);
        let run = finished_update(&["set your git identity", PENDING]);
        let (result, held, lines) = finish_update(&instance, &run, true);
        assert!(result.is_err());
        assert_eq!(
            held,
            [
                "    on the instance:".to_string(),
                "      - set your git identity".to_string(),
                format!("      - {PENDING}"),
            ]
        );
        assert_eq!(lines.last().map(String::as_str), Some("✗ reboot"));
    }

    /// The prefill and explanation one ask of a question was given.
    type Asked = (Option<String>, Option<String>);

    /// Ask the instance name question with `answers` typed in turn: the
    /// accepted value, each prefill and explanation the prompt was given,
    /// and the lines shown.
    fn ask_with_answers<T>(
        guidance: Option<&str>,
        answers: &[&str],
        check: impl Fn(&str) -> anyhow::Result<T>,
    ) -> (T, Vec<Asked>, Vec<String>) {
        let mut answers = answers.iter();
        let mut asked = Vec::new();
        let (value, transcript) = ui::capture(|| {
            keep_asking(
                "Question",
                Some("suggested"),
                "The explanation.",
                guidance,
                check,
                |_, prefill, explanation| {
                    asked.push((prefill.map(str::to_string), explanation.map(str::to_string)));
                    Ok(answers.next().unwrap().to_string())
                },
            )
        });
        let lines = transcript
            .lines()
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        (value.unwrap(), asked, lines)
    }

    #[test]
    fn a_refused_instance_name_shows_the_naming_rules_worded_for_the_prompt() {
        let (name, asked, lines) = ask_with_answers(
            Some(create::INSTANCE_NAME_RULES),
            &["my-box-", "my-box"],
            |raw| create::validate_instance_name("the instance name", raw),
        );
        assert_eq!(name, "my-box");
        assert_eq!(
            asked,
            [
                (Some("suggested".into()), Some("The explanation.".into())),
                (Some("my-box-".into()), None),
            ]
        );
        assert_eq!(
            lines,
            [
                "warning: the instance name \"my-box-\" must not end with a hyphen".to_string(),
                format!("hint: {}", create::INSTANCE_NAME_RULES),
            ]
        );
        for rule in ["lowercase letter", "63", "do not end with a hyphen"] {
            assert!(lines[1].contains(rule), "{rule}: {lines:?}");
        }
        assert!(
            !lines.iter().any(|line| line.contains("--instance")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_refused_machine_type_says_how_to_list_the_zones_types() {
        let guidance = create::machine_type_guidance("us-west1-c");
        let (machine, _, lines) =
            ask_with_answers(Some(&guidance), &["E2", "e2-standard-4"], |raw| {
                create::validate_machine_type("the machine type", raw)
            });
        assert_eq!(machine, "e2-standard-4");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains("`gcloud compute machine-types list --zones us-west1-c`"),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("--machine-type")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_refused_answer_without_guidance_shows_only_the_warning() {
        let (size, _, lines) = ask_with_answers(None, &["5", "50"], |raw| {
            create::parse_disk_size(raw)
                .map_err(|reason| anyhow::anyhow!("the disk size {raw:?} {reason}"))
        });
        assert_eq!(size, 50);
        assert_eq!(
            lines,
            ["warning: the disk size \"5\" must be a whole number of GB from 10 to 65536"]
        );
    }

    #[test]
    fn a_quiet_lab_spinner_never_starts() {
        let mut spinner = LabSpinner::new(phases(1, true), 1, UPDATE_SOFTWARE);
        spinner.update("starting");
        assert_eq!(ui::active_spinner_message(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_captured_power_change_that_fails_quotes_gcloud() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gcloud");
        crate::tools::test_support::write_executable_shim(
            &path,
            "#!/bin/sh\necho 'Starting instance(s) alpha-workbench...' >&2\n\
             echo 'ERROR: (gcloud.compute.instances.start) Could not fetch resource:' >&2\n\
             echo ' - The zone does not have enough resources available.' >&2\nexit 1\n",
        );
        let runner = SystemRunner;
        let gcloud = Gcloud::new(path.to_string_lossy().into_owned(), &runner);
        let entry = SavedInstance {
            project: "example-lab-analysis".into(),
            zone: "us-west1-b".into(),
            instance: "alpha-workbench".into(),
        };
        let err =
            change_power_captured(&gcloud, Power::Start, "alpha", &entry, Some(Action::Update))
                .unwrap_err();
        let out = ui::render_error(&err, false);
        assert_eq!(
            out,
            "error: could not start `alpha`: `gcloud compute instances start` exited with status 1\n\
             caused by: Could not fetch resource:\n\
             - The zone does not have enough resources available.\n\
             hint: fix what gcloud reports, then retry with `hpds gcp start alpha`"
        );
    }

    #[test]
    fn setup_asks_nothing_and_says_nothing_when_flags_answer_everything() {
        assert_eq!(setup_intro(false, false), None);
    }

    #[test]
    fn setup_opens_its_questions_with_one_line() {
        let full = Some(
            "A few questions about the new instance. Press Enter to keep each suggested answer, or edit it.",
        );
        assert_eq!(setup_intro(true, true), full);
        assert_eq!(setup_intro(false, true), full);
    }

    #[test]
    fn a_re_asked_question_offers_the_suggestion_again_after_an_empty_answer() {
        assert_eq!(
            next_prefill(Some("us-west1-c"), "").as_deref(),
            Some("us-west1-c")
        );
        assert_eq!(
            next_prefill(Some("us-west1-c"), "   ").as_deref(),
            Some("us-west1-c")
        );
        assert_eq!(next_prefill(None, ""), None);
    }

    #[test]
    fn a_re_asked_question_keeps_a_refused_answer_for_editing() {
        assert_eq!(
            next_prefill(Some("gamma"), "Gamma_Box").as_deref(),
            Some("Gamma_Box")
        );
        assert_eq!(next_prefill(None, "My-VM").as_deref(), Some("My-VM"));
    }

    #[test]
    fn the_ready_block_lists_where_things_are_in_aligned_rows() {
        let rows = crate::gcp::layout::key_values(&ready_rows("gamma"), false);
        assert_eq!(
            rows,
            [
                "    RStudio      http://localhost:8787",
                "    code-server  http://localhost:8080",
                "    connect      hpds gcp ssh gamma",
                "    stop         hpds gcp stop gamma",
                "    setup log    ~/hpds-setup.log on the instance",
            ]
        );
        let quoted = ready_rows("my box");
        assert!(
            quoted
                .iter()
                .any(|(_, value)| value == "hpds gcp ssh 'my box'")
        );
    }

    #[test]
    fn the_update_block_says_how_the_reboot_went_when_there_was_one() {
        let rows = crate::gcp::layout::key_values(&update_rows("alpha", Some(BACK_UP)), false);
        assert_eq!(
            rows,
            [
                "    reboot     back up",
                "    connect    hpds gcp ssh alpha",
                "    setup log  ~/hpds-setup.log on the instance",
            ]
        );
        let rows = update_rows("alpha", None);
        assert!(rows.iter().all(|(key, _)| *key != "reboot"), "{rows:?}");
    }

    #[test]
    fn setup_mentions_suggestions_only_when_a_question_offers_one() {
        let short = Some("A few questions about the new instance.");
        assert_eq!(setup_intro(true, false), short);
    }

    #[test]
    fn a_name_flag_always_supplies_the_nickname() {
        for fully_flagged in [true, false] {
            for can_prompt in [true, false] {
                assert_eq!(
                    nickname_step(true, fully_flagged, can_prompt),
                    NicknameStep::Flag
                );
            }
        }
    }

    #[test]
    fn a_fully_flagged_add_never_asks_for_a_nickname() {
        assert_eq!(nickname_step(false, true, true), NicknameStep::InstanceName);
        assert_eq!(
            nickname_step(false, true, false),
            NicknameStep::InstanceName
        );
    }

    #[test]
    fn a_picked_instance_asks_for_a_nickname_when_it_can() {
        assert_eq!(nickname_step(false, false, true), NicknameStep::Prompt);
        assert_eq!(
            nickname_step(false, false, false),
            NicknameStep::InstanceName
        );
    }

    #[test]
    fn a_valid_instance_name_is_the_default_nickname() {
        assert_eq!(
            default_nickname("alpha-workbench"),
            Some("alpha-workbench".into())
        );
    }

    #[test]
    fn an_instance_name_breaking_the_nickname_rules_needs_another() {
        for bad in ["-x", "tab\tname"] {
            assert_eq!(default_nickname(bad), None);
        }
    }
}
