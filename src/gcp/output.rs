//! How `hpds gcp setup` and `hpds gcp update` show their progress: the
//! numbered phase lines, and the remote lab script's output re-rendered
//! line by line. The remote runs `hpds setup --profile server` through a
//! pipe, so its output arrives uncolored and only as each step finishes;
//! here it is split into lines, classified, and rendered with checks and
//! crosses, while lines hpds does not recognize pass through unchanged so
//! an older or newer remote hpds still reads well. gcloud's stderr is
//! filtered line by line, dropping its own progress chatter. Everything
//! here is pure; the command layer runs gcloud and prints.

use crate::ui::{ERROR_STYLE, SUCCESS_STYLE, WARN_STYLE, paint};

use super::layout::DIM_STYLE;

use super::create::{REBOOT_NOTICE, is_gcloud_chatter, is_ssh_exit_report};

/// The style of the remote run's opening line.
pub(crate) const HEADER_STYLE: anstyle::Style = anstyle::Style::new().bold();

/// The style of remote lines hpds passes through unchanged.
pub(crate) const PASSTHROUGH_STYLE: anstyle::Style = anstyle::Style::new().dimmed();

/// How far the remote run's lines are indented under their phase line.
const INDENT: &str = "  ";

/// `[n/total] title`: the label of phase `number` (counting from 1).
pub(crate) fn phase_label(number: usize, total: usize, title: &str) -> String {
    format!("[{number}/{total}] {title}")
}

/// A green `✓` when `ok`, else a red `✗`, colored only with `use_color`.
fn mark(ok: bool, use_color: bool) -> String {
    if ok {
        paint(SUCCESS_STYLE, "✓", use_color)
    } else {
        paint(ERROR_STYLE, "✗", use_color)
    }
}

/// The line that closes phase `number`: its label followed by a `✓` when
/// `ok`, else a `✗`, green or red with `use_color`.
pub(crate) fn phase_line(
    number: usize,
    total: usize,
    title: &str,
    ok: bool,
    use_color: bool,
) -> String {
    format!(
        "{} {}",
        phase_label(number, total, title),
        mark(ok, use_color)
    )
}

/// `"step"` or `"steps"` for `count` steps.
fn steps_noun(count: usize) -> &'static str {
    if count == 1 { "step" } else { "steps" }
}

/// Splits a stream of bytes into lines as the chunks arrive, holding a
/// partial line until its end comes. Lines lose their `\n` or `\r\n` and
/// are decoded as lossy UTF-8.
#[derive(Debug, Default)]
pub(crate) struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    /// The lines `chunk` completes, in order.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let rest = self.pending.split_off(end + 1);
            let mut line = std::mem::replace(&mut self.pending, rest);
            line.pop();
            lines.push(decode(line));
        }
        lines
    }

    /// The partial line left at the end of the stream, if any.
    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        Some(decode(std::mem::take(&mut self.pending)))
    }
}

/// One line's bytes, without a trailing `\r`, as lossy UTF-8.
fn decode(mut line: Vec<u8>) -> String {
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8_lossy(&line).into_owned()
}

/// What one line of the remote lab script's output is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemoteLine<'a> {
    /// `hpds setup --profile server: N steps. Full log: <path>`.
    Header {
        /// How many steps the run has.
        steps: usize,
        /// Where the run's log is on the instance, if it has one.
        log: Option<&'a str>,
    },
    /// `[i/N] title ✓` or `[i/N] title ✗`: one step of `hpds setup` ended.
    Step {
        /// The step's title.
        title: &'a str,
        /// Whether it succeeded.
        ok: bool,
    },
    /// `<label>... done` or `<label>... failed`: one of the lab script's
    /// own steps ended.
    Labeled {
        /// What the step did, such as `Installing hpds`.
        label: &'a str,
        /// Whether it succeeded.
        ok: bool,
    },
    /// `All N steps succeeded. ...` or `k of N steps succeeded. ...`.
    Tally {
        /// How many steps succeeded.
        succeeded: usize,
        /// How many steps ran.
        total: usize,
    },
    /// `Next steps:`, which opens a list of `  - ` items.
    NextSteps,
    /// `  - item`: an item of a list, with the item's text.
    Bullet(&'a str),
    /// The lab script's notice that it is rebooting the instance.
    Reboot,
    /// An empty or blank line.
    Blank,
    /// Anything else.
    Other(&'a str),
}

/// What kind of line `line` (without its line ending) of the remote
/// output is.
pub(crate) fn classify(line: &str) -> RemoteLine<'_> {
    if line.trim().is_empty() {
        return RemoteLine::Blank;
    }
    if line.contains(REBOOT_NOTICE) {
        return RemoteLine::Reboot;
    }
    if line == "Next steps:" {
        return RemoteLine::NextSteps;
    }
    if let Some(item) = line.strip_prefix("  - ") {
        return RemoteLine::Bullet(item);
    }
    if let Some((steps, log)) = parse_header(line) {
        return RemoteLine::Header { steps, log };
    }
    if let Some((title, ok)) = parse_step(line) {
        return RemoteLine::Step { title, ok };
    }
    if let Some((succeeded, total)) = parse_tally(line) {
        return RemoteLine::Tally { succeeded, total };
    }
    if let Some((label, ok)) = parse_labeled(line) {
        return RemoteLine::Labeled { label, ok };
    }
    RemoteLine::Other(line)
}

/// `hpds setup --profile <name>: N step(s). ...`: the step count and the
/// path after `Full log: `, if any.
fn parse_header(line: &str) -> Option<(usize, Option<&str>)> {
    let rest = line.strip_prefix("hpds setup --profile ")?;
    let (_, rest) = rest.split_once(": ")?;
    let (count, rest) = rest.split_once(' ')?;
    let steps = count.parse().ok()?;
    if !rest.starts_with("step") {
        return None;
    }
    let log = rest
        .split_once("Full log: ")
        .map(|(_, path)| path.trim())
        .filter(|path| !path.is_empty());
    Some((steps, log))
}

/// `[i/N] title ✓` or `[i/N] title ✗`: the title and whether it passed.
fn parse_step(line: &str) -> Option<(&str, bool)> {
    let rest = line.strip_prefix('[')?;
    let (count, rest) = rest.split_once("] ")?;
    let (done, total) = count.split_once('/')?;
    done.parse::<usize>().ok()?;
    total.parse::<usize>().ok()?;
    let (title, ok) = match (rest.strip_suffix(" ✓"), rest.strip_suffix(" ✗")) {
        (Some(title), _) => (title, true),
        (None, Some(title)) => (title, false),
        (None, None) => return None,
    };
    (!title.trim().is_empty()).then_some((title, ok))
}

/// `All N step(s) succeeded. ...` or `k of N step(s) succeeded. ...`: how
/// many succeeded and how many ran.
fn parse_tally(line: &str) -> Option<(usize, usize)> {
    let (count, _) = line.split_once(" succeeded.")?;
    let count = count
        .strip_suffix(" steps")
        .or_else(|| count.strip_suffix(" step"))?;
    if let Some(total) = count.strip_prefix("All ") {
        let total = total.parse().ok()?;
        return Some((total, total));
    }
    let (succeeded, total) = count.split_once(" of ")?;
    Some((succeeded.parse().ok()?, total.parse().ok()?))
}

/// `<label>... done` or `<label>... failed`: the label and whether it
/// passed.
fn parse_labeled(line: &str) -> Option<(&str, bool)> {
    let (label, ok) = match (
        line.strip_suffix("... done"),
        line.strip_suffix("... failed"),
    ) {
        (Some(label), _) => (label, true),
        (None, Some(label)) => (label, false),
        (None, None) => return None,
    };
    (!label.trim().is_empty() && !label.starts_with(char::is_whitespace)).then_some((label, ok))
}

/// One line to show for the remote output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The text, styled when colors are on.
    pub text: String,
    /// Whether the line still shows under `--quiet`: failures, lines hpds
    /// does not recognize, and the instance's next steps.
    pub essential: bool,
}

/// Re-renders the remote lab script's output one line at a time, and keeps
/// count of the steps that have ended for the progress message.
///
/// The lab script's own steps and `hpds setup`'s steps become `✓`/`✗`
/// lines indented under the phase; the opening line and the closing tally
/// are styled; `Next steps:` becomes one `on the instance:` heading over
/// its items; blank lines and the reboot notice (which the reboot phase
/// reports) show nothing; and everything else passes through unchanged,
/// dimmed when colors are on, except a failed step's indented error
/// detail, which is never dimmed.
#[derive(Debug)]
pub(crate) struct RemoteRender {
    use_color: bool,
    /// The progress message until the run's opening line arrives.
    waiting: String,
    /// How many steps the run has, once its opening line arrived.
    total: Option<usize>,
    /// How many steps have ended so far.
    done: usize,
    /// Whether a step failed or the tally counted a failure.
    failed: bool,
    /// Whether the closing tally arrived.
    tallied: bool,
    /// Whether the lines now arriving are the items of `Next steps:`.
    in_next_steps: bool,
    /// Whether the `on the instance:` heading has been shown.
    heading_shown: bool,
    /// Whether the last recognized line was a failed step, whose indented
    /// error detail follows it.
    after_failure: bool,
}

impl RemoteRender {
    /// A renderer whose progress reads `waiting` until the run's opening
    /// line arrives, styling its lines when `use_color`.
    pub(crate) fn new(waiting: &str, use_color: bool) -> Self {
        RemoteRender {
            use_color,
            waiting: waiting.to_string(),
            total: None,
            done: 0,
            failed: false,
            tallied: false,
            in_next_steps: false,
            heading_shown: false,
            after_failure: false,
        }
    }

    /// The lines to show for the next `line` of remote output.
    pub(crate) fn line(&mut self, line: &str) -> Vec<Shown> {
        let kind = classify(line);
        let after_failure = std::mem::take(&mut self.after_failure);
        if self.in_next_steps {
            if let RemoteLine::Bullet(item) = kind {
                return vec![essential(format!("{INDENT}  - {item}"))];
            }
            self.in_next_steps = false;
        }
        match kind {
            RemoteLine::Blank | RemoteLine::Reboot => Vec::new(),
            RemoteLine::NextSteps => {
                self.in_next_steps = true;
                if self.heading_shown {
                    Vec::new()
                } else {
                    self.heading_shown = true;
                    vec![essential(format!("{INDENT}on the instance:"))]
                }
            }
            RemoteLine::Header { steps, log } => {
                self.total = Some(steps);
                self.done = 0;
                let name = paint(HEADER_STYLE, "hpds setup", self.use_color);
                let count = format!("{steps} {}", steps_noun(steps));
                let text = match log {
                    Some(path) => format!("{INDENT}{name}: {count}; full log: {path}"),
                    None => format!("{INDENT}{name}: {count}"),
                };
                vec![Shown {
                    text,
                    essential: false,
                }]
            }
            RemoteLine::Step { title, ok } => {
                self.done += 1;
                vec![self.result(title, ok)]
            }
            RemoteLine::Labeled { label, ok } => vec![self.result(label, ok)],
            RemoteLine::Tally { succeeded, total } => {
                self.tallied = true;
                let all = succeeded >= total;
                self.failed |= !all;
                let style = if all {
                    SUCCESS_STYLE
                } else if succeeded == 0 {
                    ERROR_STYLE
                } else {
                    WARN_STYLE
                };
                let text = line.trim();
                let (count, rest) = match text.split_once(" succeeded.") {
                    Some((count, rest)) => (format!("{count} succeeded."), rest),
                    None => (text.to_string(), ""),
                };
                vec![Shown {
                    text: format!("{INDENT}{}{rest}", paint(style, &count, self.use_color)),
                    essential: !all,
                }]
            }
            RemoteLine::Bullet(_) | RemoteLine::Other(_)
                if after_failure && line.starts_with(char::is_whitespace) =>
            {
                // A failed step's error detail stays as bright as the
                // step line above it.
                self.after_failure = true;
                vec![essential(line.to_string())]
            }
            RemoteLine::Bullet(_) | RemoteLine::Other(_) => {
                vec![essential(paint(PASSTHROUGH_STYLE, line, self.use_color))]
            }
        }
    }

    /// The `✓`/`✗` line for a step called `title` that ended.
    fn result(&mut self, title: &str, ok: bool) -> Shown {
        self.failed |= !ok;
        self.after_failure = !ok;
        Shown {
            text: format!("{INDENT}{} {title}", mark(ok, self.use_color)),
            essential: !ok,
        }
    }

    /// How far the run has got, for the spinner beside the phase.
    pub(crate) fn progress(&self) -> String {
        match self.total {
            _ if self.tallied => "finishing up".to_string(),
            Some(total) => format!("{} of {total} {} done", self.done, steps_noun(total)),
            None => self.waiting.clone(),
        }
    }

    /// How many steps ended and failed, for the phase line.
    pub(crate) fn summary(&self) -> Option<String> {
        None
    }

    /// Whether the run's opening line arrived.
    pub(crate) fn opened(&self) -> bool {
        self.total.is_some()
    }

    /// Whether the run's closing tally arrived.
    pub(crate) fn tallied(&self) -> bool {
        self.tallied
    }

    /// Whether a step failed, or the tally counted a failure.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }
}

/// A line that still shows under `--quiet`.
fn essential(text: String) -> Shown {
    Shown {
        text,
        essential: true,
    }
}

/// Filters gcloud's stderr line by line, dropping gcloud's own progress
/// and warnings, its closing report that ssh exited with an error, and
/// blank lines, so the lines left are real complaints.
#[derive(Debug, Default)]
pub(crate) struct StderrFilter {
    lines: LineSplitter,
}

impl StderrFilter {
    /// The lines `chunk` completes that are worth showing.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<String> {
        self.lines
            .feed(chunk)
            .into_iter()
            .filter(|line| worth_showing(line))
            .collect()
    }

    /// The partial line left at the end of the stream, if it is worth
    /// showing.
    pub(crate) fn finish(&mut self) -> Option<String> {
        self.lines.finish().filter(|line| worth_showing(line))
    }
}

/// Whether a line of gcloud's stderr says something beyond gcloud's own
/// progress. gcloud never indents its chatter, so the line is matched as it
/// came: an indented line is someone else's, such as the lab script's
/// quoted output.
fn worth_showing(line: &str) -> bool {
    !line.trim().is_empty()
        && !is_gcloud_chatter(line)
        && !is_ssh_exit_report(line)
        && !is_iap_tunnel_notice(line)
}

/// Whether `line` continues gcloud's `WARNING:` that the IAP tunnel would
/// be faster with NumPy installed, which it prints on every IAP connection.
fn is_iap_tunnel_notice(line: &str) -> bool {
    line.starts_with("To increase the performance of the tunnel, consider installing NumPy")
        || line.starts_with(
            "please see https://cloud.google.com/iap/docs/using-tcp-forwarding#increasing_the_tcp_upload_bandwidth",
        )
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn shown(text: &str, essential: bool) -> Shown {
        Shown {
            text: text.to_string(),
            essential,
        }
    }

    /// Every line of `lines` through one plain renderer, flattened.
    fn render_all(lines: &[&str]) -> Vec<Shown> {
        let mut render = RemoteRender::new("installing hpds", false);
        lines.iter().flat_map(|line| render.line(line)).collect()
    }

    const LOG: &str = "/home/alice-example/hpds-setup.log";

    #[test]
    fn phases_are_numbered_from_one() {
        assert_eq!(
            phase_label(1, 4, "create instance"),
            "[1/4] create instance"
        );
        assert_eq!(phase_label(4, 4, "reboot"), "[4/4] reboot");
    }

    #[test]
    fn a_phase_ends_with_a_check_or_a_cross() {
        assert_eq!(
            phase_line(2, 4, "wait for ssh", true, false),
            "[2/4] wait for ssh ✓"
        );
        assert_eq!(
            phase_line(1, 4, "create instance", false, false),
            "[1/4] create instance ✗"
        );
    }

    #[test]
    fn phase_marks_are_green_and_red_only_with_color() {
        let ok = phase_line(3, 4, "lab setup", true, true);
        assert!(ok.contains(&paint(SUCCESS_STYLE, "✓", true)), "{ok:?}");
        assert_eq!(strip_ansi(&ok), "[3/4] lab setup ✓");
        let failed = phase_line(3, 4, "lab setup", false, true);
        assert!(
            failed.contains(&paint(ERROR_STYLE, "✗", true)),
            "{failed:?}"
        );
        assert_eq!(strip_ansi(&failed), "[3/4] lab setup ✗");
    }

    #[test]
    fn lines_split_across_chunks_come_out_whole() {
        let mut lines = LineSplitter::default();
        assert!(lines.feed(b"Installing hp").is_empty());
        assert_eq!(
            lines.feed(b"ds... done\n[1/2] R "),
            ["Installing hpds... done"]
        );
        assert_eq!(lines.feed(b"(rig) \xe2\x9c"), Vec::<String>::new());
        assert_eq!(lines.feed(b"\x93\nlast"), ["[1/2] R (rig) ✓"]);
        assert_eq!(lines.finish().as_deref(), Some("last"));
        assert_eq!(lines.finish(), None);
    }

    #[test]
    fn crlf_line_endings_are_removed() {
        let mut lines = LineSplitter::default();
        assert_eq!(lines.feed(b"one\r\ntwo\r"), ["one"]);
        assert_eq!(lines.feed(b"\n\r\n"), ["two", ""]);
        assert_eq!(lines.finish(), None);
    }

    #[test]
    fn every_byte_split_gives_the_same_lines() {
        let text = "Installing hpds... done\r\n[1/2] R (rig) ✓\nAll 2 steps succeeded.\n";
        for split in 0..text.len() {
            let (first, second) = text.as_bytes().split_at(split);
            let mut lines = LineSplitter::default();
            let mut got = lines.feed(first);
            got.extend(lines.feed(second));
            assert_eq!(
                got,
                [
                    "Installing hpds... done",
                    "[1/2] R (rig) ✓",
                    "All 2 steps succeeded."
                ],
                "split at {split}"
            );
            assert_eq!(lines.finish(), None);
        }
    }

    #[test]
    fn the_remote_header_gives_the_step_count_and_log() {
        assert_eq!(
            classify(&format!(
                "hpds setup --profile server: 16 steps. Full log: {LOG}"
            )),
            RemoteLine::Header {
                steps: 16,
                log: Some(LOG)
            }
        );
        assert_eq!(
            classify("hpds setup --profile server: 1 step. No log file."),
            RemoteLine::Header {
                steps: 1,
                log: None
            }
        );
    }

    #[test]
    fn remote_step_lines_are_recognized() {
        assert_eq!(
            classify("[1/16] system updates (apt upgrade) ✓"),
            RemoteLine::Step {
                title: "system updates (apt upgrade)",
                ok: true
            }
        );
        assert_eq!(
            classify("[12/16] git defaults ✗"),
            RemoteLine::Step {
                title: "git defaults",
                ok: false
            }
        );
    }

    #[test]
    fn lab_script_labels_are_recognized() {
        assert_eq!(
            classify("Installing hpds... done"),
            RemoteLine::Labeled {
                label: "Installing hpds",
                ok: true
            }
        );
        assert_eq!(
            classify("Updating hpds... failed"),
            RemoteLine::Labeled {
                label: "Updating hpds",
                ok: false
            }
        );
    }

    #[test]
    fn tallies_are_recognized() {
        assert_eq!(
            classify(&format!("All 16 steps succeeded. Details: {LOG}")),
            RemoteLine::Tally {
                succeeded: 16,
                total: 16
            }
        );
        assert_eq!(
            classify("15 of 16 steps succeeded."),
            RemoteLine::Tally {
                succeeded: 15,
                total: 16
            }
        );
        assert_eq!(
            classify("All 1 step succeeded."),
            RemoteLine::Tally {
                succeeded: 1,
                total: 1
            }
        );
    }

    #[test]
    fn next_steps_reboots_and_blanks_are_recognized() {
        assert_eq!(classify("Next steps:"), RemoteLine::NextSteps);
        assert_eq!(
            classify("  - run `gh auth login`"),
            RemoteLine::Bullet("run `gh auth login`")
        );
        assert_eq!(
            classify("Rebooting to finish the system updates. Reconnect in a minute or two."),
            RemoteLine::Reboot
        );
        assert_eq!(classify(""), RemoteLine::Blank);
        assert_eq!(classify("   "), RemoteLine::Blank);
    }

    #[test]
    fn unknown_lines_are_other() {
        for line in [
            "        user.name is not set",
            "Downloading the hpds installer",
            "[x/16] not a step ✓",
            "hpds setup --profile server: many steps.",
            "Some of the steps succeeded.",
            "... done",
        ] {
            assert_eq!(classify(line), RemoteLine::Other(line), "{line:?}");
        }
    }

    #[test]
    fn remote_lines_are_re_rendered_under_the_phase() {
        let header = format!("hpds setup --profile server: 3 steps. Full log: {LOG}");
        let tally = format!("2 of 3 steps succeeded. Details: {LOG}");
        assert_eq!(
            render_all(&[
                "Installing hpds... done",
                &header,
                "[1/3] system updates (apt upgrade) ✓",
                "[2/3] git defaults ✗",
                "        user.name is not set",
                "[3/3] Quarto ✓",
                &tally,
            ]),
            [
                shown("    ✓ install hpds", false),
                shown("    ✓ system updates (apt upgrade)", false),
                shown("    ✗ git defaults", true),
                shown("        user.name is not set", true),
                shown("    ✓ Quarto", false),
                shown("    2 of 3 steps succeeded.", true),
            ]
        );
    }

    #[test]
    fn the_remote_header_shows_nothing_and_feeds_the_progress() {
        let mut render = RemoteRender::new("starting", false);
        assert!(
            render
                .line("hpds setup --profile server: 1 step. No log file.")
                .is_empty()
        );
        assert_eq!(render.progress(), "0 of 1 step");
    }

    #[test]
    fn a_full_tally_shows_nothing_and_a_failed_label_is_essential() {
        assert_eq!(
            render_all(&["All 2 steps succeeded.", "Updating hpds... failed"]),
            [shown("    ✗ update hpds", true)]
        );
    }

    #[test]
    fn next_steps_show_under_one_heading() {
        assert_eq!(
            render_all(&[
                "Next steps:",
                "  - run `gh auth login`",
                "  - log out and back in",
                "",
                "Next steps:",
                "  - reboot later",
            ]),
            [
                shown("    on the instance:", true),
                shown("      - run `gh auth login`", true),
                shown("      - log out and back in", true),
                shown("      - reboot later", true),
            ]
        );
    }

    #[test]
    fn a_bullet_outside_next_steps_passes_through() {
        assert_eq!(
            render_all(&["  - not a next step"]),
            [shown("  - not a next step", true)]
        );
        assert_eq!(
            render_all(&["Next steps:", "  - one", "Other text", "  - two"]),
            [
                shown("    on the instance:", true),
                shown("      - one", true),
                shown("Other text", true),
                shown("  - two", true),
            ]
        );
    }

    #[test]
    fn blank_lines_and_the_reboot_notice_show_nothing() {
        assert!(
            render_all(&[
                "",
                "Rebooting to finish the system updates. Reconnect in a minute or two.",
            ])
            .is_empty()
        );
    }

    #[test]
    fn unknown_lines_pass_through_unchanged() {
        for line in ["Downloading the hpds installer", "  E: boom", "[x] odd ✓"] {
            assert_eq!(render_all(&[line]), [shown(line, true)], "{line:?}");
        }
    }

    #[test]
    fn error_detail_under_a_failed_step_is_re_indented_and_not_dimmed() {
        let mut render = RemoteRender::new("starting", true);
        let lines: Vec<Shown> = [
            "[1/2] git defaults ✗",
            "        user.name is not set",
            "        user.email is not set",
            "[2/2] Quarto ✓",
            "        not error detail",
            "Updating hpds... failed",
            "  curl: (22) The requested URL returned error: 404",
        ]
        .iter()
        .flat_map(|line| render.line(line))
        .collect();
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts[1], "        user.name is not set");
        assert_eq!(texts[2], "        user.email is not set");
        assert_eq!(
            texts[4],
            paint(PASSTHROUGH_STYLE, "        not error detail", true)
        );
        assert_eq!(
            texts[6],
            "        curl: (22) The requested URL returned error: 404"
        );
    }

    #[test]
    fn colors_style_marks_tallies_headings_and_passthrough() {
        let mut render = RemoteRender::new("starting", true);
        let lines: Vec<Shown> = [
            "hpds setup --profile server: 2 steps.",
            "[1/2] R (rig) ✓",
            "[2/2] Quarto ✗",
            "1 of 2 steps succeeded.",
            "Next steps:",
            "odd line",
        ]
        .iter()
        .flat_map(|line| render.line(line))
        .collect();
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert!(
            texts[0].contains(&paint(SUCCESS_STYLE, "✓", true)),
            "{texts:?}"
        );
        assert!(
            texts[1].contains(&paint(ERROR_STYLE, "✗", true)),
            "{texts:?}"
        );
        assert!(
            texts[2].contains(&paint(DIM_STYLE, "1 of 2 steps succeeded.", true)),
            "{texts:?}"
        );
        assert!(
            texts[3].contains(&paint(DIM_STYLE, "on the instance:", true)),
            "{texts:?}"
        );
        assert_eq!(texts[4], paint(PASSTHROUGH_STYLE, "odd line", true));
        let plain: Vec<String> = texts.iter().map(|text| strip_ansi(text)).collect();
        assert_eq!(
            plain,
            [
                "    ✓ R (rig)",
                "    ✗ Quarto",
                "    1 of 2 steps succeeded.",
                "    on the instance:",
                "odd line",
            ]
        );
    }

    #[test]
    fn without_color_nothing_is_styled() {
        let lines = render_all(&[
            "hpds setup --profile server: 2 steps.",
            "[1/2] R (rig) ✓",
            "[2/2] Quarto ✗",
            "1 of 2 steps succeeded.",
            "odd line",
        ]);
        for line in lines {
            assert!(!line.text.contains('\x1b'), "{line:?}");
        }
    }

    #[test]
    fn progress_counts_the_steps_that_ended() {
        let mut render = RemoteRender::new("starting", false);
        assert_eq!(render.progress(), "starting");
        render.line("Installing hpds... done");
        assert_eq!(render.progress(), "starting");
        render.line("hpds setup --profile server: 16 steps.");
        assert_eq!(render.progress(), "0 of 16 steps");
        render.line("[1/16] system updates (apt upgrade) ✓");
        render.line("[2/16] R (rig) ✓");
        render.line("        an error line");
        render.line("[3/16] Quarto ✗");
        assert_eq!(render.progress(), "3 of 16 steps");
        render.line("2 of 16 steps succeeded.");
        assert_eq!(render.progress(), "finishing up");
    }

    #[test]
    fn progress_of_a_one_step_run_is_singular() {
        let mut render = RemoteRender::new("starting", false);
        render.line("hpds setup --profile server: 1 step.");
        assert_eq!(render.progress(), "0 of 1 step");
    }

    #[test]
    fn the_summary_counts_the_steps_that_ended_and_failed() {
        let mut render = RemoteRender::new("starting", false);
        assert_eq!(render.summary(), None);
        render.line("hpds setup --profile server: 3 steps.");
        render.line("[1/3] R (rig) ✓");
        render.line("[2/3] Quarto ✓");
        render.line("[3/3] git defaults ✓");
        assert_eq!(render.summary().as_deref(), Some("3 of 3 steps"));
        let mut render = RemoteRender::new("starting", false);
        render.line("hpds setup --profile server: 16 steps.");
        render.line("[1/16] R (rig) ✓");
        render.line("[2/16] Quarto ✗");
        assert_eq!(render.summary().as_deref(), Some("2 of 16 steps, 1 failed"));
    }

    #[test]
    fn failures_are_remembered() {
        for failing in [
            "[2/3] git defaults ✗",
            "Installing hpds... failed",
            "2 of 3 steps succeeded.",
        ] {
            let mut render = RemoteRender::new("installing hpds", false);
            render.line("[1/3] R (rig) ✓");
            assert!(!render.failed());
            render.line(failing);
            render.line("All 3 steps succeeded.");
            assert!(render.failed(), "{failing}");
        }
        let mut render = RemoteRender::new("installing hpds", false);
        render.line("Installing hpds... done");
        render.line("All 3 steps succeeded.");
        assert!(!render.failed());
    }

    #[test]
    fn gcloud_chatter_is_dropped_from_stderr() {
        let mut filter = StderrFilter::default();
        let kept = filter.feed(
            b"Updating project ssh metadata...done.\n\
              Waiting for SSH key to propagate.\n\
              Warning: Permanently added 'compute.1' (ED25519) to the list of known hosts.\n\
              \n\
              Last lines of output:\n\
              \x20 E: Unable to locate package nope\n\
              ERROR: (gcloud.compute.ssh) [/usr/bin/ssh] exited with return code [1].\n",
        );
        assert_eq!(
            kept,
            [
                "Last lines of output:",
                "  E: Unable to locate package nope"
            ]
        );
        assert_eq!(filter.finish(), None);
    }

    #[test]
    fn real_complaints_survive_the_stderr_filter() {
        let mut filter = StderrFilter::default();
        assert_eq!(
            filter.feed(b"ssh: connect to host 203.0.113.10 port 22: Connection refused\r\n"),
            ["ssh: connect to host 203.0.113.10 port 22: Connection refused"]
        );
        assert_eq!(
            filter.feed(b"ERROR: (gcloud.compute.start-iap-tunnel) Error while connecting.\n"),
            ["ERROR: (gcloud.compute.start-iap-tunnel) Error while connecting."]
        );
    }

    #[test]
    fn indented_warnings_from_the_lab_script_survive_the_stderr_filter() {
        let mut filter = StderrFilter::default();
        assert_eq!(
            filter.feed(
                b"Last lines of output:\n  WARNING: apt does not have a stable CLI interface.\n\
                  \x20 Warning: Permanently added the R repository key\n"
            ),
            [
                "Last lines of output:",
                "  WARNING: apt does not have a stable CLI interface.",
                "  Warning: Permanently added the R repository key",
            ]
        );
    }

    const IAP_NOTICE: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-iap-notice.stderr");
    const IAP_FAILED: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/compute-ssh-iap-failed.stderr");

    #[test]
    fn the_iap_tunnel_notice_is_chatter() {
        let mut filter = StderrFilter::default();
        assert!(
            filter.feed(IAP_NOTICE.as_bytes()).is_empty(),
            "the notice must be dropped"
        );
        assert_eq!(filter.finish(), None);
    }

    #[test]
    fn a_failed_iap_tunnel_keeps_its_error_without_the_notice() {
        let mut filter = StderrFilter::default();
        let kept = filter.feed(IAP_FAILED.as_bytes());
        assert!(
            kept.iter()
                .any(|line| line.contains("Error while connecting [4033")),
            "kept: {kept:?}"
        );
        assert!(
            !kept
                .iter()
                .any(|line| line.contains("NumPy") || line.contains("increasing_the_tcp")),
            "kept: {kept:?}"
        );
    }

    #[test]
    fn similar_lines_that_are_not_the_iap_notice_survive() {
        let mut filter = StderrFilter::default();
        assert_eq!(
            filter.feed(b"please see the log\nTo increase the disk, resize it\n"),
            ["please see the log", "To increase the disk, resize it"]
        );
    }

    #[test]
    fn the_stderr_filter_joins_partial_lines() {
        let mut filter = StderrFilter::default();
        assert!(filter.feed(b"Updating project ssh ").is_empty());
        assert!(
            filter
                .feed(b"metadata...done.\nbash: line 1: cur")
                .is_empty()
        );
        assert_eq!(
            filter.feed(b"l: command not found\nWARNING: x"),
            ["bash: line 1: curl: command not found"]
        );
        assert_eq!(filter.finish(), None);
        let mut filter = StderrFilter::default();
        assert!(filter.feed(b"partial complaint").is_empty());
        assert_eq!(filter.finish().as_deref(), Some("partial complaint"));
    }
}
