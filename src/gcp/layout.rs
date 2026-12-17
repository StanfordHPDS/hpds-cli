//! The terminal layout of `hpds gcp setup`, `update`, `start`, `stop`,
//! and `list`: mark-first lines, numbered phase lines whose running and
//! finished forms align column for column, indented remote step lines,
//! and aligned key/value blocks. Every function is pure and takes
//! `use_color`, so the layout is the same with and without color: color
//! only styles the text, it never changes the spacing.

#[cfg(test)]
use crate::ui::{ERROR_STYLE, SUCCESS_STYLE, paint};

/// The style of everything secondary: the `n/N` counter, details, keys of
/// key/value rows, and notes.
pub(crate) const DIM_STYLE: anstyle::Style = anstyle::Style::new().dimmed();

/// The style of a phase name.
pub(crate) const NAME_STYLE: anstyle::Style = anstyle::Style::new().bold();

/// The width every phase name is padded to, so the details of all phases
/// start in one column: the longest phase name, `create instance` or
/// `resume instance`.
pub(crate) const NAME_WIDTH: usize = 15;

/// How far a phase's children (remote step lines, key/value rows) are
/// indented under it.
pub(crate) const CHILD_INDENT: &str = "    ";

/// How far a failed remote step's error detail is indented.
pub(crate) const DETAIL_INDENT: &str = "        ";

/// A green `✓` when `ok`, else a red `✗`, colored only with `use_color`.
/// Both are one column wide, like a spinner frame.
pub(crate) fn mark(ok: bool, use_color: bool) -> String {
    let _ = (ok, use_color);
    String::new()
}

/// `n/N name  detail`: phase `number` of `total` without its mark, the
/// text a spinner shows beside its frame while the phase runs. The name is
/// padded to [`NAME_WIDTH`] when a detail follows; with `use_color` the
/// counter and detail are dim and the name bold.
pub(crate) fn phase_text(
    number: usize,
    total: usize,
    name: &str,
    detail: Option<&str>,
    use_color: bool,
) -> String {
    let _ = (number, total, name, detail, use_color);
    String::new()
}

/// The finished line of a phase: its `✓` (when `ok`) or `✗`, then
/// [`phase_text`], so it lines up with the spinner line it replaces.
pub(crate) fn phase_line(
    number: usize,
    total: usize,
    name: &str,
    detail: Option<&str>,
    ok: bool,
    use_color: bool,
) -> String {
    let _ = (number, total, name, detail, ok, use_color);
    String::new()
}

/// A phase line with a blank mark column, for a note printed before the
/// phase's spinner can start (such as while ssh may ask for a passphrase).
pub(crate) fn pending_line(
    number: usize,
    total: usize,
    name: &str,
    detail: Option<&str>,
    use_color: bool,
) -> String {
    let _ = (number, total, name, detail, use_color);
    String::new()
}

/// `text  detail` with the detail dim, or `text` alone: the text a spinner
/// shows for a single action such as starting an instance.
pub(crate) fn action_text(text: &str, detail: Option<&str>, use_color: bool) -> String {
    let _ = (text, detail, use_color);
    String::new()
}

/// The finished line of a single action: its mark, then [`action_text`].
pub(crate) fn action_line(ok: bool, text: &str, detail: Option<&str>, use_color: bool) -> String {
    let _ = (ok, text, detail, use_color);
    String::new()
}

/// A remote step that ended, indented under its phase with its mark first.
pub(crate) fn step_line(ok: bool, title: &str, use_color: bool) -> String {
    let _ = (ok, title, use_color);
    String::new()
}

/// One line of a failed remote step's error detail, re-indented under the
/// step and never dimmed.
pub(crate) fn detail_line(text: &str) -> String {
    let _ = (text,);
    String::new()
}

/// A secondary line indented under its phase, dim with `use_color`.
pub(crate) fn child_note(text: &str, use_color: bool) -> String {
    let _ = (text, use_color);
    String::new()
}

/// A one-line note indented two columns, dim with `use_color`.
pub(crate) fn note(text: &str, use_color: bool) -> String {
    let _ = (text, use_color);
    String::new()
}

/// `rows` as aligned `key  value` lines indented by [`CHILD_INDENT`]: the
/// keys padded to the longest one and dim with `use_color`, the values
/// plain.
pub(crate) fn key_values(rows: &[(&str, String)], use_color: bool) -> Vec<String> {
    let _ = (rows,);
    Vec::new()
}

/// A lab script's own step label as a step title: its first word in the
/// imperative and lowercase when it is a known gerund (`Installing hpds`
/// becomes `install hpds`), otherwise with only its first letter
/// lowercased.
pub(crate) fn step_title(label: &str) -> String {
    let _ = (label,);
    String::new()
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

    /// The column, counted in characters, where `needle` starts in `line`.
    fn column(line: &str, needle: &str) -> usize {
        let at = line.find(needle).unwrap();
        line[..at].chars().count()
    }

    #[test]
    fn a_finished_phase_line_replaces_its_spinner_line_column_for_column() {
        // indicatif draws `{spinner} {msg}`: a one-column frame and a space.
        for detail in [None, Some("1 of 16 steps")] {
            let running = format!("⠋ {}", phase_text(3, 4, "lab setup", detail, false));
            let finished = phase_line(3, 4, "lab setup", detail, true, false);
            let failed = phase_line(3, 4, "lab setup", detail, false, false);
            assert_eq!(running.chars().count(), finished.chars().count());
            assert_eq!(
                &running[running.find(' ').unwrap()..],
                &finished[finished.find(' ').unwrap()..]
            );
            assert_eq!(
                &failed[failed.find(' ').unwrap()..],
                &finished[finished.find(' ').unwrap()..]
            );
        }
    }

    #[test]
    fn phase_lines_put_the_mark_first_and_align_every_detail() {
        let lines = [
            phase_line(
                1,
                4,
                "create instance",
                Some("gamma-box, saved as gamma"),
                true,
                false,
            ),
            phase_line(2, 4, "wait for ssh", Some("try 2 of 30"), true, false),
            phase_line(3, 4, "lab setup", Some("16 of 16 steps"), false, false),
            phase_line(4, 4, "reboot", Some("back up"), true, false),
        ];
        assert_eq!(lines[0], "✓ 1/4 create instance  gamma-box, saved as gamma");
        assert_eq!(lines[1], "✓ 2/4 wait for ssh     try 2 of 30");
        assert_eq!(lines[2], "✗ 3/4 lab setup        16 of 16 steps");
        assert_eq!(lines[3], "✓ 4/4 reboot           back up");
        let start = column(&lines[0], "gamma-box");
        assert_eq!(column(&lines[1], "try"), start);
        assert_eq!(column(&lines[2], "16 of"), start);
        assert_eq!(column(&lines[3], "back up"), start);
        let update = phase_line(1, 2, "resume instance", Some("done"), true, false);
        assert_eq!(column(&update, "done"), start);
    }

    #[test]
    fn a_phase_without_a_detail_has_no_trailing_spaces() {
        assert_eq!(
            phase_line(2, 4, "wait for ssh", None, true, false),
            "✓ 2/4 wait for ssh"
        );
        assert_eq!(
            phase_line(2, 4, "wait for ssh", Some(""), true, false),
            "✓ 2/4 wait for ssh"
        );
    }

    #[test]
    fn color_styles_the_phase_line_without_moving_anything() {
        let plain = phase_line(3, 4, "lab setup", Some("1 of 16 steps"), true, false);
        let colored = phase_line(3, 4, "lab setup", Some("1 of 16 steps"), true, true);
        assert_ne!(plain, colored);
        assert_eq!(strip_ansi(&colored), plain);
        assert!(
            colored.contains(&paint(SUCCESS_STYLE, "✓", true)),
            "{colored:?}"
        );
        assert!(
            colored.contains(&paint(DIM_STYLE, "3/4", true)),
            "{colored:?}"
        );
        assert!(
            colored.contains(&paint(NAME_STYLE, "lab setup", true)),
            "{colored:?}"
        );
        assert!(
            colored.contains(&paint(DIM_STYLE, "1 of 16 steps", true)),
            "{colored:?}"
        );
        let failed = phase_line(3, 4, "lab setup", None, false, true);
        assert!(
            failed.contains(&paint(ERROR_STYLE, "✗", true)),
            "{failed:?}"
        );
        assert!(!plain.contains('\x1b'));
    }

    #[test]
    fn a_pending_line_leaves_the_mark_column_blank() {
        let pending = pending_line(1, 1, "lab update", Some("connecting over ssh"), false);
        let finished = phase_line(1, 1, "lab update", Some("connecting over ssh"), true, false);
        assert_eq!(pending, "  1/1 lab update       connecting over ssh");
        assert_eq!(&pending[2..], &finished[finished.find(' ').unwrap() + 1..]);
    }

    #[test]
    fn action_lines_put_the_mark_first_and_dim_the_detail() {
        assert_eq!(
            action_line(
                true,
                "started alpha",
                Some("alpha-workbench in us-west1-b"),
                false
            ),
            "✓ started alpha  alpha-workbench in us-west1-b"
        );
        assert_eq!(
            action_line(false, "stopped beta", None, false),
            "✗ stopped beta"
        );
        let running = format!(
            "⠋ {}",
            action_text("starting alpha", Some("a minute or so"), false)
        );
        assert_eq!(running, "⠋ starting alpha  a minute or so");
        let colored = action_line(true, "started alpha", Some("detail"), true);
        assert!(
            colored.contains(&paint(DIM_STYLE, "detail", true)),
            "{colored:?}"
        );
    }

    #[test]
    fn remote_steps_and_their_detail_are_indented_under_the_phase() {
        assert_eq!(step_line(true, "install hpds", false), "    ✓ install hpds");
        assert_eq!(step_line(false, "rig", false), "    ✗ rig");
        assert_eq!(
            detail_line("  user.name is not set"),
            "        user.name is not set"
        );
        assert_eq!(
            child_note("on the instance:", false),
            "    on the instance:"
        );
        assert_eq!(
            child_note("on the instance:", true),
            format!("    {}", paint(DIM_STYLE, "on the instance:", true))
        );
    }

    #[test]
    fn key_value_rows_align_their_values() {
        let rows = key_values(
            &[
                ("RStudio", "http://localhost:8787".to_string()),
                ("code-server", "http://localhost:8080".to_string()),
                ("connect", "hpds gcp ssh gamma".to_string()),
                ("setup log", "~/hpds-setup.log on the instance".to_string()),
            ],
            false,
        );
        assert_eq!(
            rows,
            [
                "    RStudio      http://localhost:8787",
                "    code-server  http://localhost:8080",
                "    connect      hpds gcp ssh gamma",
                "    setup log    ~/hpds-setup.log on the instance",
            ]
        );
        let colored = key_values(&[("zone", "us-west1-c".to_string())], true);
        assert_eq!(
            colored[0],
            format!("    {}  us-west1-c", paint(DIM_STYLE, "zone", true))
        );
        assert!(key_values(&[], false).is_empty());
    }

    #[test]
    fn lab_script_labels_read_like_step_titles() {
        assert_eq!(step_title("Installing hpds"), "install hpds");
        assert_eq!(step_title("Updating hpds"), "update hpds");
        assert_eq!(step_title("Fetching the release"), "fetching the release");
        assert_eq!(step_title("Updating"), "update");
        assert_eq!(step_title(""), "");
    }

    #[test]
    fn notes_are_dim_and_indented() {
        assert_eq!(note("if interrupted", false), "  if interrupted");
        assert_eq!(
            note("x", true),
            format!("  {}", paint(DIM_STYLE, "x", true))
        );
    }

    #[test]
    fn lines_for_the_fixture_names_fit_in_80_columns() {
        let lines = [
            phase_line(
                1,
                4,
                "create instance",
                Some("gamma-box, saved as gamma"),
                true,
                false,
            ),
            phase_line(
                3,
                4,
                "lab setup",
                Some("15 of 16 steps, 1 failed"),
                false,
                false,
            ),
            phase_line(
                4,
                4,
                "reboot",
                Some("rebooting, give it a minute"),
                true,
                false,
            ),
            action_line(
                true,
                "started alpha",
                Some("alpha-workbench in us-west1-b"),
                false,
            ),
            step_line(true, "system updates (apt upgrade)", false),
        ];
        for line in lines {
            assert!(line.chars().count() < 80, "{line}");
        }
    }
}
