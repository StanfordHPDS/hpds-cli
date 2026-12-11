//! Parsing of `gcloud projects list --format=json` and `gcloud compute
//! instances list --format=json`, plus the pure choice of an instance from
//! a listing. Only the fields hpds needs are read; gcloud's many other
//! fields are ignored.

use std::fmt;

use anyhow::Context;
use serde::Deserialize;

use crate::ui::HintExt;

/// One project from `gcloud projects list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Project {
    /// The project id (`projectId`), which every other gcloud command takes.
    #[serde(rename = "projectId")]
    pub id: String,
    /// The display name, which may differ from the id.
    #[serde(default)]
    pub name: Option<String>,
}

impl fmt::Display for Project {
    /// The id, followed by the display name in parentheses when it differs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() && name != self.id => {
                write!(f, "{} ({name})", self.id)
            }
            _ => f.write_str(&self.id),
        }
    }
}

/// One VM instance from `gcloud compute instances list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteInstance {
    /// The instance name.
    pub name: String,
    /// The zone, as the last segment of the instance's zone URL.
    pub zone: String,
    /// The instance status (`RUNNING`, `TERMINATED`, ...).
    pub status: String,
}

impl fmt::Display for RemoteInstance {
    /// `name (zone, STATUS)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}, {})", self.name, self.zone, self.status)
    }
}

/// The fields of one `gcloud compute instances list` entry that hpds reads.
#[derive(Deserialize)]
struct RawInstance {
    name: String,
    zone: String,
    #[serde(default)]
    status: Option<String>,
}

/// Parse `gcloud projects list --format=json`, sorted by project id.
pub(crate) fn parse_projects(json: &str) -> anyhow::Result<Vec<Project>> {
    let mut projects: Vec<Project> =
        serde_json::from_str(json).context("could not read gcloud's project list")?;
    projects.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(projects)
}

/// Parse `gcloud compute instances list --format=json`, sorted by name and
/// then zone.
pub(crate) fn parse_instances(json: &str) -> anyhow::Result<Vec<RemoteInstance>> {
    let raw: Vec<RawInstance> =
        serde_json::from_str(json).context("could not read gcloud's instance list")?;
    let mut instances = raw
        .into_iter()
        .map(|raw| {
            let zone = zone_from_url(&raw.zone)
                .with_context(|| format!("instance `{}` has no zone in gcloud's list", raw.name))?
                .to_string();
            let status = raw
                .status
                .filter(|status| !status.trim().is_empty())
                .unwrap_or_else(|| "UNKNOWN".to_string());
            Ok(RemoteInstance {
                name: raw.name,
                zone,
                status,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    instances.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.zone.cmp(&b.zone)));
    Ok(instances)
}

/// The zone name at the end of a zone URL such as
/// `https://www.googleapis.com/compute/v1/projects/p/zones/us-west1-c`.
/// A bare zone name is returned as it is; `None` when nothing is left.
pub(crate) fn zone_from_url(url: &str) -> Option<&str> {
    url.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|zone| !zone.is_empty())
}

/// Whether a failed `gcloud compute instances list` failed because the
/// Compute Engine API is not enabled in the project. Only Google's own
/// wording for a disabled service counts: the service host name alone also
/// appears in network and quota errors.
pub(crate) fn compute_api_disabled(stderr: &str) -> bool {
    [
        "SERVICE_DISABLED",
        "has not been used in project",
        "it is disabled",
    ]
    .iter()
    .any(|marker| stderr.contains(marker))
}

/// What the instance flags select from a project's listing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InstanceChoice {
    /// Exactly this instance.
    Chosen(RemoteInstance),
    /// The user must pick one of these.
    Pick(Vec<RemoteInstance>),
}

/// Choose an instance from `instances`, the listing of `project`, given the
/// optional `--instance` (`name`) and `--zone` filters. An empty listing,
/// a name or zone that matches nothing, and an ambiguous name when the
/// session cannot prompt are errors that say what to do next.
pub(crate) fn choose_instance(
    project: &str,
    instances: &[RemoteInstance],
    name: Option<&str>,
    zone: Option<&str>,
    can_prompt: bool,
) -> anyhow::Result<InstanceChoice> {
    if instances.is_empty() {
        return Err(anyhow::anyhow!("project `{project}` has no VM instances"))
            .hint("choose another project with --project, or create an instance in the Google Cloud console first");
    }
    let mut matches: Vec<RemoteInstance> = instances
        .iter()
        .filter(|instance| name.is_none_or(|name| instance.name == name))
        .filter(|instance| zone.is_none_or(|zone| instance.zone == zone))
        .cloned()
        .collect();
    match (name, matches.len()) {
        (Some(name), 0) => {
            let place = match zone {
                Some(zone) => format!("project `{project}` (zone `{zone}`)"),
                None => format!("project `{project}`"),
            };
            Err(anyhow::anyhow!("no instance named `{name}` in {place}")).hint(format!(
                "instances in this project: {}; check --instance and --zone",
                distinct(instances.iter().map(|instance| instance.name.as_str()))
            ))
        }
        (Some(_), 1) => Ok(InstanceChoice::Chosen(matches.remove(0))),
        (Some(name), _) if !can_prompt => Err(anyhow::anyhow!(
            "instance `{name}` exists in more than one zone of project `{project}`: {}",
            distinct(matches.iter().map(|instance| instance.zone.as_str()))
        ))
        .hint("pass --zone to choose one"),
        (None, 0) => Err(anyhow::anyhow!(
            "project `{project}` has no VM instances in zone `{}`",
            zone.unwrap_or_default()
        ))
        .hint(format!(
            "zones with instances: {}; check --zone, or leave it out",
            distinct(instances.iter().map(|instance| instance.zone.as_str()))
        )),
        _ => Ok(InstanceChoice::Pick(matches)),
    }
}

/// `items` sorted, deduplicated, and joined with `, `.
fn distinct<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let mut items: Vec<&str> = items.collect();
    items.sort_unstable();
    items.dedup();
    items.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    const PROJECTS: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/projects-list.json");
    const INSTANCES: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-list.json");
    const INSTANCES_EMPTY: &str =
        include_str!("../../tests/fixtures/tool-output/gcloud/instances-list-empty.json");
    const COMPUTE_DISABLED: &str = include_str!(
        "../../tests/fixtures/tool-output/gcloud/instances-list-compute-disabled.stderr"
    );

    fn instance(name: &str, zone: &str, status: &str) -> RemoteInstance {
        RemoteInstance {
            name: name.into(),
            zone: zone.into(),
            status: status.into(),
        }
    }

    fn fixture_instances() -> Vec<RemoteInstance> {
        parse_instances(INSTANCES).unwrap()
    }

    #[test]
    fn projects_parse_sorted_by_id_with_names() {
        let projects = parse_projects(PROJECTS).unwrap();
        let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "example-lab-analysis",
                "lorem-ipsum-study",
                "sandbox-project-42"
            ]
        );
        assert_eq!(projects[0].name.as_deref(), Some("Example Lab Analysis"));
    }

    #[test]
    fn project_display_shows_the_name_only_when_it_differs() {
        let projects = parse_projects(PROJECTS).unwrap();
        assert_eq!(
            projects[0].to_string(),
            "example-lab-analysis (Example Lab Analysis)"
        );
        assert_eq!(projects[2].to_string(), "sandbox-project-42");
        let unnamed = Project {
            id: "no-name".into(),
            name: None,
        };
        assert_eq!(unnamed.to_string(), "no-name");
        let blank = Project {
            id: "blank-name".into(),
            name: Some("  ".into()),
        };
        assert_eq!(blank.to_string(), "blank-name");
    }

    #[test]
    fn instances_parse_with_zone_from_url_and_status() {
        assert_eq!(
            fixture_instances(),
            vec![
                instance("alpha-workbench", "us-west1-b", "RUNNING"),
                instance("alpha-workbench", "us-west1-c", "SUSPENDED"),
                instance("beta-gpu-box", "us-central1-a", "TERMINATED"),
            ]
        );
    }

    #[test]
    fn instance_display_names_zone_and_status() {
        assert_eq!(
            instance("alpha-workbench", "us-west1-b", "RUNNING").to_string(),
            "alpha-workbench (us-west1-b, RUNNING)"
        );
    }

    #[test]
    fn an_empty_listing_parses_to_no_instances() {
        assert!(parse_instances(INSTANCES_EMPTY).unwrap().is_empty());
    }

    #[test]
    fn an_instance_without_status_parses_as_unknown() {
        let json = r#"[{"name": "x", "zone": "https://example.invalid/zones/z1"}]"#;
        assert_eq!(
            parse_instances(json).unwrap(),
            vec![instance("x", "z1", "UNKNOWN")]
        );
    }

    #[test]
    fn malformed_listings_are_errors() {
        assert!(parse_projects("not json").is_err());
        assert!(parse_instances("{}").is_err());
        assert!(parse_instances(r#"[{"name": "x", "zone": ""}]"#).is_err());
    }

    #[test]
    fn zone_from_url_takes_the_last_segment() {
        assert_eq!(
            zone_from_url(
                "https://www.googleapis.com/compute/v1/projects/example-lab-analysis/zones/us-west1-c"
            ),
            Some("us-west1-c")
        );
        assert_eq!(
            zone_from_url("https://example.invalid/zones/us-east4-a/"),
            Some("us-east4-a")
        );
        assert_eq!(zone_from_url("europe-west2-b"), Some("europe-west2-b"));
        assert_eq!(zone_from_url(""), None);
        assert_eq!(zone_from_url("///"), None);
    }

    #[test]
    fn compute_api_disabled_is_recognized() {
        assert!(compute_api_disabled(COMPUTE_DISABLED));
        assert!(compute_api_disabled("reason: SERVICE_DISABLED"));
        assert!(!compute_api_disabled(
            "ERROR: (gcloud.compute.instances.list) The project property is set to the empty string"
        ));
    }

    #[test]
    fn errors_that_only_name_the_compute_host_are_not_a_disabled_api() {
        let connectivity = "ERROR: (gcloud.compute.instances.list) There was a problem refreshing \
            your current auth tokens: HTTPSConnectionPool(host='compute.googleapis.com', port=443): \
            Max retries exceeded with url: /compute/v1/projects/example-lab-analysis/aggregated/instances";
        let quota = "ERROR: (gcloud.compute.instances.list) Quota exceeded for quota metric \
            'Read requests' and limit 'Read requests per minute' of service \
            'compute.googleapis.com' for consumer 'project_number:104857600123'.";
        assert!(!compute_api_disabled(connectivity));
        assert!(!compute_api_disabled(quota));
    }

    #[test]
    fn name_and_zone_choose_one_instance() {
        let list = fixture_instances();
        let choice = choose_instance(
            "example-lab-analysis",
            &list,
            Some("alpha-workbench"),
            Some("us-west1-c"),
            false,
        )
        .unwrap();
        assert_eq!(
            choice,
            InstanceChoice::Chosen(instance("alpha-workbench", "us-west1-c", "SUSPENDED"))
        );
    }

    #[test]
    fn a_unique_name_chooses_its_zone() {
        let list = fixture_instances();
        let choice = choose_instance(
            "example-lab-analysis",
            &list,
            Some("beta-gpu-box"),
            None,
            false,
        )
        .unwrap();
        assert_eq!(
            choice,
            InstanceChoice::Chosen(instance("beta-gpu-box", "us-central1-a", "TERMINATED"))
        );
    }

    #[test]
    fn an_ambiguous_name_asks_when_it_can() {
        let list = fixture_instances();
        let choice = choose_instance(
            "example-lab-analysis",
            &list,
            Some("alpha-workbench"),
            None,
            true,
        )
        .unwrap();
        assert_eq!(
            choice,
            InstanceChoice::Pick(vec![
                instance("alpha-workbench", "us-west1-b", "RUNNING"),
                instance("alpha-workbench", "us-west1-c", "SUSPENDED"),
            ])
        );
    }

    #[test]
    fn an_ambiguous_name_without_a_prompt_asks_for_zone() {
        let list = fixture_instances();
        let err = choose_instance(
            "example-lab-analysis",
            &list,
            Some("alpha-workbench"),
            None,
            false,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("us-west1-b"), "out was: {out}");
        assert!(out.contains("us-west1-c"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
        assert!(out.contains("--zone"), "out was: {out}");
    }

    #[test]
    fn an_unknown_name_lists_the_instances() {
        let list = fixture_instances();
        let err =
            choose_instance("example-lab-analysis", &list, Some("gamma"), None, true).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gamma"), "out was: {out}");
        assert!(out.contains("example-lab-analysis"), "out was: {out}");
        assert!(
            out.contains("alpha-workbench, beta-gpu-box"),
            "out was: {out}"
        );
    }

    #[test]
    fn no_name_offers_every_instance_in_the_zone() {
        let list = fixture_instances();
        let all = choose_instance("example-lab-analysis", &list, None, None, true).unwrap();
        assert_eq!(all, InstanceChoice::Pick(list.clone()));
        let zoned = choose_instance(
            "example-lab-analysis",
            &list,
            None,
            Some("us-west1-b"),
            true,
        )
        .unwrap();
        assert_eq!(
            zoned,
            InstanceChoice::Pick(vec![instance("alpha-workbench", "us-west1-b", "RUNNING")])
        );
    }

    #[test]
    fn a_zone_without_instances_lists_the_zones_that_have_them() {
        let list = fixture_instances();
        let err = choose_instance(
            "example-lab-analysis",
            &list,
            None,
            Some("asia-east1-a"),
            true,
        )
        .unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("asia-east1-a"), "out was: {out}");
        assert!(
            out.contains("us-central1-a, us-west1-b, us-west1-c"),
            "out was: {out}"
        );
    }

    #[test]
    fn an_empty_project_is_an_error_with_a_hint() {
        let err = choose_instance("sandbox-project-42", &[], Some("x"), None, false).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("sandbox-project-42"), "out was: {out}");
        assert!(out.contains("no VM instances"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }
}
