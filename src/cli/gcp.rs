//! `hpds gcp`: the command layer for lab GCP VM instances. It loads and
//! saves the registry, runs the gcloud preflight, asks the questions flags
//! did not answer, and prints the outcome.

use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Subcommand, ValueEnum};

use crate::gcp::gcloud::{self, Gcloud, GcloudState};
use crate::gcp::listing::{self, InstanceChoice};
use crate::gcp::registry::{self, Registry, ReplaceStep, SavedInstance};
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
    /// Runs `gcloud compute instances start` for a saved nickname, showing
    /// gcloud's own progress. Without a nickname, pick one of the saved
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
    /// a start first. hpds exits with ssh's exit code.
    Ssh(SshArgs),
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

pub fn run(args: GcpArgs) -> anyhow::Result<()> {
    match args.command {
        GcpCommand::Add(args) => add(args),
        GcpCommand::Remove(args) => remove(args),
        GcpCommand::List(args) => list(args),
        GcpCommand::Start(args) => start(args),
        GcpCommand::Stop(args) => stop(args),
        GcpCommand::Ssh(args) => ssh(args),
    }
}

/// `hpds gcp list`.
fn list(args: ListArgs) -> anyhow::Result<()> {
    let _ = args;
    todo!()
}

/// `hpds gcp start`.
fn start(args: StartArgs) -> anyhow::Result<()> {
    let _ = args;
    todo!()
}

/// `hpds gcp stop`.
fn stop(args: StopArgs) -> anyhow::Result<()> {
    let _ = args;
    todo!()
}

/// `hpds gcp ssh`.
fn ssh(args: SshArgs) -> anyhow::Result<()> {
    let _ = args;
    todo!()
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
        _ => match default_nickname(&instance, can_prompt) {
            DefaultNickname::Use(nickname) => nickname,
            DefaultNickname::Ask => registry::validate_nickname(&ui::text("Nickname", "")?)?,
            DefaultNickname::Refuse => {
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

/// The nickname to use when nobody typed one.
#[derive(Debug, PartialEq, Eq)]
enum DefaultNickname {
    /// The instance name follows the nickname rules: use it.
    Use(String),
    /// It does not, and the session can ask for one.
    Ask,
    /// It does not, and the session cannot ask: `--name` is needed.
    Refuse,
}

/// Pure decision for falling back to the instance name as the nickname.
fn default_nickname(instance: &str, can_prompt: bool) -> DefaultNickname {
    if registry::is_valid_nickname(instance) {
        DefaultNickname::Use(instance.to_string())
    } else if can_prompt {
        DefaultNickname::Ask
    } else {
        DefaultNickname::Refuse
    }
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
    let how = match status.code() {
        Some(code) => format!("exited with status {code}"),
        None => "was interrupted".to_string(),
    };
    Err(anyhow::anyhow!("`gcloud auth login` {how}")).hint("run `gcloud auth login`, then retry")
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
        for can_prompt in [true, false] {
            assert_eq!(
                default_nickname("alpha-workbench", can_prompt),
                DefaultNickname::Use("alpha-workbench".into())
            );
        }
    }

    #[test]
    fn an_instance_name_breaking_the_nickname_rules_needs_another() {
        for bad in ["-x", "tab\tname"] {
            assert_eq!(default_nickname(bad, true), DefaultNickname::Ask);
            assert_eq!(default_nickname(bad, false), DefaultNickname::Refuse);
        }
    }
}
