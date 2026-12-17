//! The terminal layout of `hpds gcp setup`, `update`, `start`, `stop`,
//! and `list`: mark-first lines, phase lines whose running and finished
//! forms align column for column, indented remote step lines,
//! and aligned key/value blocks. Every function is pure and takes
//! `use_color`, so the layout is the same with and without color: color
//! only styles the text, it never changes the spacing.

use crate::ui::{ERROR_STYLE, SUCCESS_STYLE, paint};

/// The style of everything secondary: the `n/N` counter, details, keys of
/// key/value rows, and notes.
pub(crate) const DIM_STYLE: anstyle::Style = anstyle::Style::new().dimmed();

/// The style of a phase name.
pub(crate) const NAME_STYLE: anstyle::Style = anstyle::Style::new().bold();

/// How one command lays out its phase lines: how many phases it counts,
/// and how wide their names are padded so that every detail starts in one
/// column.
///
/// A command with several phases numbers them `n/N`. A command with one
/// phase shows no counter, since `1/1` says nothing. A phase past the
/// counted ones, such as a reboot the user asks for once they have ended,
/// shows no counter either, and its name is padded further so its detail
/// still lines up with the numbered phases above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Columns {
    /// How many phases are counted.
    pub total: usize,
    /// The width phase names are padded to: the longest counted name.
    pub width: usize,
}

impl Columns {
    /// The columns of a command whose counted phases are called `names`.
    pub(crate) fn new(names: &[&str]) -> Self {
        Columns {
            total: names.len(),
            width: names
                .iter()
                .map(|name| name.chars().count())
                .max()
                .unwrap_or_default(),
        }
    }

    /// The `n/N` counter of phase `number`, when it shows one.
    fn counter(&self, number: usize) -> Option<String> {
        (self.total > 1 && number <= self.total).then(|| format!("{number}/{}", self.total))
    }

    /// How wide the name of phase `number` is padded: wider for a phase
    /// that shows no counter among phases that do, by the counter and the
    /// space after it.
    fn name_width(&self, number: usize) -> usize {
        if self.total > 1 && number > self.total {
            let counter = format!("{0}/{0}", self.total).chars().count();
            self.width + counter + 1
        } else {
            self.width
        }
    }
}

/// How far a phase's children (remote step lines, key/value rows) are
/// indented under it.
pub(crate) const CHILD_INDENT: &str = "    ";

/// How far a failed remote step's error detail is indented.
pub(crate) const DETAIL_INDENT: &str = "        ";

/// A green `✓` when `ok`, else a red `✗`, colored only with `use_color`.
/// Both are one column wide, like a spinner frame.
pub(crate) fn mark(ok: bool, use_color: bool) -> String {
    if ok {
        paint(SUCCESS_STYLE, "✓", use_color)
    } else {
        paint(ERROR_STYLE, "✗", use_color)
    }
}

/// `n/N name  detail`: phase `number` laid out in `columns`, without its
/// mark, the text a spinner shows beside its frame while the phase runs.
/// The counter shows as [`Columns`] says, and the name is padded when a
/// detail follows; with `use_color` the counter and detail are dim and the
/// name bold.
pub(crate) fn phase_text(
    columns: Columns,
    number: usize,
    name: &str,
    detail: Option<&str>,
    use_color: bool,
) -> String {
    let counter = columns
        .counter(number)
        .map(|counter| format!("{} ", paint(DIM_STYLE, &counter, use_color)))
        .unwrap_or_default();
    let styled = paint(NAME_STYLE, name, use_color);
    match detail.filter(|detail| !detail.is_empty()) {
        Some(detail) => {
            let width = columns.name_width(number);
            let pad = " ".repeat(width.saturating_sub(name.chars().count()));
            format!(
                "{counter}{styled}{pad}  {}",
                paint(DIM_STYLE, detail, use_color)
            )
        }
        None => format!("{counter}{styled}"),
    }
}

/// The finished line of a phase: its `✓` (when `ok`) or `✗`, then
/// [`phase_text`], so it lines up with the spinner line it replaces.
pub(crate) fn phase_line(
    columns: Columns,
    number: usize,
    name: &str,
    detail: Option<&str>,
    ok: bool,
    use_color: bool,
) -> String {
    format!(
        "{} {}",
        mark(ok, use_color),
        phase_text(columns, number, name, detail, use_color)
    )
}

/// A phase line with a blank mark column, for a note printed before the
/// phase's spinner can start (such as while ssh may ask for a passphrase).
pub(crate) fn pending_line(
    columns: Columns,
    number: usize,
    name: &str,
    detail: Option<&str>,
    use_color: bool,
) -> String {
    format!("  {}", phase_text(columns, number, name, detail, use_color))
}

/// `text  detail` with the detail dim, or `text` alone: a single action
/// such as starting an instance, shown beside a spinner frame while it runs
/// and after a `✓` once it is done (see [`crate::ui::success`]).
pub(crate) fn action_text(text: &str, detail: Option<&str>, use_color: bool) -> String {
    match detail.filter(|detail| !detail.is_empty()) {
        Some(detail) => format!("{text}  {}", paint(DIM_STYLE, detail, use_color)),
        None => text.to_string(),
    }
}

/// A remote step that ended, indented under its phase with its mark first.
pub(crate) fn step_line(ok: bool, title: &str, use_color: bool) -> String {
    format!("{CHILD_INDENT}{} {title}", mark(ok, use_color))
}

/// One line of a failed remote step's error detail, re-indented under the
/// step and never dimmed.
pub(crate) fn detail_line(text: &str) -> String {
    format!("{DETAIL_INDENT}{}", text.trim())
}

/// A secondary line indented under its phase, dim with `use_color`.
pub(crate) fn child_note(text: &str, use_color: bool) -> String {
    format!("{CHILD_INDENT}{}", paint(DIM_STYLE, text, use_color))
}

/// `rows` as aligned `key  value` lines indented by [`CHILD_INDENT`]: the
/// keys padded to the longest one and dim with `use_color`, the values
/// plain.
pub(crate) fn key_values(rows: &[(&str, String)], use_color: bool) -> Vec<String> {
    let width = rows
        .iter()
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or_default();
    rows.iter()
        .map(|(key, value)| {
            let pad = " ".repeat(width.saturating_sub(key.chars().count()));
            format!(
                "{CHILD_INDENT}{}{pad}  {value}",
                paint(DIM_STYLE, key, use_color)
            )
        })
        .collect()
}

/// A lab script's own step label as a step title: its first word in the
/// imperative and lowercase when it is a known gerund (`Installing hpds`
/// becomes `install hpds`), otherwise with only its first letter
/// lowercased.
pub(crate) fn step_title(label: &str) -> String {
    const GERUNDS: [(&str, &str); 4] = [
        ("Installing", "install"),
        ("Updating", "update"),
        ("Downloading", "download"),
        ("Checking", "check"),
    ];
    let (first, rest) = match label.split_once(' ') {
        Some((first, rest)) => (first, Some(rest)),
        None => (label, None),
    };
    if let Some((_, imperative)) = GERUNDS.iter().find(|(gerund, _)| *gerund == first) {
        return match rest {
            Some(rest) => format!("{imperative} {rest}"),
            None => imperative.to_string(),
        };
    }
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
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

    /// The columns of `hpds gcp setup`.
    const SETUP: Columns = Columns {
        total: 4,
        width: 16,
    };

    /// The column, counted in characters, where `needle` starts in `line`.
    fn column(line: &str, needle: &str) -> usize {
        let at = line.find(needle).unwrap();
        line[..at].chars().count()
    }

    #[test]
    fn a_finished_phase_line_replaces_its_spinner_line_column_for_column() {
        // indicatif draws `{spinner} {msg}`: a one-column frame and a space.
        for detail in [None, Some("1 of 16 steps")] {
            let running = format!(
                "⠋ {}",
                phase_text(SETUP, 3, "install software", detail, false)
            );
            let finished = phase_line(SETUP, 3, "install software", detail, true, false);
            let failed = phase_line(SETUP, 3, "install software", detail, false, false);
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
                SETUP,
                1,
                "create instance",
                Some("gamma-box, saved as gamma"),
                true,
                false,
            ),
            phase_line(SETUP, 2, "wait for ssh", Some("try 2 of 30"), true, false),
            phase_line(
                SETUP,
                3,
                "install software",
                Some("16 of 16 steps"),
                false,
                false,
            ),
            phase_line(SETUP, 4, "reboot", Some("back up"), true, false),
        ];
        assert_eq!(
            lines[0],
            "✓ 1/4 create instance   gamma-box, saved as gamma"
        );
        assert_eq!(lines[1], "✓ 2/4 wait for ssh      try 2 of 30");
        assert_eq!(lines[2], "✗ 3/4 install software  16 of 16 steps");
        assert_eq!(lines[3], "✓ 4/4 reboot            back up");
        let start = column(&lines[0], "gamma-box");
        assert_eq!(column(&lines[1], "try"), start);
        assert_eq!(column(&lines[2], "16 of"), start);
        assert_eq!(column(&lines[3], "back up"), start);
    }

    #[test]
    fn names_are_padded_to_the_longest_of_their_own_command() {
        let update = Columns::new(&["resume instance", "update software"]);
        assert_eq!(
            update,
            Columns {
                total: 2,
                width: 15
            }
        );
        assert_eq!(
            phase_line(update, 1, "resume instance", Some("done"), true, false),
            "✓ 1/2 resume instance  done"
        );
        assert_eq!(
            phase_line(
                update,
                2,
                "update software",
                Some("2 of 2 steps"),
                true,
                false
            ),
            "✓ 2/2 update software  2 of 2 steps"
        );
        assert_eq!(Columns::new(&[]), Columns { total: 0, width: 0 });
    }

    #[test]
    fn a_single_phase_shows_no_counter() {
        let update = Columns::new(&["update software"]);
        assert_eq!(
            phase_line(
                update,
                1,
                "update software",
                Some("16 of 16 steps"),
                true,
                false
            ),
            "✓ update software  16 of 16 steps"
        );
        assert_eq!(
            pending_line(
                update,
                1,
                "update software",
                Some("connecting over ssh"),
                false
            ),
            "  update software  connecting over ssh"
        );
        assert_eq!(
            phase_line(update, 1, "update software", None, false, false),
            "✗ update software"
        );
        let colored = phase_line(
            update,
            1,
            "update software",
            Some("1 of 2 steps"),
            true,
            true,
        );
        assert!(!colored.contains("1/1"), "{colored:?}");
    }

    #[test]
    fn a_phase_past_the_counted_ones_has_no_counter_and_keeps_the_detail_column() {
        let one = Columns::new(&["update software"]);
        let counted = phase_line(one, 1, "update software", Some("2 of 2 steps"), true, false);
        let extra = phase_line(one, 2, "reboot", Some("back up"), true, false);
        assert_eq!(extra, "✓ reboot           back up");
        assert_eq!(column(&extra, "back up"), column(&counted, "2 of 2"));

        let two = Columns::new(&["start instance", "update software"]);
        let counted = phase_line(two, 2, "update software", Some("2 of 2 steps"), true, false);
        let extra = phase_line(two, 3, "reboot", Some("back up"), true, false);
        assert_eq!(extra, "✓ reboot               back up");
        assert_eq!(column(&extra, "back up"), column(&counted, "2 of 2"));
        assert_eq!(phase_line(two, 3, "reboot", None, false, false), "✗ reboot");
        let running = format!("⠋ {}", phase_text(two, 3, "reboot", Some("back up"), false));
        assert_eq!(running.chars().count(), extra.chars().count());
    }

    #[test]
    fn a_phase_without_a_detail_has_no_trailing_spaces() {
        assert_eq!(
            phase_line(SETUP, 2, "wait for ssh", None, true, false),
            "✓ 2/4 wait for ssh"
        );
        assert_eq!(
            phase_line(SETUP, 2, "wait for ssh", Some(""), true, false),
            "✓ 2/4 wait for ssh"
        );
    }

    #[test]
    fn color_styles_the_phase_line_without_moving_anything() {
        let plain = phase_line(
            SETUP,
            3,
            "install software",
            Some("1 of 16 steps"),
            true,
            false,
        );
        let colored = phase_line(
            SETUP,
            3,
            "install software",
            Some("1 of 16 steps"),
            true,
            true,
        );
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
            colored.contains(&paint(NAME_STYLE, "install software", true)),
            "{colored:?}"
        );
        assert!(
            colored.contains(&paint(DIM_STYLE, "1 of 16 steps", true)),
            "{colored:?}"
        );
        let failed = phase_line(SETUP, 3, "install software", None, false, true);
        assert!(
            failed.contains(&paint(ERROR_STYLE, "✗", true)),
            "{failed:?}"
        );
        assert!(!plain.contains('\x1b'));
    }

    #[test]
    fn a_pending_line_leaves_the_mark_column_blank() {
        let update = Columns::new(&["start instance", "update software"]);
        let pending = pending_line(
            update,
            2,
            "update software",
            Some("connecting over ssh"),
            false,
        );
        let finished = phase_line(
            update,
            2,
            "update software",
            Some("connecting over ssh"),
            true,
            false,
        );
        assert_eq!(pending, "  2/2 update software  connecting over ssh");
        assert_eq!(&pending[2..], &finished[finished.find(' ').unwrap() + 1..]);
    }

    #[test]
    fn action_texts_dim_their_detail() {
        assert_eq!(
            action_text(
                "started alpha",
                Some("alpha-workbench in us-west1-b"),
                false
            ),
            "started alpha  alpha-workbench in us-west1-b"
        );
        assert_eq!(action_text("stopped beta", None, false), "stopped beta");
        assert_eq!(action_text("stopped beta", Some(""), false), "stopped beta");
        let colored = action_text("started alpha", Some("detail"), true);
        assert_eq!(
            colored,
            format!("started alpha  {}", paint(DIM_STYLE, "detail", true))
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
    fn lines_for_the_fixture_names_fit_in_80_columns() {
        let lines = [
            phase_line(
                SETUP,
                1,
                "create instance",
                Some("gamma-box, saved as gamma"),
                true,
                false,
            ),
            phase_line(
                SETUP,
                3,
                "install software",
                Some("15 of 16 steps, 1 failed"),
                false,
                false,
            ),
            phase_line(
                SETUP,
                4,
                "reboot",
                Some("rebooting, give it a minute"),
                true,
                false,
            ),
            format!(
                "✓ {}",
                action_text(
                    "started alpha",
                    Some("alpha-workbench in us-west1-b"),
                    false
                )
            ),
            step_line(true, "system updates (apt upgrade)", false),
        ];
        for line in lines {
            assert!(line.chars().count() < 80, "{line}");
        }
    }
}
