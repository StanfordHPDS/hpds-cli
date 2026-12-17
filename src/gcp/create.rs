//! What `hpds gcp setup` builds and decides: the new instance's settings
//! and their checks, the `gcloud compute instances create` command line,
//! how long to keep waiting for ssh, and how the run of the lab setup
//! script ended. Everything here is pure; the command layer runs gcloud.

use std::ffi::OsString;
use std::time::Duration;

use crate::install::{CommandOutput, shell_word};
use crate::ui::HintExt;

use super::gcloud::{Complaint, complaint_lines, quoted_as, quoted_failure};
use super::layout;
use super::registry::SavedInstance;
use super::remote::{LabScript, SETUP_LOG, script_failure};

/// The zone a new instance goes in unless `--zone` names another.
pub(crate) const DEFAULT_ZONE: &str = "us-west1-c";

/// The machine type of a new instance unless `--machine-type` names
/// another: 8 vCPUs and 30 GB of memory.
pub(crate) const DEFAULT_MACHINE_TYPE: &str = "n1-standard-8";

/// The boot disk size of a new instance, in GB, unless `--disk-size` gives
/// another.
pub(crate) const DEFAULT_DISK_SIZE_GB: u32 = 200;

/// A machine type the setup questions offer by name, with its size.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MachineType {
    /// The GCE machine type name.
    pub name: &'static str,
    /// How many virtual CPUs it has.
    pub vcpus: u32,
    /// How much memory it has, in GB.
    pub memory_gb: u32,
}

/// The machine types `hpds gcp setup` offers, the default first.
pub(crate) const KNOWN_MACHINE_TYPES: [MachineType; 4] = [
    MachineType {
        name: "n1-standard-8",
        vcpus: 8,
        memory_gb: 30,
    },
    MachineType {
        name: "n2d-standard-16",
        vcpus: 16,
        memory_gb: 64,
    },
    MachineType {
        name: "n2d-standard-32",
        vcpus: 32,
        memory_gb: 128,
    },
    MachineType {
        name: "n2d-highmem-16",
        vcpus: 16,
        memory_gb: 128,
    },
];

/// The size of `name` in plain words, when it is one of
/// [`KNOWN_MACHINE_TYPES`].
pub(crate) fn machine_description(name: &str) -> Option<String> {
    KNOWN_MACHINE_TYPES
        .iter()
        .find(|known| known.name == name)
        .map(MachineType::description)
}

impl MachineType {
    /// Its size in plain words, such as `8 vCPUs, 30 GB memory`.
    fn description(&self) -> String {
        format!("{} vCPUs, {} GB memory", self.vcpus, self.memory_gb)
    }
}

/// One entry of the machine type question.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MachineChoice {
    /// One of [`KNOWN_MACHINE_TYPES`].
    Known(&'static MachineType),
    /// Type a machine type instead.
    Other,
}

impl std::fmt::Display for MachineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MachineChoice::Known(known) => {
                write!(f, "{}: {}", known.name, known.description())?;
                if known.name == DEFAULT_MACHINE_TYPE {
                    f.write_str(" (default)")?;
                }
                Ok(())
            }
            MachineChoice::Other => f.write_str("Other..."),
        }
    }
}

/// The entries of the machine type question, in order.
pub(crate) fn machine_type_choices() -> Vec<MachineChoice> {
    KNOWN_MACHINE_TYPES
        .iter()
        .map(MachineChoice::Known)
        .chain(std::iter::once(MachineChoice::Other))
        .collect()
}

/// The sentence printed above the project question.
pub(crate) const PROJECT_EXPLANATION: &str =
    "The Google Cloud project that owns and pays for the instance.";

/// The sentence printed above the instance name question. The full naming
/// rules come under the warning for a name that breaks them (see
/// [`INSTANCE_NAME_RULES`]).
pub(crate) const INSTANCE_NAME_EXPLANATION: &str =
    "Lowercase letters, digits, and hyphens, such as <your-name>-<project>.";

/// The sentence printed above the zone question.
pub(crate) const ZONE_EXPLANATION: &str =
    "Where the VM runs; us-west1-c (Oregon) is closest to Stanford.";

/// The sentence printed above the machine type list.
pub(crate) const MACHINE_TYPE_EXPLANATION: &str =
    "More CPUs and memory cost more per hour; n2d types are not in every zone.";

/// The sentence printed above the typed machine type question. How to
/// list a zone's types comes under the warning for a malformed type (see
/// [`machine_type_guidance`]).
pub(crate) const OTHER_MACHINE_TYPE_EXPLANATION: &str =
    "Any GCE machine type, such as e2-standard-4.";

/// The guidance shown under the warning for an instance name refused at
/// the prompt: the full GCE naming rules, without the flag the
/// `--instance` hint of [`validate_instance_name`] names.
pub(crate) const INSTANCE_NAME_RULES: &str = "instance names start with a lowercase letter, hold \
     only lowercase letters, digits, and hyphens, are at most 63 characters long, and do not end \
     with a hyphen, such as my-workbench";

/// The guidance shown under the warning for a zone refused at the prompt.
pub(crate) const ZONE_GUIDANCE: &str =
    "type a zone such as us-west1-c; list them with `gcloud compute zones list`";

/// The guidance shown under the warning for a nickname refused at the
/// prompt.
pub(crate) const NICKNAME_GUIDANCE: &str = "type a nickname that starts with a letter or digit";

/// The guidance shown under the warning for a machine type refused at the
/// prompt, once `zone` is chosen: how to list the types there.
pub(crate) fn machine_type_guidance(zone: &str) -> String {
    format!(
        "type a machine type such as n1-standard-8; list the types in {zone} with \
         `gcloud compute machine-types list --zones {zone}`"
    )
}

/// The sentence printed above the disk size question.
pub(crate) const DISK_SIZE_EXPLANATION: &str = "Storage for the boot disk, in GB from 10 to 65536.";

/// The sentence printed above the nickname question.
pub(crate) const NICKNAME_EXPLANATION: &str =
    "The short name for `hpds gcp ssh <NICK>` and the other `hpds gcp` commands.";

/// What `hpds gcp setup` is about to create, as a short block: a heading,
/// aligned key/value rows (see [`layout::key_values`]), and the billing
/// note. The machine row names the type, with its size when it is one of
/// [`KNOWN_MACHINE_TYPES`]. With `use_color`, the keys are dim.
pub(crate) fn plan_summary(new: &NewInstance, nickname: &str, use_color: bool) -> String {
    let machine = match machine_description(&new.machine_type) {
        Some(description) => format!("{} ({description})", new.machine_type),
        None => new.machine_type.clone(),
    };
    let rows = [
        ("project", new.project.clone()),
        ("zone", new.zone.clone()),
        ("machine", machine),
        (
            "disk",
            format!("{} GB, {IMAGE_DESCRIPTION}", new.disk_size_gb),
        ),
        ("nickname", nickname.to_string()),
    ];
    let mut lines = vec![format!("new instance {}", new.instance)];
    lines.extend(layout::key_values(&rows, use_color));
    lines.push(format!(
        "It is billed while it runs; stop it with `hpds gcp stop {}`.",
        shell_word(nickname)
    ));
    lines.join("\n")
}

/// The smallest boot disk GCE accepts for the Ubuntu image, in GB.
const MIN_DISK_SIZE_GB: u32 = 10;

/// The largest persistent disk GCE accepts, in GB.
const MAX_DISK_SIZE_GB: u32 = 65_536;

/// The image family of the boot disk: the current Ubuntu 24.04 LTS build,
/// which the lab setup script expects.
const IMAGE_FAMILY: &str = "ubuntu-2404-lts-amd64";

/// [`IMAGE_FAMILY`] as people call it.
const IMAGE_DESCRIPTION: &str = "Ubuntu 24.04 LTS";

/// The project that publishes [`IMAGE_FAMILY`].
const IMAGE_PROJECT: &str = "ubuntu-os-cloud";

/// The API scopes of the instance's service account, as in the lab's
/// instance recipe (StanfordHPDS `nero_setup`).
const SCOPES: [&str; 8] = [
    "https://www.googleapis.com/auth/devstorage.read_only",
    "https://www.googleapis.com/auth/logging.write",
    "https://www.googleapis.com/auth/monitoring.write",
    "https://www.googleapis.com/auth/service.management.readonly",
    "https://www.googleapis.com/auth/servicecontrol",
    "https://www.googleapis.com/auth/trace.append",
    "https://www.googleapis.com/auth/bigquery",
    "https://www.googleapis.com/auth/cloud-platform",
];

/// The longest instance name GCE accepts.
const MAX_INSTANCE_NAME: usize = 63;

/// The line the lab setup script prints just before it reboots the
/// instance to finish the system updates.
pub(crate) const REBOOT_NOTICE: &str = "Rebooting to finish the system updates";

/// The most ssh probes `hpds gcp setup` runs on a new instance.
const SSH_ATTEMPTS: u32 = 30;

/// The pause between ssh probes.
const SSH_DELAY: Duration = Duration::from_secs(10);

/// The longest `hpds gcp setup` keeps probing.
const SSH_LIMIT: Duration = Duration::from_secs(300);

/// Everything `gcloud compute instances create` needs for a new instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewInstance {
    /// The GCP project id.
    pub project: String,
    /// The zone to create it in.
    pub zone: String,
    /// The instance name.
    pub instance: String,
    /// The machine type.
    pub machine_type: String,
    /// The boot disk size in GB.
    pub disk_size_gb: u32,
}

impl NewInstance {
    /// The registry entry for the instance once it exists.
    pub(crate) fn saved(&self) -> SavedInstance {
        SavedInstance {
            project: self.project.clone(),
            zone: self.zone.clone(),
            instance: self.instance.clone(),
        }
    }
}

/// Whether `c` may appear in a GCE resource name.
fn is_name_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// Why `name` cannot name a new GCE instance, if it cannot: it must start
/// with a lowercase letter, hold only lowercase letters, digits, and
/// hyphens, be at most 63 characters long, and not end with a hyphen.
fn instance_name_problem(name: &str) -> Option<&'static str> {
    match name.chars().next() {
        None => Some("is empty"),
        Some(first) if !first.is_ascii_lowercase() => Some("must start with a lowercase letter"),
        _ if !name.chars().all(is_name_char) => {
            Some("may contain only lowercase letters, digits, and hyphens")
        }
        _ if name.len() > MAX_INSTANCE_NAME => Some("is longer than 63 characters"),
        _ if name.ends_with('-') => Some("must not end with a hyphen"),
        _ => None,
    }
}

/// A new instance's name as typed, trimmed and checked against the GCE
/// naming rules. `label` names where it came from in the error
/// (`--instance`, or the prompt).
pub(crate) fn validate_instance_name(label: &str, raw: &str) -> anyhow::Result<String> {
    let name = raw.trim();
    match instance_name_problem(name) {
        None => Ok(name.to_string()),
        Some(problem) => Err(anyhow::anyhow!("{label} {name:?} {problem}")).hint(
            "GCE instance names start with a lowercase letter, hold only lowercase letters, \
             digits, and hyphens, are at most 63 characters long, and do not end with a hyphen \
             (for example `--instance my-workbench`)",
        ),
    }
}

/// `raw` trimmed, when it is a non-empty GCE word (lowercase letters,
/// digits, and hyphens, not starting with a hyphen); otherwise an error
/// naming `label` with `hint`.
fn gce_word(label: &str, raw: &str, hint: &str) -> anyhow::Result<String> {
    let value = raw.trim();
    let problem = if value.is_empty() {
        Some("is empty")
    } else if value.starts_with('-') {
        Some("starts with `-`")
    } else if !value.chars().all(is_name_char) {
        Some("may contain only lowercase letters, digits, and hyphens")
    } else {
        None
    };
    match problem {
        None => Ok(value.to_string()),
        Some(problem) => Err(anyhow::anyhow!("{label} {value:?} {problem}")).hint(hint),
    }
}

/// A zone as typed (`--zone`, or the prompt, named by `label`), trimmed
/// and checked.
pub(crate) fn validate_zone(label: &str, raw: &str) -> anyhow::Result<String> {
    gce_word(
        label,
        raw,
        "pass a zone such as us-west1-c with --zone; list them with `gcloud compute zones list`",
    )
}

/// A machine type as typed (`--machine-type`, or the prompt, named by
/// `label`), trimmed and checked.
pub(crate) fn validate_machine_type(label: &str, raw: &str) -> anyhow::Result<String> {
    gce_word(
        label,
        raw,
        "pass a machine type such as n1-standard-8 with --machine-type; list a zone's types \
         with `gcloud compute machine-types list --zones <ZONE>`",
    )
}

/// A boot disk size in GB as typed: a whole number from 10 to 65536. The
/// error is the reason alone, as clap shows it after the flag and value.
pub(crate) fn parse_disk_size(raw: &str) -> Result<u32, String> {
    let reason =
        || format!("must be a whole number of GB from {MIN_DISK_SIZE_GB} to {MAX_DISK_SIZE_GB}");
    let size: u32 = raw.trim().parse().map_err(|_| reason())?;
    if (MIN_DISK_SIZE_GB..=MAX_DISK_SIZE_GB).contains(&size) {
        Ok(size)
    } else {
        Err(reason())
    }
}

/// `gcloud compute instances create` for `new`: the lab's instance recipe
/// (StanfordHPDS `nero_setup`), with the boot image taken from the Ubuntu
/// 24.04 LTS image family so a new instance starts from a current build.
pub(crate) fn create_args(new: &NewInstance) -> Vec<String> {
    vec![
        "compute".into(),
        "instances".into(),
        "create".into(),
        new.instance.clone(),
        format!("--project={}", new.project),
        format!("--zone={}", new.zone),
        format!("--machine-type={}", new.machine_type),
        "--network-interface=network-tier=PREMIUM,stack-type=IPV4_ONLY".into(),
        "--maintenance-policy=MIGRATE".into(),
        "--provisioning-model=STANDARD".into(),
        format!("--scopes={}", SCOPES.join(",")),
        "--tags=ssh".into(),
        format!(
            "--create-disk=auto-delete=yes,boot=yes,device-name={},image-family={IMAGE_FAMILY},\
             image-project={IMAGE_PROJECT},mode=rw,size={},type=pd-balanced",
            new.instance, new.disk_size_gb
        ),
        "--no-shielded-secure-boot".into(),
        "--shielded-vtpm".into(),
        "--shielded-integrity-monitoring".into(),
        "--labels=goog-ec-src=vm_add-gcloud".into(),
        "--reservation-affinity=any".into(),
    ]
}

/// `gcloud` followed by `args`, each word shell-quoted, as a command a
/// shell can run: the words before the first flag on the first line, then
/// one flag per line, joined with backslash continuations.
pub(crate) fn render_command(args: &[String]) -> String {
    let split = args
        .iter()
        .position(|arg| arg.starts_with("--"))
        .unwrap_or(args.len());
    let (head, flags) = args.split_at(split);
    let first = std::iter::once("gcloud".to_string())
        .chain(head.iter().map(|word| shell_word(word)))
        .collect::<Vec<_>>()
        .join(" ");
    std::iter::once(first)
        .chain(flags.iter().map(|flag| format!("  {}", shell_word(flag))))
        .collect::<Vec<_>>()
        .join(" \\\n")
}

/// How long `hpds gcp setup` keeps probing a new instance over ssh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SshWait {
    /// The most probes to run.
    pub attempts: u32,
    /// The pause between probes.
    pub delay: Duration,
    /// The longest time to keep probing.
    pub limit: Duration,
}

impl SshWait {
    /// Whether to probe again after `attempts_made` failed probes,
    /// `elapsed` after the first started: until either limit is reached.
    pub(crate) fn keep_trying(&self, attempts_made: u32, elapsed: Duration) -> bool {
        attempts_made < self.attempts && elapsed < self.limit
    }
}

/// How long to wait for ssh on a new instance: up to 30 probes, 10 seconds
/// apart, for at most 5 minutes. The internal `HPDS_GCP_SSH_RETRY_DELAY_MS`
/// override (milliseconds) replaces the pause; the test suite sets it to 0.
pub(crate) fn ssh_wait() -> SshWait {
    ssh_wait_from(std::env::var_os("HPDS_GCP_SSH_RETRY_DELAY_MS"))
}

/// Pure core of [`ssh_wait`], factored out so tests never mutate
/// process-global environment variables. An override that is not a whole
/// number of milliseconds is ignored.
fn ssh_wait_from(delay_ms: Option<OsString>) -> SshWait {
    let delay = delay_ms
        .as_deref()
        .and_then(|value| value.to_str())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(SSH_DELAY, Duration::from_millis);
    SshWait {
        attempts: SSH_ATTEMPTS,
        delay,
        limit: SSH_LIMIT,
    }
}

/// Watches the setup script's output, chunk by chunk as it arrives, for
/// [`REBOOT_NOTICE`], which may be split across chunks.
#[derive(Debug, Default)]
pub(crate) struct RebootWatch {
    /// The end of the output so far, too short to hold the notice.
    tail: Vec<u8>,
    seen: bool,
}

impl RebootWatch {
    /// Look at the next `chunk` of output.
    pub(crate) fn feed(&mut self, chunk: &[u8]) {
        if self.seen {
            return;
        }
        let notice = REBOOT_NOTICE.as_bytes();
        let mut window = std::mem::take(&mut self.tail);
        window.extend_from_slice(chunk);
        if window.windows(notice.len()).any(|part| part == notice) {
            self.seen = true;
            return;
        }
        let keep = notice.len().saturating_sub(1).min(window.len());
        self.tail = window.split_off(window.len() - keep);
    }

    /// Whether the output so far announced a reboot.
    pub(crate) fn seen(&self) -> bool {
        self.seen
    }
}

/// How a run of the lab setup script ended, when that is not an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupEnd {
    /// The script finished and no reboot was announced.
    Finished,
    /// The script finished and is rebooting the instance.
    FinishedRebooting,
    /// The script announced a reboot and the connection then closed, as a
    /// reboot closes it; whether each step succeeded shows in the
    /// script's output.
    Rebooting,
}

/// How the setup run on `nickname` ended, given the exit `code` of its
/// `gcloud compute ssh` (`None` for a signal) and whether its output
/// announced a reboot ([`REBOOT_NOTICE`]).
///
/// The script reboots the instance after its last step when the system
/// updates need it, whether or not the steps succeeded. The reboot can end
/// the session before the script's exit status comes back, so ssh exits
/// with 255; it can also come back first. Exit 255 without the notice is a
/// connection that failed or dropped, with the script maybe still running
/// (see [`script_failure`]).
pub(crate) fn setup_outcome(
    code: Option<i32>,
    reboot_announced: bool,
    nickname: &str,
) -> anyhow::Result<SetupEnd> {
    script_outcome(LabScript::Setup, code, reboot_announced, false, nickname)
}

/// How the run of `script` on `nickname` ended (see [`setup_outcome`],
/// which this generalizes to `hpds gcp update`). `brought_up` says whether
/// hpds just started or resumed the instance.
pub(crate) fn script_outcome(
    script: LabScript,
    code: Option<i32>,
    reboot_announced: bool,
    brought_up: bool,
    nickname: &str,
) -> anyhow::Result<SetupEnd> {
    match (code, reboot_announced) {
        (Some(0), false) => Ok(SetupEnd::Finished),
        (Some(0), true) => Ok(SetupEnd::FinishedRebooting),
        (Some(255), true) => Ok(SetupEnd::Rebooting),
        (Some(code), true) => {
            let nick = shell_word(nickname);
            let noun = script.noun();
            let next = match script {
                LabScript::Update => format!("rerun `hpds gcp update {nick}`"),
                LabScript::Setup => format!("finish the setup with `hpds gcp update {nick}`"),
            };
            Err(anyhow::anyhow!(
                "the {noun} of `{nickname}` did not finish: `gcloud compute ssh` exited with \
                 status {code}, and the {noun} script is rebooting the instance"
            ))
            .hint(format!(
                "wait a minute or two for it to come back, check {SETUP_LOG} on the instance \
                 (connect with `hpds gcp ssh {nick}`), then {next}"
            ))
        }
        (code, _) => Err(script_failure(script, code, brought_up, nickname)),
    }
}

/// `items` as an English list: `a`, `a and b`, or `a, b, and c`.
pub(crate) fn english_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// The error for a run that cannot prompt and lacks answers, if it lacks
/// any: the project and instance name always need flags, and the
/// confirmation to create a billable instance needs `--yes` unless the
/// run is a `--plan`. The other settings have defaults.
pub(crate) fn missing_answers(
    project: bool,
    instance: bool,
    yes: bool,
    plan: bool,
) -> Option<anyhow::Error> {
    let mut missing = Vec::new();
    if !project {
        missing.push("the project (--project)");
    }
    if !instance {
        missing.push("the instance name (--instance)");
    }
    if !yes && !plan {
        missing.push("confirmation to create a billable VM (--yes)");
    }
    if missing.is_empty() {
        return None;
    }
    let last_flag = if plan { "--plan" } else { "--yes" };
    let usage = format!("hpds gcp setup --project <PROJECT> --instance <INSTANCE> {last_flag}");
    let hint = if plan {
        format!("pass every answer as a flag: `{usage}`")
    } else {
        format!(
            "pass every answer as a flag: `{usage}`, or use --plan instead of --yes to print the \
             create command without creating anything"
        )
    };
    Some(
        Err::<(), _>(anyhow::anyhow!(
            "hpds is running non-interactively, so it cannot ask for {}",
            english_list(&missing)
        ))
        .hint(hint)
        .unwrap_err(),
    )
}

/// The error for a `gcloud compute instances create` of `new` that exited
/// with the failure `code`, or by a signal when `code` is `None`, quoting
/// gcloud's complaint from its captured `stderr`. Nothing is saved before
/// the create succeeds; an interrupted create may still finish on GCP's
/// side, so its hint says how to check and save it.
pub(crate) fn create_failure(new: &NewInstance, code: Option<i32>, stderr: &str) -> anyhow::Error {
    let how = match code {
        Some(code) => format!("exited with status {code}"),
        None => "was interrupted".to_string(),
    };
    let headline = format!(
        "could not create `{}` in {}, project {}: `gcloud compute instances create` {how}",
        new.instance, new.zone, new.project
    );
    let hint = match code {
        Some(_) => "nothing was saved. Fix what gcloud reports (for example, choose another \
             --instance name or --zone), then rerun `hpds gcp setup`"
            .to_string(),
        None => {
            let project = shell_word(&new.project);
            let instance = shell_word(&new.instance);
            format!(
                "the instance may have been created anyway: check with `gcloud compute instances \
                 list --project {project}`, and if it is there, save it with `hpds gcp add \
                 --project {project} --instance {instance} --zone {}` and finish its setup with \
                 `hpds gcp update {instance}`; otherwise rerun `hpds gcp setup`",
                shell_word(&new.zone)
            )
        }
    };
    Err::<(), _>(quoted_failure(headline, stderr))
        .hint(hint)
        .unwrap_err()
}

/// Whether `line` of a failed `gcloud compute ssh` is gcloud's own
/// progress or a warning rather than what went wrong.
pub(crate) fn is_gcloud_chatter(line: &str) -> bool {
    const PREFIXES: [&str; 7] = [
        "Updating project ssh metadata",
        "Updating instance ssh metadata",
        "Waiting for SSH key to propagate",
        "Using private SSH key",
        "External IP address was not found",
        "Warning: Permanently added",
        "WARNING:",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

/// Whether `line` is gcloud's closing report that ssh failed, which says
/// only that ssh exited with an error.
pub(crate) fn is_ssh_exit_report(line: &str) -> bool {
    line.starts_with("ERROR: (gcloud.compute.ssh)") && line.contains("exited with return code")
}

/// What a failed `gcloud compute ssh` says went wrong.
///
/// gcloud prints ssh's own complaint first, then (for some failures) a
/// troubleshooting recommendation, then `ERROR: (gcloud.compute.ssh)
/// [...ssh] exited with return code [255].` Over an IAP tunnel, the
/// tunnel's own `ERROR: (gcloud.compute.start-iap-tunnel) ...` line comes
/// before that, often after a warning paragraph. So the first `ERROR:`
/// line, with the indented lines that continue it, is quoted when it is
/// anything but that closing report. Otherwise the complaint is the last
/// line before the recommendation or the closing report that is not
/// gcloud's progress or a notice, and without one, gcloud's own error is
/// quoted (see [`complaint_lines`]).
pub(crate) fn ssh_complaint(stderr: &str) -> Vec<String> {
    let raw: Vec<&str> = stderr.lines().collect();
    if let Some(start) = raw
        .iter()
        .position(|line| line.trim().starts_with("ERROR:"))
        .filter(|&start| {
            raw.get(start)
                .is_some_and(|line| !is_ssh_exit_report(line.trim()))
        })
    {
        // The error and the indented lines that continue it.
        let error: Vec<&str> = raw
            .iter()
            .skip(start)
            .enumerate()
            .take_while(|(index, line)| *index == 0 || line.starts_with([' ', '\t']))
            .map(|(_, line)| *line)
            .collect();
        return complaint_lines(&error.join("\n"), 3);
    }
    let lines: Vec<&str> = raw.iter().map(|line| line.trim()).collect();
    let end = lines
        .iter()
        .position(|line| line.starts_with("Recommendation:") || line.starts_with("ERROR:"))
        .unwrap_or(lines.len());
    let complaint = lines
        .get(..end)
        .unwrap_or_default()
        .iter()
        .rev()
        .find(|line| !line.is_empty() && !is_gcloud_chatter(line));
    match complaint {
        Some(line) => vec![(*line).to_string()],
        None => complaint_lines(stderr, 3),
    }
}

/// One dim sentence, printed before the create starts, with the command
/// that saves the instance as `nickname` if the create is interrupted:
/// Ctrl-C ends hpds along with gcloud, so hpds cannot say it afterwards,
/// and GCP may finish the create anyway. `hpds gcp add` without `--zone`
/// looks the instance up, so it also says whether the instance exists;
/// `--name` is left out when the nickname is the instance name, which is
/// the default.
pub(crate) fn interrupt_note(new: &NewInstance, nickname: &str, use_color: bool) -> String {
    let mut command = format!(
        "hpds gcp add --project {} --instance {}",
        shell_word(&new.project),
        shell_word(&new.instance),
    );
    if nickname != new.instance {
        command.push_str(&format!(" --name {}", shell_word(nickname)));
    }
    crate::ui::paint(
        layout::DIM_STYLE,
        &format!("If setup is interrupted, save it with `{command}`."),
        use_color,
    )
}

/// The error for a new instance, saved as `nickname`, that did not accept
/// ssh connections in `attempts` probes; `last` is the last probe's
/// output, whose complaint the error quotes.
pub(crate) fn ssh_timeout_error(
    nickname: &str,
    attempts: u32,
    last: Option<&CommandOutput>,
) -> anyhow::Error {
    let nick = shell_word(nickname);
    let tries = if attempts == 1 { "try" } else { "tries" };
    let headline = format!(
        "`{nickname}` was created and saved, but it did not accept ssh connections after \
         {attempts} {tries}"
    );
    let detail = last
        .map(|output| ssh_complaint(&output.stderr))
        .unwrap_or_default();
    let complaint = last.and_then(|output| Complaint::of(&[&output.stderr]));
    let err = quoted_as(headline, &detail, complaint);
    Err::<(), _>(err)
        .hint(format!(
            "give it a minute, then install the software with `hpds gcp update {nick}`, or connect \
             with `hpds gcp ssh {nick}` to look into it"
        ))
        .unwrap_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    fn gamma() -> NewInstance {
        NewInstance {
            project: "example-lab-analysis".into(),
            zone: "us-west1-c".into(),
            instance: "gamma-box".into(),
            machine_type: "n1-standard-8".into(),
            disk_size_gb: 200,
        }
    }

    const SCOPES: &str = "--scopes=https://www.googleapis.com/auth/devstorage.read_only,\
        https://www.googleapis.com/auth/logging.write,\
        https://www.googleapis.com/auth/monitoring.write,\
        https://www.googleapis.com/auth/service.management.readonly,\
        https://www.googleapis.com/auth/servicecontrol,\
        https://www.googleapis.com/auth/trace.append,\
        https://www.googleapis.com/auth/bigquery,\
        https://www.googleapis.com/auth/cloud-platform";

    #[test]
    fn the_create_command_follows_the_lab_recipe() {
        assert_eq!(
            create_args(&gamma()),
            [
                "compute",
                "instances",
                "create",
                "gamma-box",
                "--project=example-lab-analysis",
                "--zone=us-west1-c",
                "--machine-type=n1-standard-8",
                "--network-interface=network-tier=PREMIUM,stack-type=IPV4_ONLY",
                "--maintenance-policy=MIGRATE",
                "--provisioning-model=STANDARD",
                SCOPES,
                "--tags=ssh",
                "--create-disk=auto-delete=yes,boot=yes,device-name=gamma-box,\
                 image-family=ubuntu-2404-lts-amd64,image-project=ubuntu-os-cloud,\
                 mode=rw,size=200,type=pd-balanced",
                "--no-shielded-secure-boot",
                "--shielded-vtpm",
                "--shielded-integrity-monitoring",
                "--labels=goog-ec-src=vm_add-gcloud",
                "--reservation-affinity=any",
            ]
        );
    }

    #[test]
    fn the_create_command_uses_the_chosen_settings() {
        let new = NewInstance {
            project: "lorem-ipsum-study".into(),
            zone: "us-east1-b".into(),
            instance: "delta".into(),
            machine_type: "e2-standard-4".into(),
            disk_size_gb: 50,
        };
        let args = create_args(&new);
        for expected in [
            "delta",
            "--project=lorem-ipsum-study",
            "--zone=us-east1-b",
            "--machine-type=e2-standard-4",
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "{expected}: {args:?}"
            );
        }
        let disk = args
            .iter()
            .find(|arg| arg.starts_with("--create-disk="))
            .unwrap();
        assert!(disk.contains("device-name=delta,"), "disk was: {disk}");
        assert!(disk.contains(",size=50,"), "disk was: {disk}");
    }

    #[test]
    fn the_new_instance_is_saved_by_project_zone_and_name() {
        assert_eq!(
            gamma().saved(),
            SavedInstance {
                project: "example-lab-analysis".into(),
                zone: "us-west1-c".into(),
                instance: "gamma-box".into(),
            }
        );
    }

    #[test]
    fn the_rendered_command_puts_each_flag_on_its_own_line() {
        let args: Vec<String> = [
            "compute",
            "instances",
            "create",
            "gamma-box",
            "--zone=a b",
            "--x",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            render_command(&args),
            "gcloud compute instances create gamma-box \\\n  '--zone=a b' \\\n  --x"
        );
    }

    #[test]
    fn instance_names_follow_the_gce_rules() {
        for good in ["a", "gamma-box", "x1", &format!("a{}", "b".repeat(62))] {
            assert_eq!(
                validate_instance_name("--instance", good).unwrap(),
                good,
                "{good}"
            );
        }
        assert_eq!(
            validate_instance_name("--instance", "  gamma-box ").unwrap(),
            "gamma-box"
        );
        for bad in [
            "",
            "   ",
            "Gamma",
            "1box",
            "-box",
            "box-",
            "my_box",
            "my box",
            "box.example",
            &format!("a{}", "b".repeat(63)),
        ] {
            let err = validate_instance_name("--instance", bad).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("--instance"), "{bad:?}: {out}");
            assert!(out.contains("hint:"), "{bad:?}: {out}");
        }
    }

    #[test]
    fn instance_name_errors_say_which_rule_failed() {
        let message = |name: &str| {
            format!(
                "{:#}",
                validate_instance_name("--instance", name).unwrap_err()
            )
        };
        assert!(message("Gamma").contains("lowercase letter"));
        assert!(message("box-").contains("hyphen"));
        assert!(message(&"a".repeat(64)).contains("63"));
        assert!(message("my_box").contains("lowercase letters, digits, and hyphens"));
    }

    #[test]
    fn zones_and_machine_types_are_gce_words() {
        assert_eq!(
            validate_zone("--zone", " us-west1-c ").unwrap(),
            "us-west1-c"
        );
        assert_eq!(
            validate_machine_type("--machine-type", "n2-custom-4-8192").unwrap(),
            "n2-custom-4-8192"
        );
        for bad in ["", "-x", "US-WEST1", "us west1", "us-west1-c,size=1"] {
            let out = render_error(&validate_zone("--zone", bad).unwrap_err(), false);
            assert!(out.contains("--zone"), "{bad:?}: {out}");
            assert!(out.contains("gcloud compute zones list"), "{bad:?}: {out}");
            let out = render_error(
                &validate_machine_type("--machine-type", bad).unwrap_err(),
                false,
            );
            assert!(out.contains("--machine-type"), "{bad:?}: {out}");
            assert!(
                out.contains("gcloud compute machine-types list"),
                "{bad:?}: {out}"
            );
        }
    }

    #[test]
    fn disk_sizes_are_whole_gigabytes_in_range() {
        assert_eq!(parse_disk_size("200"), Ok(200));
        assert_eq!(parse_disk_size(" 10 "), Ok(10));
        assert_eq!(parse_disk_size("65536"), Ok(65_536));
        for bad in ["", "9", "65537", "-5", "1.5", "200GB", "lots"] {
            let err = parse_disk_size(bad).unwrap_err();
            assert!(err.contains("10 to 65536"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn the_ssh_wait_lasts_a_few_minutes() {
        let wait = ssh_wait_from(None);
        assert_eq!(wait.delay, Duration::from_secs(10));
        assert_eq!(wait.limit, Duration::from_secs(300));
        assert_eq!(wait.attempts, 30);
    }

    #[test]
    fn the_ssh_wait_delay_can_be_overridden_for_tests() {
        assert_eq!(ssh_wait_from(Some("0".into())).delay, Duration::ZERO);
        assert_eq!(
            ssh_wait_from(Some("250".into())).delay,
            Duration::from_millis(250)
        );
        assert_eq!(
            ssh_wait_from(Some("soon".into())).delay,
            Duration::from_secs(10)
        );
    }

    #[test]
    fn the_ssh_wait_stops_at_the_attempt_or_time_limit() {
        let wait = ssh_wait_from(None);
        assert!(wait.keep_trying(1, Duration::from_secs(10)));
        assert!(wait.keep_trying(29, Duration::from_secs(290)));
        assert!(!wait.keep_trying(30, Duration::from_secs(10)));
        assert!(!wait.keep_trying(3, Duration::from_secs(300)));
    }

    #[test]
    fn a_reboot_notice_is_seen_even_when_split_across_chunks() {
        let output =
            format!("Installing hpds... done\n\n{REBOOT_NOTICE}. Reconnect in a minute or two.\n");
        for split in 0..output.len() {
            let (first, second) = output.as_bytes().split_at(split);
            let mut watch = RebootWatch::default();
            watch.feed(first);
            watch.feed(second);
            assert!(watch.seen(), "split at {split}");
        }
        let mut watch = RebootWatch::default();
        for byte in output.as_bytes() {
            watch.feed(std::slice::from_ref(byte));
        }
        assert!(watch.seen());
    }

    #[test]
    fn output_without_the_notice_announces_no_reboot() {
        let mut watch = RebootWatch::default();
        watch.feed(b"Installing hpds... done\nRebooting");
        watch.feed(b" later, maybe\n");
        assert!(!watch.seen());
    }

    #[test]
    fn a_finished_setup_without_a_reboot_is_finished() {
        assert_eq!(
            setup_outcome(Some(0), false, "gamma").unwrap(),
            SetupEnd::Finished
        );
    }

    #[test]
    fn an_announced_reboot_is_expected() {
        assert_eq!(
            setup_outcome(Some(0), true, "gamma").unwrap(),
            SetupEnd::FinishedRebooting
        );
        assert_eq!(
            setup_outcome(Some(255), true, "gamma").unwrap(),
            SetupEnd::Rebooting
        );
    }

    #[test]
    fn a_lost_connection_without_a_reboot_notice_is_a_hedged_error() {
        let out = render_error(
            &setup_outcome(Some(255), false, "gamma").unwrap_err(),
            false,
        );
        assert!(out.contains("failed or was lost"), "out was: {out}");
        assert!(out.contains("may not have started"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
    }

    #[test]
    fn a_failed_setup_points_at_the_log_and_update() {
        let out = render_error(&setup_outcome(Some(1), false, "gamma").unwrap_err(), false);
        assert!(out.contains("status 1"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
    }

    #[test]
    fn a_failed_setup_that_reboots_says_both() {
        let out = render_error(&setup_outcome(Some(1), true, "gamma").unwrap_err(), false);
        assert!(out.contains("status 1"), "out was: {out}");
        assert!(out.contains("rebooting"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh gamma"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
    }

    #[test]
    fn an_interrupted_setup_may_still_be_running() {
        for reboot in [false, true] {
            let out = render_error(&setup_outcome(None, reboot, "gamma").unwrap_err(), false);
            assert!(out.contains("interrupted"), "out was: {out}");
            assert!(out.contains("may still be running"), "out was: {out}");
            assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
        }
    }

    #[test]
    fn an_update_that_reboots_is_expected_too() {
        assert_eq!(
            script_outcome(LabScript::Update, Some(0), false, false, "alpha").unwrap(),
            SetupEnd::Finished
        );
        assert_eq!(
            script_outcome(LabScript::Update, Some(255), true, false, "alpha").unwrap(),
            SetupEnd::Rebooting
        );
    }

    #[test]
    fn failed_updates_name_the_update_and_rerun_it() {
        let out = render_error(
            &script_outcome(LabScript::Update, Some(1), true, false, "alpha").unwrap_err(),
            false,
        );
        assert!(
            out.contains("the update of `alpha` did not finish"),
            "out was: {out}"
        );
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
        let out = render_error(
            &script_outcome(LabScript::Update, Some(255), false, true, "alpha").unwrap_err(),
            false,
        );
        assert!(out.contains("sshd"), "out was: {out}");
    }

    #[test]
    fn a_non_interactive_run_with_every_answer_has_nothing_missing() {
        assert!(missing_answers(true, true, true, false).is_none());
        assert!(missing_answers(true, true, false, true).is_none());
    }

    #[test]
    fn a_non_interactive_run_names_every_missing_flag() {
        let out = render_error(&missing_answers(false, false, false, false).unwrap(), false);
        for flag in ["--project", "--instance", "--yes", "non-interactively"] {
            assert!(out.contains(flag), "{flag}: {out}");
        }
        assert!(
            out.contains("hpds gcp setup --project <PROJECT> --instance <INSTANCE> --yes"),
            "out was: {out}"
        );
        let out = render_error(&missing_answers(true, true, false, false).unwrap(), false);
        assert!(out.contains("--yes"), "out was: {out}");
        assert!(out.contains("--plan"), "out was: {out}");
        let first = out.lines().next().unwrap();
        assert!(!first.contains("--project"), "out was: {out}");
    }

    #[test]
    fn a_plan_needs_the_project_and_instance_but_no_confirmation() {
        let out = render_error(&missing_answers(true, false, false, true).unwrap(), false);
        let first = out.lines().next().unwrap();
        assert!(first.contains("--instance"), "out was: {out}");
        assert!(!first.contains("--yes"), "out was: {out}");
        assert!(out.contains("--plan"), "out was: {out}");
    }

    #[test]
    fn a_failed_create_saved_nothing_and_says_to_rerun_setup() {
        let out = render_error(&create_failure(&gamma(), Some(1), QUOTA), false);
        assert!(out.contains("gamma-box"), "out was: {out}");
        assert!(out.contains("status 1"), "out was: {out}");
        assert!(out.contains("nothing was saved"), "out was: {out}");
        assert!(out.contains("hpds gcp setup"), "out was: {out}");
    }

    const QUOTA: &str = "WARNING: You have selected a disk size of under [200GB].\n\
        ERROR: (gcloud.compute.instances.create) Could not fetch resource:\n \
        - Quota 'CPUS' exceeded.  Limit: 8.0 in region us-west1.\n";

    #[test]
    fn a_failed_create_quotes_gcloud_complaint() {
        let out = render_error(&create_failure(&gamma(), Some(1), QUOTA), false);
        assert!(
            out.contains("caused by: Could not fetch resource:\n"),
            "out was: {out}"
        );
        assert!(
            out.contains("- Quota 'CPUS' exceeded.  Limit: 8.0 in region us-west1."),
            "out was: {out}"
        );
        assert!(!out.contains("WARNING"), "out was: {out}");
        assert!(!out.contains("message above"), "out was: {out}");
    }

    #[test]
    fn an_interrupted_create_says_how_to_check_and_save_it() {
        let out = render_error(&create_failure(&gamma(), None, ""), false);
        assert!(out.contains("interrupted"), "out was: {out}");
        assert!(
            out.contains("gcloud compute instances list --project example-lab-analysis"),
            "out was: {out}"
        );
        assert!(
            out.contains(
                "hpds gcp add --project example-lab-analysis --instance gamma-box --zone us-west1-c"
            ),
            "out was: {out}"
        );
    }

    const SSH_REFUSED: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-refused.stderr");

    #[test]
    fn the_ssh_complaint_comes_before_gcloud_recommendation_and_error() {
        assert_eq!(
            ssh_complaint(SSH_REFUSED),
            ["ssh: connect to host 203.0.113.10 port 22: Connection refused"]
        );
    }

    const SSH_IAP_FAILED: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-iap-failed.stderr");

    #[test]
    fn an_iap_tunnel_error_is_quoted_instead_of_a_warning_paragraph() {
        assert_eq!(
            ssh_complaint(SSH_IAP_FAILED),
            ["Error while connecting [4033: 'not authorized']."]
        );
    }

    #[test]
    fn the_ssh_complaint_skips_key_and_iap_notices() {
        let stderr = "External IP address was not found; defaulting to using IAP tunneling.\n\
            Using private SSH key /home/alice-example/.ssh/google_compute_engine to log in.\n\
            ERROR: (gcloud.compute.ssh) [/usr/bin/ssh] exited with return code [255].\n";
        assert_eq!(
            ssh_complaint(stderr),
            ["[/usr/bin/ssh] exited with return code [255]."]
        );
    }

    #[test]
    fn the_create_announces_how_to_recover_from_an_interruption_in_one_dim_line() {
        let note = interrupt_note(&gamma(), "gamma", false);
        assert_eq!(
            note,
            "If setup is interrupted, save it with `hpds gcp add --project example-lab-analysis \
             --instance gamma-box --name gamma`."
        );
        assert!(!note.contains('\n'));
        let colored = interrupt_note(&gamma(), "gamma", true);
        assert!(colored.contains("\x1b[2m"), "note was: {colored:?}");
        assert_eq!(strip_ansi(&colored), note);
    }

    #[test]
    fn the_interrupt_note_leaves_out_a_nickname_that_is_the_instance_name() {
        let note = interrupt_note(&gamma(), "gamma-box", false);
        assert!(note.ends_with("--instance gamma-box`."), "note was: {note}");
    }

    #[test]
    fn the_interrupt_note_quotes_what_a_shell_would_split() {
        let note = interrupt_note(&gamma(), "my box", false);
        assert!(note.contains("--name 'my box'"), "note was: {note}");
    }

    fn demo(machine_type: &str) -> NewInstance {
        NewInstance {
            project: "demo-project".into(),
            zone: "us-west1-c".into(),
            instance: "alice-demo".into(),
            machine_type: machine_type.into(),
            disk_size_gb: 500,
        }
    }

    #[test]
    fn the_plan_summary_describes_a_known_machine_type() {
        assert_eq!(
            plan_summary(&demo("n2d-standard-32"), "demo", false),
            "new instance alice-demo\n\
             \x20   project   demo-project\n\
             \x20   zone      us-west1-c\n\
             \x20   machine   n2d-standard-32 (32 vCPUs, 128 GB memory)\n\
             \x20   disk      500 GB, Ubuntu 24.04 LTS\n\
             \x20   nickname  demo\n\
             It is billed while it runs; stop it with `hpds gcp stop demo`."
        );
    }

    #[test]
    fn the_plan_summary_names_an_unknown_machine_type_alone() {
        let summary = plan_summary(&demo("e2-standard-4"), "demo", false);
        assert!(
            summary.contains("\n    machine   e2-standard-4\n"),
            "summary was:\n{summary}"
        );
    }

    /// `text` without its ANSI SGR sequences.
    fn strip_ansi(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn the_plan_summary_dims_its_keys_only_with_color() {
        let plain = plan_summary(&demo("n1-standard-8"), "demo", false);
        assert!(!plain.contains('\x1b'), "summary was: {plain:?}");
        let colored = plan_summary(&demo("n1-standard-8"), "demo", true);
        assert!(
            colored.contains(&crate::ui::paint(
                super::super::layout::DIM_STYLE,
                "project",
                true
            )),
            "summary was: {colored:?}"
        );
        assert_eq!(strip_ansi(&colored), plain);
    }

    #[test]
    fn known_machine_types_are_described_in_plain_words() {
        assert_eq!(
            machine_description("n1-standard-8").as_deref(),
            Some("8 vCPUs, 30 GB memory")
        );
        assert_eq!(
            machine_description("n2d-highmem-16").as_deref(),
            Some("16 vCPUs, 128 GB memory")
        );
        assert_eq!(machine_description("e2-standard-4"), None);
    }

    #[test]
    fn the_machine_type_list_starts_with_the_default_and_ends_with_other() {
        let choices = machine_type_choices();
        let labels: Vec<String> = choices.iter().map(ToString::to_string).collect();
        assert_eq!(
            labels,
            [
                "n1-standard-8: 8 vCPUs, 30 GB memory (default)",
                "n2d-standard-16: 16 vCPUs, 64 GB memory",
                "n2d-standard-32: 32 vCPUs, 128 GB memory",
                "n2d-highmem-16: 16 vCPUs, 128 GB memory",
                "Other...",
            ]
        );
        assert!(
            matches!(choices.first(), Some(MachineChoice::Known(first)) if first.name == DEFAULT_MACHINE_TYPE),
            "choices were: {choices:?}"
        );
        assert_eq!(choices.last(), Some(&MachineChoice::Other));
    }

    #[test]
    fn every_known_machine_type_is_a_valid_machine_type() {
        for known in &KNOWN_MACHINE_TYPES {
            assert_eq!(
                validate_machine_type("--machine-type", known.name).unwrap(),
                known.name
            );
        }
    }

    #[test]
    fn every_setup_question_explains_itself_in_a_full_sentence() {
        for explanation in [
            PROJECT_EXPLANATION,
            INSTANCE_NAME_EXPLANATION,
            ZONE_EXPLANATION,
            MACHINE_TYPE_EXPLANATION,
            OTHER_MACHINE_TYPE_EXPLANATION,
            DISK_SIZE_EXPLANATION,
            NICKNAME_EXPLANATION,
        ] {
            assert!(!explanation.contains('\n'), "{explanation}");
            assert!(
                explanation.chars().count() < 80,
                "must fit on one line: {explanation}"
            );
            assert!(
                explanation.starts_with(|c: char| c.is_ascii_uppercase()),
                "must start with a capital letter: {explanation}"
            );
            assert!(
                explanation.ends_with('.'),
                "must end with a period: {explanation}"
            );
            // inquire's own key hints say how to move and filter.
            assert!(!explanation.contains("type to filter"), "{explanation}");
            assert!(!explanation.contains("Enter to choose"), "{explanation}");
        }
        assert!(
            INSTANCE_NAME_EXPLANATION.contains("Lowercase letters, digits, and hyphens"),
            "{INSTANCE_NAME_EXPLANATION}"
        );
        assert!(INSTANCE_NAME_EXPLANATION.contains("<your-name>-<project>"));
        assert!(
            MACHINE_TYPE_EXPLANATION.contains("n2d types are not in every zone"),
            "{MACHINE_TYPE_EXPLANATION}"
        );
        assert_eq!(
            ZONE_EXPLANATION,
            "Where the VM runs; us-west1-c (Oregon) is closest to Stanford."
        );
        assert!(ZONE_EXPLANATION.contains(DEFAULT_ZONE));
        assert!(
            DISK_SIZE_EXPLANATION.contains(&format!("{MIN_DISK_SIZE_GB} to {MAX_DISK_SIZE_GB}")),
            "{DISK_SIZE_EXPLANATION}"
        );
        assert!(
            NICKNAME_EXPLANATION.contains("hpds gcp ssh <NICK>"),
            "{NICKNAME_EXPLANATION}"
        );
        assert!(
            OTHER_MACHINE_TYPE_EXPLANATION.contains("e2-standard-4"),
            "{OTHER_MACHINE_TYPE_EXPLANATION}"
        );
    }

    #[test]
    fn prompt_guidance_carries_what_the_explanations_leave_out_without_flags() {
        for rule in ["lowercase letter", "63", "do not end with a hyphen"] {
            assert!(
                INSTANCE_NAME_RULES.contains(rule),
                "{rule}: {INSTANCE_NAME_RULES}"
            );
        }
        let machine = machine_type_guidance("us-east1-b");
        assert!(
            machine.contains("`gcloud compute machine-types list --zones us-east1-b`"),
            "{machine}"
        );
        assert!(
            ZONE_GUIDANCE.contains("gcloud compute zones list"),
            "{ZONE_GUIDANCE}"
        );
        for guidance in [
            INSTANCE_NAME_RULES,
            ZONE_GUIDANCE,
            &machine,
            NICKNAME_GUIDANCE,
        ] {
            assert!(!guidance.contains("--instance"), "{guidance}");
            assert!(!guidance.contains("--machine-type"), "{guidance}");
            assert!(!guidance.contains("--zone "), "{guidance}");
            assert!(!guidance.contains("--name"), "{guidance}");
            assert!(!guidance.contains("pass "), "{guidance}");
        }
    }

    #[test]
    fn flag_hints_stay_worded_for_flags() {
        let out = crate::ui::render_error(
            &validate_instance_name("--instance", "my-box-").unwrap_err(),
            false,
        );
        assert!(out.contains("--instance my-workbench"), "{out}");
        let out = crate::ui::render_error(
            &validate_machine_type("--machine-type", "E2").unwrap_err(),
            false,
        );
        assert!(out.contains("with --machine-type"), "{out}");
    }

    #[test]
    fn the_ssh_complaint_skips_gcloud_progress_lines() {
        let stderr = "Updating project ssh metadata...done.\n\
            Waiting for SSH key to propagate.\n\
            Warning: Permanently added 'compute.123' (ED25519) to the list of known hosts.\n\
            alice@203.0.113.10: Permission denied (publickey).\n\
            ERROR: (gcloud.compute.ssh) [/usr/bin/ssh] exited with return code [255].\n";
        assert_eq!(
            ssh_complaint(stderr),
            ["alice@203.0.113.10: Permission denied (publickey)."]
        );
    }

    #[test]
    fn without_an_ssh_complaint_gcloud_error_is_quoted() {
        let stderr = "ERROR: (gcloud.compute.ssh) Could not fetch resource:\n - The resource was not found\n";
        assert_eq!(
            ssh_complaint(stderr),
            ["Could not fetch resource:", "- The resource was not found"]
        );
        assert!(ssh_complaint("").is_empty());
    }

    #[test]
    fn an_ssh_timeout_quotes_the_last_complaint_and_points_at_update() {
        let last = CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: SSH_REFUSED.into(),
        };
        let out = render_error(&ssh_timeout_error("gamma", 30, Some(&last)), false);
        assert!(out.contains("30"), "out was: {out}");
        assert!(
            out.contains(
                "caused by: ssh: connect to host 203.0.113.10 port 22: Connection refused"
            ),
            "out was: {out}"
        );
        assert!(!out.contains("return code"), "out was: {out}");
        assert!(!out.contains("Recommendation"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh gamma"), "out was: {out}");
        let out = render_error(&ssh_timeout_error("gamma", 1, None), false);
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn an_ssh_timeout_after_refusals_explains_the_stanford_network() {
        let last = CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: include_str!(
                "../../tests/fixtures/tool-output/gcloud/compute-ssh-vpc-sc.stderr"
            )
            .into(),
        };
        let out = render_error(&ssh_timeout_error("gamma", 30, Some(&last)), false);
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
}
