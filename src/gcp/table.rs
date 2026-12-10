//! Rendering for `hpds gcp list`: the status table, its JSON form, and the
//! note that explains instances whose status gcloud could not report.

use serde::Serialize;

use crate::ui::{ERROR_STYLE, HINT_STYLE, SUCCESS_STYLE, paint};

use super::registry::SavedInstance;
use super::remote::InstanceStatus;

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
    let _ = (rows, use_color, ERROR_STYLE, SUCCESS_STYLE);
    todo!()
}

/// The listing as JSON: `{"instances": [...]}`, one object per row with
/// `name`, `instance`, `status`, `zone`, `project`, and `error` (gcloud's
/// complaint for an UNAVAILABLE row, else null).
pub(crate) fn render_json(rows: &[StatusRow]) -> anyhow::Result<String> {
    let _ = rows;
    let _: Option<JsonRow<'_>> = None;
    todo!()
}

/// The note for the rows gcloud could not report on, if any: how many,
/// the first lines of the first such row's complaint, and a `hint:` line.
pub(crate) fn unavailable_note(rows: &[StatusRow], use_color: bool) -> Option<String> {
    let _ = (rows, use_color, HINT_STYLE);
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcp::remote::Unavailable;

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
            gcloud_missing: false,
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
        assert_eq!(unavailable_note(&rows, false), None);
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
                gcloud_missing: false,
            }),
        ));
        let note = unavailable_note(&rows, false).unwrap();
        assert!(note.contains("2 saved instances"), "note was: {note}");
        assert!(note.contains("UNAVAILABLE"), "note was: {note}");
        assert!(note.contains("`delta`"), "note was: {note}");
        assert!(
            note.contains("  There was a problem refreshing your current auth tokens\n  Please run:\n  $ gcloud auth login"),
            "note was: {note}"
        );
        assert!(!note.contains("later, different"), "note was: {note}");
        assert!(
            note.lines()
                .last()
                .unwrap()
                .starts_with("hint: run `gcloud auth login`"),
            "note was: {note}"
        );
    }

    #[test]
    fn the_note_counts_one_instance_in_the_singular() {
        let note = unavailable_note(&mixed(), false).unwrap();
        assert!(note.contains("1 saved instance,"), "note was: {note}");
    }
}
