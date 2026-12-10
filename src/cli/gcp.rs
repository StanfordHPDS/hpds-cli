//! `hpds gcp`: the command layer for lab GCP VM instances. It loads and
//! saves the registry, runs the gcloud preflight, asks the questions flags
//! did not answer, and prints the outcome.

use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Subcommand, ValueEnum};

use anyhow::Context;
use rayon::prelude::*;

use crate::gcp::gcloud::{self, Gcloud, GcloudState};
use crate::gcp::listing::{self, InstanceChoice};
use crate::gcp::registry::{self, Registry, ReplaceStep, SavedInstance};
use crate::gcp::remote::{self, Action, Power, ReadyStep};
use crate::gcp::table::{self, StatusRow};
use crate::install::{SystemRunner, shell_word};
use crate::ui::{self, HintExt};

#[derive(Debug, Args)]
pub struct GcpArgs {
    #[command(subcommand)]
    pub command: GcpCommand,
}

#[derive(Debug, Subcommand)]
pub enum GcpCommand {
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
    /// and the reason is printed after the table. Saved entries are listed
    /// even when gcloud is not logged in. --format json prints the same rows
    /// for scripts.
    List(ListArgs),
    /// Start a saved GCP VM instance
    ///
    /// Runs `gcloud compute instances start` for a saved nickname, or
    /// `gcloud compute instances resume` when the instance is suspended,
    /// showing gcloud's own progress. An instance that is already running
    /// is left as it is. Without a nickname, pick one of the saved
    /// instances.
    Start(StartArgs),
    /// Stop a saved GCP VM instance
    ///
    /// Runs `gcloud compute instances stop` for a saved nickname, showing
    /// gcloud's own progress. Without a nickname, pick one of the saved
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
    /// `gcloud compute ssh`, showing its output as it goes. The script's
    /// full log is ~/hpds-setup.log on the instance, and its next steps say
    /// whether a reboot is pending. A stopped instance is offered a start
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

pub fn run(args: GcpArgs) -> anyhow::Result<()> {
    match args.command {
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
/// It runs no preflight: the saved entries are worth showing even when
/// gcloud is missing or logged out, so each instance gcloud cannot describe
/// is shown as UNAVAILABLE, and a note after the table quotes gcloud and
/// says what to do (log in, install gcloud, or check the project).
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
    let mut failed = Vec::new();
    for (nickname, entry) in saved.iter() {
        ui::println(&format!("stopping `{nickname}` ({entry})"));
        if let Err(err) = change_power(&gcloud, Power::Stop, nickname, entry, None) {
            ui::warn(&format!("{err:#}"));
            failed.push(nickname);
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    let total = saved.nicknames().len();
    let names: Vec<String> = failed.iter().map(|name| format!("`{name}`")).collect();
    Err(anyhow::anyhow!(
        "could not stop {} of {total} saved instances: {}",
        failed.len(),
        names.join(", ")
    ))
    .hint("see gcloud's messages above, then retry one with `hpds gcp stop <NICK>`")
}

/// Run `gcloud compute instances start|stop|resume` for `entry` attached
/// to the terminal, so gcloud shows its own progress, and report the
/// outcome. `offered_by` is the command that offered the change, if any.
fn change_power(
    gcloud: &Gcloud<'_>,
    power: Power,
    nickname: &str,
    entry: &SavedInstance,
    offered_by: Option<Action>,
) -> anyhow::Result<()> {
    let args = remote::power_args(power, entry);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let status = gcloud.run_interactive(&args)?;
    if status.success() {
        ui::success(&format!("{} `{nickname}` ({entry})", power.past()));
        return Ok(());
    }
    let verb = power.verb();
    Err(anyhow::anyhow!(
        "could not {verb} `{nickname}`: `gcloud compute instances {verb}` {}",
        exit_how(&status)
    ))
    .hint(remote::power_failure_hint(power, nickname, offered_by))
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

/// Check that `entry` is running before `action` works on it, offering a
/// start for a stopped instance and a resume for a suspended one; for
/// `hpds gcp start`, start or resume it without asking (see
/// [`remote::ready_step`]).
fn bring_up(
    gcloud: &Gcloud<'_>,
    action: Action,
    nickname: &str,
    entry: &SavedInstance,
) -> anyhow::Result<Readiness> {
    let step = remote::ready_step(
        action,
        nickname,
        entry,
        &gcloud.status(entry),
        ui::can_prompt(),
    )?;
    match step {
        ReadyStep::Proceed => Ok(Readiness::Ready { brought_up: false }),
        ReadyStep::ProceedWithNote(note) => {
            ui::warn(&note);
            Ok(Readiness::Ready { brought_up: false })
        }
        ReadyStep::OfferStart { status, power } => {
            let question = format!(
                "`{nickname}` is {status}. {} it now?",
                capitalized(power.verb())
            );
            if !ui::confirm(&question, true)? {
                ui::println(&format!(
                    "left `{nickname}` {status}; not {}",
                    action.gerund()
                ));
                return Ok(Readiness::Declined);
            }
            change_power(gcloud, power, nickname, entry, Some(action))?;
            Ok(Readiness::Ready { brought_up: true })
        }
        ReadyStep::PowerOn(power) => {
            change_power(gcloud, power, nickname, entry, Some(action))?;
            Ok(Readiness::Ready { brought_up: true })
        }
        ReadyStep::AlreadyUp(line) => {
            ui::println(&line);
            Ok(Readiness::Ready { brought_up: false })
        }
    }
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
fn update(args: UpdateArgs) -> anyhow::Result<()> {
    let (nickname, entry) = saved_entry(
        args.nickname.as_deref(),
        "Instance to update",
        "hpds gcp update <NICK>",
    )?;
    let runner = SystemRunner;
    let gcloud = Gcloud::from_env(&runner);
    preflight(&gcloud)?;
    let brought_up = match bring_up(&gcloud, Action::Update, &nickname, &entry)? {
        Readiness::Ready { brought_up } => brought_up,
        Readiness::Declined => return Ok(()),
    };

    ui::println(&format!(
        "running the lab update script on `{nickname}` ({entry})"
    ));
    let update_args = remote::update_args(&entry);
    let update_args: Vec<&str> = update_args.iter().map(String::as_str).collect();
    let status = gcloud.run_interactive(&update_args)?;
    if !status.success() {
        return Err(remote::update_failure(status.code(), brought_up, &nickname));
    }
    ui::success(&format!("updated `{nickname}` ({entry})"));
    ui::println(&format!(
        "the full log is in {} on the instance; if a reboot is pending, the script's next steps above say so",
        remote::SETUP_LOG
    ));
    Ok(())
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
        None => pick_project(&gcloud)?,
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

/// Pick a project from every project the account can see.
fn pick_project(gcloud: &Gcloud<'_>) -> anyhow::Result<String> {
    let projects = gcloud.projects()?;
    if projects.is_empty() {
        return Err(anyhow::anyhow!(
            "your gcloud account cannot see any GCP projects"
        ))
        .hint("ask for access to the lab's project, or check the account with `gcloud auth list`");
    }
    Ok(ui::select("Project", projects)?.id)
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
