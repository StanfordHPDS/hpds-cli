//! Rendering for `hpds gcp list`: the status table, its JSON form, and the
//! note that explains instances whose status gcloud could not report.

use anyhow::Context;
use serde::Serialize;

use crate::ui::{ERROR_STYLE, SUCCESS_STYLE, paint};

use super::registry::SavedInstance;
use super::remote::{InstanceStatus, Unavailable};

/// One saved instance and what gcloud says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusRow {
    /// The nickname it is saved under.
    pub nickname: String,
    /// What the nickname points at.
    pub entry: SavedInstance,
    /// What gcloud reported.
    pub status: InstanceStatus,
}

/// One row of the JSON listing.
#[derive(Serialize)]
struct JsonRow<'a> {
    name: &'a str,
    instance: &'a str,
    status: &'a str,
    zone: &'a str,
    project: &'a str,
    error: Option<String>,
}

/// The table: a NAME, INSTANCE, STATUS, ZONE, PROJECT header and one line
/// per row, in the order given. RUNNING is painted green, NOT_CREATED and
/// UNAVAILABLE red, when `use_color`.
pub(crate) fn render_table(rows: &[StatusRow], use_color: bool) -> String {
    let header = ["NAME", "INSTANCE", "STATUS", "ZONE", "PROJECT"];
    let cells: Vec<[&str; 5]> = rows
        .iter()
        .map(|row| {
            [
                row.nickname.as_str(),
                row.entry.instance.as_str(),
                row.status.label(),
                row.entry.zone.as_str(),
                row.entry.project.as_str(),
            ]
        })
        .collect();
    let mut widths = header.map(|title| title.chars().count());
    for line in &cells {
        for (width, cell) in widths.iter_mut().zip(line) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let format_line = |line: &[&str; 5], status_style: Option<anstyle::Style>| {
        let mut out = String::new();
        for (index, (cell, width)) in line.iter().zip(widths).enumerate() {
            if index > 0 {
                out.push_str("  ");
            }
            // Pad first, paint after: ANSI codes would break the padding.
            // The last column is not padded, so no line ends in spaces.
            let padded = if index + 1 == line.len() {
                cell.to_string()
            } else {
                format!("{cell:<width$}")
            };
            match status_style {
                Some(style) if index == 2 => out.push_str(&paint(style, &padded, use_color)),
                _ => out.push_str(&padded),
            }
        }
        out
    };
    let mut lines = vec![format_line(&header, None)];
    for (row, line) in rows.iter().zip(&cells) {
        lines.push(format_line(line, status_style(&row.status)));
    }
    lines.join("\n")
}

/// The color for a status cell: green for RUNNING, red when the instance
/// is missing or gcloud could not say, none otherwise.
fn status_style(status: &InstanceStatus) -> Option<anstyle::Style> {
    match status {
        InstanceStatus::Reported(status) if status == "RUNNING" => Some(SUCCESS_STYLE),
        InstanceStatus::Reported(_) => None,
        InstanceStatus::NotCreated | InstanceStatus::Unavailable(_) => Some(ERROR_STYLE),
    }
}

/// The listing as JSON: `{"instances": [...]}`, one object per row with
/// `name`, `instance`, `status`, `zone`, `project`, and `error` (gcloud's
/// complaint for an UNAVAILABLE row, else null).
pub(crate) fn render_json(rows: &[StatusRow]) -> anyhow::Result<String> {
    let instances: Vec<JsonRow<'_>> = rows
        .iter()
        .map(|row| JsonRow {
            name: &row.nickname,
            instance: &row.entry.instance,
            status: row.status.label(),
            zone: &row.entry.zone,
            project: &row.entry.project,
            error: match &row.status {
                InstanceStatus::Unavailable(unavailable) => Some(unavailable.detail.join("\n")),
                _ => None,
            },
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({ "instances": instances }))
        .context("could not serialize the GCP instance list")
}

/// The note for the rows gcloud could not report on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnavailableNote {
    /// How many rows, and the first lines of the first such row's
    /// complaint.
    pub message: String,
    /// What to do next.
    pub hint: String,
}

/// The note for the rows gcloud could not report on, if any.
pub(crate) fn unavailable_note(rows: &[StatusRow]) -> Option<UnavailableNote> {
    let mut unavailable = rows.iter().filter_map(|row| match &row.status {
        InstanceStatus::Unavailable(unavailable) => Some((row, unavailable)),
        _ => None,
    });
    let (first_row, first) = unavailable.next()?;
    let rest: Vec<(&StatusRow, &Unavailable)> = unavailable.collect();
    let count = 1 + rest.len();
    let noun = if count == 1 { "instance" } else { "instances" };
    // Many failures with one recognized cause are said once.
    let shared = first
        .shared_cause(&first_row.entry.project)
        .filter(|(summary, _)| {
            !rest.is_empty()
                && rest.iter().all(|(row, unavailable)| {
                    unavailable
                        .shared_cause(&row.entry.project)
                        .is_some_and(|(other, _)| other == *summary)
                })
        });
    if let Some((summary, hint)) = shared {
        let mut lines = vec![format!(
            "could not get the status of {count} saved {noun}, shown as UNAVAILABLE: {summary}"
        )];
        lines.extend(first.detail.iter().map(|line| format!("  {line}")));
        return Some(UnavailableNote {
            message: lines.join("\n"),
            hint,
        });
    }
    let mut lines = vec![format!(
        "could not get the status of {count} saved {noun}, shown as UNAVAILABLE; gcloud said for `{}`:",
        first_row.nickname
    )];
    lines.extend(first.detail.iter().map(|line| format!("  {line}")));
    Some(UnavailableNote {
        message: lines.join("\n"),
        hint: first.hint(&first_row.entry.project),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcp::remote::{Unavailable, UnavailableCause};

    const ESC: &str = "\x1b[";

    fn row(
        nickname: &str,
        project: &str,
        zone: &str,
        instance: &str,
        status: InstanceStatus,
    ) -> StatusRow {
        StatusRow {
            nickname: nickname.into(),
            entry: SavedInstance {
                project: project.into(),
                zone: zone.into(),
                instance: instance.into(),
            },
            status,
        }
    }

    fn auth_failure() -> InstanceStatus {
        InstanceStatus::Unavailable(Unavailable {
            detail: vec![
                "There was a problem refreshing your current auth tokens".into(),
                "Please run:".into(),
                "$ gcloud auth login".into(),
            ],
            cause: UnavailableCause::Reported,
        })
    }

    fn mixed() -> Vec<StatusRow> {
        vec![
            row(
                "alpha",
                "example-lab-analysis",
                "us-west1-b",
                "alpha-workbench",
                InstanceStatus::Reported("RUNNING".into()),
            ),
            row(
                "beta",
                "example-lab-analysis",
                "us-central1-a",
                "beta-gpu-box",
                InstanceStatus::Reported("TERMINATED".into()),
            ),
            row(
                "delta",
                "lorem-ipsum-study",
                "us-east1-b",
                "delta-box",
                auth_failure(),
            ),
            row(
                "gamma",
                "lorem-ipsum-study",
                "us-east1-b",
                "gamma-box",
                InstanceStatus::NotCreated,
            ),
        ]
    }

    #[test]
    fn the_table_aligns_every_column_in_registry_order() {
        let expected = "\
NAME   INSTANCE         STATUS       ZONE           PROJECT
alpha  alpha-workbench  RUNNING      us-west1-b     example-lab-analysis
beta   beta-gpu-box     TERMINATED   us-central1-a  example-lab-analysis
delta  delta-box        UNAVAILABLE  us-east1-b     lorem-ipsum-study
gamma  gamma-box        NOT_CREATED  us-east1-b     lorem-ipsum-study";
        assert_eq!(render_table(&mixed(), false), expected);
    }

    #[test]
    fn columns_widen_to_fit_long_values() {
        let rows = vec![row(
            "a-very-long-nickname",
            "p",
            "z",
            "i",
            InstanceStatus::Reported("RUNNING".into()),
        )];
        let table = render_table(&rows, false);
        let mut lines = table.lines();
        assert_eq!(
            lines.next(),
            Some("NAME                  INSTANCE  STATUS   ZONE  PROJECT")
        );
        assert_eq!(
            lines.next(),
            Some("a-very-long-nickname  i         RUNNING  z     p")
        );
    }

    #[test]
    fn color_marks_running_and_failed_statuses_only() {
        let plain = render_table(&mixed(), false);
        assert!(!plain.contains(ESC), "table was: {plain:?}");
        let colored = render_table(&mixed(), true);
        let line = |name: &str| {
            colored
                .lines()
                .find(|line| line.starts_with(name))
                .unwrap()
                .to_string()
        };
        assert!(line("alpha").contains(ESC));
        assert!(!line("beta").contains(ESC));
        assert!(line("delta").contains(ESC));
        assert!(line("gamma").contains(ESC));
        assert!(!line("NAME").contains(ESC));
    }

    #[test]
    fn json_lists_every_row_with_its_error() {
        let json: serde_json::Value =
            serde_json::from_str(&render_json(&mixed()).unwrap()).unwrap();
        let instances = json["instances"].as_array().unwrap();
        assert_eq!(instances.len(), 4);
        assert_eq!(
            instances[0],
            serde_json::json!({
                "name": "alpha",
                "instance": "alpha-workbench",
                "status": "RUNNING",
                "zone": "us-west1-b",
                "project": "example-lab-analysis",
                "error": null,
            })
        );
        assert_eq!(instances[2]["status"], "UNAVAILABLE");
        assert!(
            instances[2]["error"]
                .as_str()
                .unwrap()
                .contains("problem refreshing")
        );
        assert_eq!(instances[3]["status"], "NOT_CREATED");
        assert_eq!(instances[3]["error"], serde_json::Value::Null);
    }

    #[test]
    fn json_of_nothing_is_an_empty_list() {
        let json: serde_json::Value = serde_json::from_str(&render_json(&[]).unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({ "instances": [] }));
    }

    #[test]
    fn no_note_when_every_status_came_back() {
        let rows: Vec<StatusRow> = mixed()
            .into_iter()
            .filter(|row| !matches!(row.status, InstanceStatus::Unavailable(_)))
            .collect();
        assert_eq!(unavailable_note(&rows), None);
    }

    #[test]
    fn the_note_quotes_the_first_failure_and_hints_at_login() {
        let mut rows = mixed();
        rows.push(row(
            "zeta",
            "p",
            "z",
            "zeta-box",
            InstanceStatus::Unavailable(Unavailable {
                detail: vec!["a later, different failure".into()],
                cause: UnavailableCause::Reported,
            }),
        ));
        let UnavailableNote {
            message: note,
            hint,
        } = unavailable_note(&rows).unwrap();
        assert!(note.contains("2 saved instances"), "note was: {note}");
        assert!(note.contains("UNAVAILABLE"), "note was: {note}");
        assert!(note.contains("`delta`"), "note was: {note}");
        assert!(
            note.contains("  There was a problem refreshing your current auth tokens\n  Please run:\n  $ gcloud auth login"),
            "note was: {note}"
        );
        assert!(!note.contains("later, different"), "note was: {note}");
        assert!(!note.contains("hint:"), "note was: {note}");
        assert!(
            hint.starts_with("run `gcloud auth login`"),
            "hint was: {hint}"
        );
    }

    #[test]
    fn the_note_says_once_when_every_failure_has_the_same_cause() {
        let refused = || {
            InstanceStatus::Unavailable(Unavailable::reported(vec![
                "Could not fetch resource:".into(),
                "- Request is prohibited by organization's policy.".into(),
            ]))
        };
        let rows = vec![
            row("afc", "nero-example-a", "us-west1-b", "afc-box", refused()),
            row(
                "alpha",
                "example-lab-analysis",
                "us-west1-b",
                "alpha-workbench",
                InstanceStatus::Reported("RUNNING".into()),
            ),
            row("bmx", "nero-example-b", "us-west1-a", "bmx-box", refused()),
            row("cdr", "nero-example-b", "us-west1-a", "cdr-box", refused()),
        ];
        let UnavailableNote { message, hint } = unavailable_note(&rows).unwrap();
        assert!(
            message.starts_with(
                "could not get the status of 3 saved instances, shown as UNAVAILABLE: \
                 the Nero projects accept requests only from the Stanford network"
            ),
            "note was: {message}"
        );
        assert!(!message.contains("gcloud said for"), "note was: {message}");
        assert!(!message.contains("`afc`"), "note was: {message}");
        assert!(
            hint.starts_with("connect to the Stanford Full Traffic VPN"),
            "hint was: {hint}"
        );
    }

    #[test]
    fn the_note_counts_one_instance_in_the_singular() {
        let note = unavailable_note(&mixed()).unwrap().message;
        assert!(note.contains("1 saved instance,"), "note was: {note}");
    }
}
