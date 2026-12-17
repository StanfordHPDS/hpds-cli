//! How `hpds gcp setup` and `hpds gcp update` decide how a lab script run
//! ended when the script reboots the instance: whether the instance came
//! back (its boot id changed), what the setup log on the instance says
//! about the last run, and the verdict and error that follow. Everything
//! here is pure; the command layer runs gcloud.

use crate::install::shell_word;
use crate::ui::HintExt;

use super::create::english_list;
use super::output::{RemoteLine, classify};
use super::remote::{LabScript, SETUP_LOG, steps_failed};

/// The boot id in the answer to the ssh probe
/// ([`super::remote::BOOT_ID_COMMAND`]), when it is one: a UUID such as
/// `0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60`, trimmed.
pub(crate) fn parse_boot_id(stdout: &str) -> Option<String> {
    let id = stdout.trim();
    let groups: Vec<&str> = id.split('-').collect();
    let shaped = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12]);
    let hex = groups
        .iter()
        .all(|group| group.chars().all(|c| c.is_ascii_hexdigit()));
    (shaped && hex).then(|| id.to_string())
}

/// Whether the probe's `stdout` shows a boot other than `old`: a readable
/// boot id that differs. The old id means the old system is still shutting
/// down.
pub(crate) fn is_new_boot(old: &str, stdout: &str) -> bool {
    parse_boot_id(stdout).is_some_and(|new| new != old)
}

/// What the setup log on the instance says about its last run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogVerdict {
    /// The run's tally says every step succeeded.
    Succeeded,
    /// The run's tally counts failures.
    Failed {
        /// How many steps succeeded.
        succeeded: usize,
        /// How many steps ran.
        total: usize,
        /// The titles of the steps marked failed, in order.
        failed: Vec<String>,
    },
    /// The run started but its log has no tally: it may not have finished.
    Unfinished,
}

/// The verdict of the last run in `log`, the end of the setup log: only the
/// lines after its last `hpds setup --profile <name>: N steps` opening line
/// count, since the log is appended across runs. `None` when no run starts
/// in `log`, such as an empty or unrelated log.
pub(crate) fn log_verdict(log: &str) -> Option<LogVerdict> {
    let lines: Vec<&str> = log
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let start = lines
        .iter()
        .rposition(|line| matches!(classify(line), RemoteLine::Header { .. }))?;
    let mut failed: Vec<String> = Vec::new();
    let mut tally = None;
    for line in lines.iter().skip(start + 1) {
        match classify(line) {
            RemoteLine::Step { title, ok: false } => {
                if !failed.iter().any(|known| known == title) {
                    failed.push(title.to_string());
                }
            }
            RemoteLine::Tally { succeeded, total } => tally = Some((succeeded, total)),
            _ => {}
        }
    }
    Some(match tally {
        None => LogVerdict::Unfinished,
        Some((succeeded, total)) if succeeded >= total => LogVerdict::Succeeded,
        Some((succeeded, total)) => LogVerdict::Failed {
            succeeded,
            total,
            failed,
        },
    })
}

/// How a lab script run ended, all things considered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Every step succeeded.
    Succeeded,
    /// Steps failed: the titles of those known, possibly none.
    Failed(Vec<String>),
    /// Nothing says how the steps ended.
    Unconfirmed,
    /// The output never showed the run starting, so the log's last
    /// section may belong to an earlier run, and nothing else says how
    /// the steps ended.
    Unattributed,
}

/// The verdict of a run whose output showed a failure when
/// `stream_failed`, and finished (a zero exit or its closing tally) when
/// `stream_finished`, given what its log says, if it could be read (see
/// [`log_verdict`]). A failure the output showed stands, and a failure or
/// success in the log wins. A log without a tally leaves the run
/// unconfirmed only when its output was cut short too.
pub(crate) fn decide(
    stream_failed: bool,
    stream_finished: bool,
    log: Option<LogVerdict>,
) -> Verdict {
    match log {
        Some(LogVerdict::Failed { failed, .. }) => Verdict::Failed(failed),
        _ if stream_failed => Verdict::Failed(Vec::new()),
        Some(LogVerdict::Succeeded) => Verdict::Succeeded,
        Some(LogVerdict::Unfinished) if stream_finished => Verdict::Succeeded,
        Some(LogVerdict::Unfinished) => Verdict::Unconfirmed,
        None if stream_finished => Verdict::Succeeded,
        None => Verdict::Unconfirmed,
    }
}

/// `check the log (connect with ...)` and what to do next for a run of
/// `script` on the instance saved as `nickname`.
fn log_and_next(script: LabScript, nickname: &str) -> (String, String) {
    let nick = shell_word(nickname);
    let next = match script {
        LabScript::Update => format!("rerun `hpds gcp update {nick}`"),
        LabScript::Setup => format!("finish the setup with `hpds gcp update {nick}`"),
    };
    (
        format!("check {SETUP_LOG} on the instance (connect with `hpds gcp ssh {nick}`)"),
        next,
    )
}

/// The error for a run of `script` on `nickname` that ended with
/// `verdict`, once the instance is back from its reboot; `None` when it
/// succeeded.
pub(crate) fn verdict_error(
    script: LabScript,
    nickname: &str,
    verdict: &Verdict,
) -> Option<anyhow::Error> {
    let noun = script.noun();
    let (check_log, next) = log_and_next(script, nickname);
    let (message, hint) = match verdict {
        Verdict::Succeeded => return None,
        Verdict::Failed(failed) if failed.is_empty() => {
            return Some(steps_failed(script, nickname, false));
        }
        Verdict::Failed(failed) => {
            let titles: Vec<&str> = failed.iter().map(String::as_str).collect();
            let steps = if titles.len() == 1 {
                "1 step failed"
            } else {
                &format!("{} steps failed", titles.len())
            };
            (
                format!(
                    "the {noun} of `{nickname}` did not finish: {steps} on the instance: {}",
                    english_list(&titles)
                ),
                format!("{check_log}, then {next}"),
            )
        }
        Verdict::Unconfirmed => (
            format!(
                "could not confirm that the {noun} of `{nickname}` finished: neither its output \
                 nor its log on the instance shows how its steps ended"
            ),
            format!("{check_log}, and if the {noun} did not finish, {next}"),
        ),
        Verdict::Unattributed => (
            format!(
                "could not confirm that the {noun} of `{nickname}` finished: its output never \
                 showed the {noun} starting, so hpds could not tell which run the last section \
                 of its log on the instance belongs to"
            ),
            format!("{check_log}, and if the {noun} did not finish, {next}"),
        ),
    };
    Some(
        Err::<(), _>(anyhow::anyhow!(message))
            .hint(hint)
            .unwrap_err(),
    )
}

/// The error for `nickname`, whose `script` run announced a reboot, when
/// it had not come back after `attempts` probes. `step_failed` says whether
/// the run's output already showed a failed step.
pub(crate) fn reboot_timeout_error(
    script: LabScript,
    nickname: &str,
    attempts: u32,
    step_failed: bool,
) -> anyhow::Error {
    let noun = script.noun();
    let (check_log, next) = log_and_next(script, nickname);
    let tries = if attempts == 1 { "try" } else { "tries" };
    let late = format!("`{nickname}` did not come back from its reboot after {attempts} {tries}");
    let (message, then) = if step_failed {
        (
            format!(
                "the {noun} of `{nickname}` did not finish: a step failed on the instance \
                 (marked ✗ above), and {late}"
            ),
            next,
        )
    } else {
        (late, format!("{next} if the {noun} did not finish"))
    };
    Err::<(), _>(anyhow::anyhow!(message))
        .hint(format!(
            "give it a few more minutes, {check_log}, then {then}"
        ))
        .unwrap_err()
}

/// The error for a reboot of `nickname` that `hpds gcp update` made once
/// the user asked for it, when the instance did not answer from a new boot
/// after `attempts` probes. The update itself had finished.
pub(crate) fn requested_reboot_timeout_error(nickname: &str, attempts: u32) -> anyhow::Error {
    let nick = shell_word(nickname);
    let tries = if attempts == 1 { "try" } else { "tries" };
    Err::<(), _>(anyhow::anyhow!(
        "`{nickname}` did not come back from its reboot after {attempts} {tries}; the update \
         itself finished"
    ))
    .hint(format!(
        "give it a few more minutes, then connect with `hpds gcp ssh {nick}`"
    ))
    .unwrap_err()
}

/// The error for a run of `script` on `nickname` whose output a reboot cut
/// short of saying how its steps ended, when the reboot is not watched.
pub(crate) fn cut_short_error(script: LabScript, nickname: &str) -> anyhow::Error {
    let noun = script.noun();
    let (check_log, next) = log_and_next(script, nickname);
    Err::<(), _>(anyhow::anyhow!(
        "could not confirm that the {noun} of `{nickname}` finished: the reboot closed the \
         connection before its output showed how its steps ended"
    ))
    .hint(format!(
        "wait a minute or two for it to come back, {check_log}, and if the {noun} did not \
         finish, {next}"
    ))
    .unwrap_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    const OLD: &str = "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60";
    const NEW: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";

    const LOG_SUCCEEDED: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/hpds-setup-log-succeeded.txt");
    const LOG_FAILED: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/hpds-setup-log-failed.txt");

    #[test]
    fn a_boot_id_is_a_trimmed_uuid() {
        assert_eq!(parse_boot_id(&format!("{OLD}\n")).as_deref(), Some(OLD));
        assert_eq!(parse_boot_id(&format!("  {OLD}\r\n")).as_deref(), Some(OLD));
    }

    #[test]
    fn anything_else_is_no_boot_id() {
        for stdout in [
            "",
            "\n",
            "garbage",
            "cat: /proc/sys/kernel/random/boot_id: No such file or directory",
            "0f5c3a1e7d2b4c8e9a6f1b2c3d4e5f60",
            "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f6",
            "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f6z",
            "0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f60 extra",
            "é0f5c3a1e-7d2b-4c8e-9a6f-1b2c3d4e5f6",
        ] {
            assert_eq!(parse_boot_id(stdout), None, "{stdout:?}");
        }
    }

    #[test]
    fn only_a_different_readable_boot_id_is_a_new_boot() {
        assert!(is_new_boot(OLD, &format!("{NEW}\n")));
        assert!(!is_new_boot(OLD, &format!("{OLD}\n")));
        assert!(!is_new_boot(OLD, ""));
        assert!(!is_new_boot(OLD, "garbage"));
    }

    #[test]
    fn the_last_run_in_the_log_decides() {
        assert_eq!(log_verdict(LOG_SUCCEEDED), Some(LogVerdict::Succeeded));
    }

    #[test]
    fn a_partial_tally_names_the_failed_steps_of_the_last_run_only() {
        assert_eq!(
            log_verdict(LOG_FAILED),
            Some(LogVerdict::Failed {
                succeeded: 1,
                total: 3,
                failed: vec!["git defaults".to_string(), "Quarto".to_string()],
            })
        );
    }

    #[test]
    fn a_run_without_a_tally_is_unfinished() {
        let log = "hpds setup --profile server: 3 steps. Full log: /home/a/hpds-setup.log\n\
                   [1/3] system updates (apt upgrade)\n\
                   [1/3] system updates (apt upgrade) ✓\n\
                   [2/3] R (rig)\n";
        assert_eq!(log_verdict(log), Some(LogVerdict::Unfinished));
        let earlier_run_finished = format!("{LOG_SUCCEEDED}{log}");
        assert_eq!(
            log_verdict(&earlier_run_finished),
            Some(LogVerdict::Unfinished)
        );
    }

    #[test]
    fn a_log_without_a_run_has_no_verdict() {
        for log in [
            "",
            "garbage\n\x00\u{fffd}\n",
            "All 3 steps succeeded.\n",
            "grep: /home/a/hpds-setup.log: No such file or directory\n",
        ] {
            assert_eq!(log_verdict(log), None, "{log:?}");
        }
    }

    #[test]
    fn a_log_with_crlf_endings_still_decides() {
        let log =
            "hpds setup --profile server: 1 step.\r\n[1/1] Quarto ✓\r\nAll 1 step succeeded.\r\n";
        assert_eq!(log_verdict(log), Some(LogVerdict::Succeeded));
    }

    #[test]
    fn a_failure_the_output_showed_stands() {
        for log in [
            None,
            Some(LogVerdict::Succeeded),
            Some(LogVerdict::Unfinished),
        ] {
            assert_eq!(
                decide(true, true, log.clone()),
                Verdict::Failed(vec![]),
                "{log:?}"
            );
        }
        assert_eq!(
            decide(
                true,
                false,
                Some(LogVerdict::Failed {
                    succeeded: 0,
                    total: 1,
                    failed: vec!["Quarto".into()],
                })
            ),
            Verdict::Failed(vec!["Quarto".into()])
        );
    }

    #[test]
    fn the_log_wins_over_output_a_reboot_cut_short() {
        assert_eq!(
            decide(false, false, Some(LogVerdict::Succeeded)),
            Verdict::Succeeded
        );
        assert_eq!(
            decide(
                false,
                true,
                Some(LogVerdict::Failed {
                    succeeded: 2,
                    total: 3,
                    failed: vec!["git defaults".into()],
                })
            ),
            Verdict::Failed(vec!["git defaults".into()])
        );
        assert_eq!(
            decide(false, false, Some(LogVerdict::Unfinished)),
            Verdict::Unconfirmed
        );
    }

    #[test]
    fn a_finished_output_stands_over_a_log_without_a_tally() {
        assert_eq!(
            decide(false, true, Some(LogVerdict::Unfinished)),
            Verdict::Succeeded
        );
    }

    #[test]
    fn without_the_log_the_output_decides_or_nothing_does() {
        assert_eq!(decide(false, true, None), Verdict::Succeeded);
        assert_eq!(decide(false, false, None), Verdict::Unconfirmed);
    }

    #[test]
    fn success_needs_no_error() {
        assert!(verdict_error(LabScript::Setup, "gamma", &Verdict::Succeeded).is_none());
    }

    #[test]
    fn named_failed_steps_are_listed_with_the_update_hint() {
        let err = verdict_error(
            LabScript::Setup,
            "gamma",
            &Verdict::Failed(vec!["git defaults".into(), "Quarto".into()]),
        )
        .unwrap();
        let out = render_error(&err, false);
        assert!(
            out.contains("the setup of `gamma` did not finish: 2 steps failed on the instance: git defaults and Quarto"),
            "out was: {out}"
        );
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(
            out.contains("finish the setup with `hpds gcp update gamma`"),
            "out was: {out}"
        );
        assert!(!out.contains("wait a minute"), "out was: {out}");
    }

    #[test]
    fn unnamed_failed_steps_point_at_the_steps_shown() {
        let err = verdict_error(LabScript::Update, "alpha", &Verdict::Failed(vec![])).unwrap();
        let out = render_error(&err, false);
        assert!(
            out.contains("the update of `alpha` did not finish"),
            "out was: {out}"
        );
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
        assert!(!out.contains("wait a minute"), "out was: {out}");
    }

    #[test]
    fn an_unconfirmed_run_is_hedged() {
        let err = verdict_error(LabScript::Setup, "gamma", &Verdict::Unconfirmed).unwrap();
        let out = render_error(&err, false);
        assert!(
            out.contains("could not confirm that the setup of `gamma` finished"),
            "out was: {out}"
        );
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
    }

    #[test]
    fn a_reboot_that_never_ends_says_to_wait_and_finish_with_update() {
        let out = render_error(
            &reboot_timeout_error(LabScript::Setup, "gamma", 30, false),
            false,
        );
        assert!(
            out.contains("`gamma` did not come back from its reboot after 30 tries"),
            "out was: {out}"
        );
        assert!(out.contains("give it a few more minutes"), "out was: {out}");
        assert!(out.contains("~/hpds-setup.log"), "out was: {out}");
        assert!(out.contains("hpds gcp ssh gamma"), "out was: {out}");
        assert!(out.contains("hpds gcp update gamma"), "out was: {out}");
        let out = render_error(
            &reboot_timeout_error(LabScript::Update, "alpha", 1, false),
            false,
        );
        assert!(out.contains("after 1 try"), "out was: {out}");
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
    }

    #[test]
    fn a_reboot_that_never_ends_after_a_failed_step_says_the_setup_did_not_finish() {
        let out = render_error(
            &reboot_timeout_error(LabScript::Setup, "gamma", 30, true),
            false,
        );
        assert!(
            out.contains("`gamma` did not come back from its reboot after 30 tries"),
            "out was: {out}"
        );
        assert!(
            out.contains("the setup of `gamma` did not finish"),
            "out was: {out}"
        );
        assert!(
            out.contains("finish the setup with `hpds gcp update gamma`"),
            "out was: {out}"
        );
        assert!(
            !out.contains("if the setup did not finish"),
            "out was: {out}"
        );
    }

    #[test]
    fn an_unattributed_run_says_why_the_log_was_not_used() {
        let out = render_error(
            &verdict_error(LabScript::Update, "alpha", &Verdict::Unattributed).unwrap(),
            false,
        );
        assert!(
            out.contains("could not confirm that the update of `alpha` finished"),
            "out was: {out}"
        );
        assert!(
            out.contains("its output never showed the update starting"),
            "out was: {out}"
        );
        assert!(out.contains("which run"), "out was: {out}");
        assert!(!out.contains("neither its output"), "out was: {out}");
        assert!(
            out.contains("rerun `hpds gcp update alpha`"),
            "out was: {out}"
        );
    }
}
