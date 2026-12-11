//! What `hpds gcp setup` builds and decides: the new instance's settings
//! and their checks, the `gcloud compute instances create` command line,
//! how long to keep waiting for ssh, and how the run of the lab setup
//! script ended. Everything here is pure; the command layer runs gcloud.

use std::ffi::OsString;
use std::time::Duration;

use crate::install::CommandOutput;

use super::registry::SavedInstance;

/// The zone a new instance goes in unless `--zone` names another.
pub(crate) const DEFAULT_ZONE: &str = "us-west1-c";

/// The machine type of a new instance unless `--machine-type` names
/// another: 8 vCPUs and 30 GB of memory.
pub(crate) const DEFAULT_MACHINE_TYPE: &str = "n1-standard-8";

/// The boot disk size of a new instance, in GB, unless `--disk-size` gives
/// another.
pub(crate) const DEFAULT_DISK_SIZE_GB: u32 = 200;

/// The line the lab setup script prints just before it reboots the
/// instance to finish the system updates.
pub(crate) const REBOOT_NOTICE: &str = "Rebooting to finish the system updates";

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
        todo!()
    }
}

/// A new instance's name as typed, trimmed and checked against the GCE
/// naming rules. `label` names where it came from in the error.
pub(crate) fn validate_instance_name(label: &str, raw: &str) -> anyhow::Result<String> {
    let _ = (label, raw);
    todo!()
}

/// A zone as typed, trimmed and checked.
pub(crate) fn validate_zone(label: &str, raw: &str) -> anyhow::Result<String> {
    let _ = (label, raw);
    todo!()
}

/// A machine type as typed, trimmed and checked.
pub(crate) fn validate_machine_type(label: &str, raw: &str) -> anyhow::Result<String> {
    let _ = (label, raw);
    todo!()
}

/// A boot disk size in GB as typed.
pub(crate) fn parse_disk_size(raw: &str) -> Result<u32, String> {
    let _ = raw;
    todo!()
}

/// `gcloud compute instances create` for `new`.
pub(crate) fn create_args(new: &NewInstance) -> Vec<String> {
    let _ = new;
    todo!()
}

/// `gcloud` followed by `args`, shell-quoted, one flag per line.
pub(crate) fn render_command(args: &[String]) -> String {
    let _ = args;
    todo!()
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
    /// `elapsed` after the first started.
    pub(crate) fn keep_trying(&self, attempts_made: u32, elapsed: Duration) -> bool {
        let _ = (attempts_made, elapsed);
        todo!()
    }
}

/// Pure core of the ssh wait plan.
fn ssh_wait_from(delay_ms: Option<OsString>) -> SshWait {
    let _ = delay_ms;
    todo!()
}

/// Watches the setup script's output for [`REBOOT_NOTICE`].
#[derive(Debug, Default)]
pub(crate) struct RebootWatch {
    tail: Vec<u8>,
    seen: bool,
}

impl RebootWatch {
    /// Look at the next `chunk` of output.
    pub(crate) fn feed(&mut self, chunk: &[u8]) {
        let _ = (chunk, &mut self.tail);
        todo!()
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
    /// The script announced a reboot and the connection then closed.
    Rebooting,
}

/// How the setup run on `nickname` ended.
pub(crate) fn setup_outcome(
    code: Option<i32>,
    reboot_announced: bool,
    nickname: &str,
) -> anyhow::Result<SetupEnd> {
    let _ = (code, reboot_announced, nickname);
    todo!()
}

/// The error for a non-interactive run missing answers, if any are missing.
pub(crate) fn missing_answers(
    project: bool,
    instance: bool,
    yes: bool,
    plan: bool,
) -> Option<anyhow::Error> {
    let _ = (project, instance, yes, plan);
    todo!()
}

/// The error for a failed `gcloud compute instances create`.
pub(crate) fn create_failure(new: &NewInstance, code: Option<i32>) -> anyhow::Error {
    let _ = (new, code);
    todo!()
}

/// The error for a new instance that never accepted ssh connections.
pub(crate) fn ssh_timeout_error(
    nickname: &str,
    attempts: u32,
    last: Option<&CommandOutput>,
) -> anyhow::Error {
    let _ = (nickname, attempts, last);
    todo!()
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
        let out = render_error(&create_failure(&gamma(), Some(1)), false);
        assert!(out.contains("gamma-box"), "out was: {out}");
        assert!(out.contains("status 1"), "out was: {out}");
        assert!(out.contains("nothing was saved"), "out was: {out}");
        assert!(out.contains("hpds gcp setup"), "out was: {out}");
    }

    #[test]
    fn an_interrupted_create_says_how_to_check_and_save_it() {
        let out = render_error(&create_failure(&gamma(), None), false);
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

    #[test]
    fn an_ssh_timeout_quotes_the_last_complaint_and_points_at_update() {
        let last = CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: "ssh: connect to host 203.0.113.10 port 22: Connection refused\n".into(),
        };
        let out = render_error(&ssh_timeout_error("gamma", 30, Some(&last)), false);
        assert!(out.contains("30"), "out was: {out}");
        assert!(out.contains("Connection refused"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh gamma"), "out was: {out}");
        let out = render_error(&ssh_timeout_error("gamma", 1, None), false);
        assert!(out.contains("hint:"), "out was: {out}");
    }
}
