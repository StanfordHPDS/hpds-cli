//! The saved-instance registry: `gcp.toml` in the hpds user config
//! directory (beside `config.toml`), mapping nicknames to GCP VM instances:
//!
//! ```toml
//! [instances.alpha]
//! project = "example-lab-analysis"
//! zone = "us-west1-b"
//! instance = "alpha-workbench"
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::HintExt;

/// The registry's file name inside the user config directory.
pub(crate) const FILE_NAME: &str = "gcp.toml";

/// Where one nickname points: a VM instance in a zone of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedInstance {
    /// The GCP project id.
    pub project: String,
    /// The zone the instance runs in.
    pub zone: String,
    /// The instance name.
    pub instance: String,
}

impl fmt::Display for SavedInstance {
    /// `instance in zone, project project`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!()
    }
}

/// Every saved instance, keyed by nickname.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Registry {
    #[serde(default)]
    instances: BTreeMap<String, SavedInstance>,
}

impl Registry {
    /// The registry file: `gcp.toml` in the user config directory.
    pub(crate) fn path() -> anyhow::Result<PathBuf> {
        todo!()
    }

    /// Read the registry at `path`; a missing file is an empty registry.
    /// A file that cannot be read or parsed, or that holds an empty
    /// nickname, is an error naming the path.
    pub(crate) fn load(path: &Path) -> anyhow::Result<Self> {
        todo!()
    }

    /// Write the registry to `path` atomically, creating its directory.
    pub(crate) fn save(&self, path: &Path) -> anyhow::Result<()> {
        todo!()
    }

    /// The instance saved under `nickname`.
    pub(crate) fn get(&self, nickname: &str) -> Option<&SavedInstance> {
        todo!()
    }

    /// Save `entry` under `nickname`, returning the entry it replaced.
    pub(crate) fn insert(
        &mut self,
        nickname: String,
        entry: SavedInstance,
    ) -> Option<SavedInstance> {
        todo!()
    }

    /// Forget `nickname`, returning what it pointed at.
    pub(crate) fn remove(&mut self, nickname: &str) -> Option<SavedInstance> {
        todo!()
    }

    /// Every saved nickname, sorted.
    pub(crate) fn nicknames(&self) -> Vec<&str> {
        todo!()
    }

    /// Whether nothing is saved.
    pub(crate) fn is_empty(&self) -> bool {
        todo!()
    }
}

/// A nickname as typed, trimmed; an empty nickname is an error.
pub(crate) fn validate_nickname(raw: &str) -> anyhow::Result<String> {
    todo!()
}

/// What to do when a new entry's nickname is already saved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReplaceStep {
    /// Replace it without asking (`--force`).
    Replace,
    /// Ask whether to replace it.
    Ask,
    /// Refuse: the session cannot ask and `--force` was not given.
    Refuse,
}

/// Pure decision for a nickname that is already saved.
pub(crate) fn replace_step(force: bool, can_prompt: bool) -> ReplaceStep {
    todo!()
}

/// The error for adding `nickname` when it is already saved and the
/// session cannot ask whether to replace it.
pub(crate) fn nickname_taken_error(nickname: &str, existing: &SavedInstance) -> anyhow::Error {
    todo!()
}

/// One saved entry as a picker option: `nickname: instance in zone, ...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedOption {
    /// The nickname the option stands for.
    pub nickname: String,
    /// What the nickname points at.
    pub entry: SavedInstance,
}

impl fmt::Display for SavedOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!()
    }
}

/// How a command names a saved instance.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SavedChoice {
    /// The nickname given on the command line, known to be saved.
    Named(String),
    /// No nickname was given: the user picks one of these.
    Pick(Vec<SavedOption>),
}

/// Resolve an optional nickname argument against `registry`. An empty
/// registry and an unknown nickname are errors that say what to do next.
pub(crate) fn resolve_saved(
    registry: &Registry,
    nickname: Option<&str>,
) -> anyhow::Result<SavedChoice> {
    todo!()
}

/// The nickname of a saved instance: `nickname` when given and saved,
/// otherwise picked with `prompt` from the saved entries.
pub(crate) fn pick_saved(
    registry: &Registry,
    nickname: Option<&str>,
    prompt: &str,
) -> anyhow::Result<String> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    fn entry(project: &str, zone: &str, instance: &str) -> SavedInstance {
        SavedInstance {
            project: project.into(),
            zone: zone.into(),
            instance: instance.into(),
        }
    }

    fn alpha() -> SavedInstance {
        entry("example-lab-analysis", "us-west1-b", "alpha-workbench")
    }

    fn beta() -> SavedInstance {
        entry("example-lab-analysis", "us-central1-a", "beta-gpu-box")
    }

    fn two_entries() -> Registry {
        let mut registry = Registry::default();
        registry.insert("beta".into(), beta());
        registry.insert("alpha".into(), alpha());
        registry
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let registry = two_entries();
        registry.save(&path).unwrap();
        assert_eq!(Registry::load(&path).unwrap(), registry);
    }

    #[test]
    fn save_writes_one_table_per_nickname() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        two_entries().save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[instances.alpha]"), "text was: {text}");
        assert!(
            text.contains("instance = \"alpha-workbench\""),
            "text was: {text}"
        );
        assert!(text.contains("zone = \"us-west1-b\""), "text was: {text}");
        assert!(
            text.contains("project = \"example-lab-analysis\""),
            "text was: {text}"
        );
    }

    #[test]
    fn save_creates_the_config_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("hpds").join(FILE_NAME);
        two_entries().save(&path).unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn save_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        two_entries().save(&path).unwrap();
        let mut registry = Registry::load(&path).unwrap();
        registry.remove("alpha");
        registry.save(&path).unwrap();
        assert_eq!(Registry::load(&path).unwrap().nicknames(), ["beta"]);
    }

    #[test]
    fn a_missing_file_loads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::load(&dir.path().join(FILE_NAME)).unwrap();
        assert!(registry.is_empty());
    }

    #[test]
    fn an_empty_file_loads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "").unwrap();
        assert!(Registry::load(&path).unwrap().is_empty());
    }

    #[test]
    fn a_malformed_file_names_its_path_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[instances.alpha]\nproject = 3\n").unwrap();
        let err = Registry::load(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn an_empty_nickname_in_the_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[instances.\"\"]\nproject = \"p\"\nzone = \"z\"\ninstance = \"i\"\n",
        )
        .unwrap();
        let err = Registry::load(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn insert_returns_the_replaced_entry() {
        let mut registry = Registry::default();
        assert_eq!(registry.insert("alpha".into(), alpha()), None);
        assert_eq!(registry.insert("alpha".into(), beta()), Some(alpha()));
        assert_eq!(registry.get("alpha"), Some(&beta()));
    }

    #[test]
    fn remove_forgets_only_that_nickname() {
        let mut registry = two_entries();
        assert_eq!(registry.remove("alpha"), Some(alpha()));
        assert_eq!(registry.remove("alpha"), None);
        assert_eq!(registry.nicknames(), ["beta"]);
    }

    #[test]
    fn nicknames_are_sorted() {
        assert_eq!(two_entries().nicknames(), ["alpha", "beta"]);
    }

    #[test]
    fn nicknames_are_trimmed_and_must_not_be_empty() {
        assert_eq!(validate_nickname("  alpha ").unwrap(), "alpha");
        let err = validate_nickname("   ").unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn replace_step_decisions() {
        assert_eq!(replace_step(true, false), ReplaceStep::Replace);
        assert_eq!(replace_step(true, true), ReplaceStep::Replace);
        assert_eq!(replace_step(false, true), ReplaceStep::Ask);
        assert_eq!(replace_step(false, false), ReplaceStep::Refuse);
    }

    #[test]
    fn nickname_taken_error_suggests_force() {
        let out = render_error(&nickname_taken_error("alpha", &alpha()), false);
        assert!(out.contains("alpha"), "out was: {out}");
        assert!(out.contains("--force"), "out was: {out}");
        assert!(out.contains("--name"), "out was: {out}");
    }

    #[test]
    fn saved_entries_display_what_they_point_at() {
        assert_eq!(
            alpha().to_string(),
            "alpha-workbench in us-west1-b, project example-lab-analysis"
        );
        let option = SavedOption {
            nickname: "alpha".into(),
            entry: alpha(),
        };
        assert_eq!(
            option.to_string(),
            "alpha: alpha-workbench in us-west1-b, project example-lab-analysis"
        );
    }

    #[test]
    fn a_saved_nickname_resolves_by_name() {
        assert_eq!(
            resolve_saved(&two_entries(), Some("beta")).unwrap(),
            SavedChoice::Named("beta".into())
        );
    }

    #[test]
    fn no_nickname_offers_every_saved_entry() {
        assert_eq!(
            resolve_saved(&two_entries(), None).unwrap(),
            SavedChoice::Pick(vec![
                SavedOption {
                    nickname: "alpha".into(),
                    entry: alpha(),
                },
                SavedOption {
                    nickname: "beta".into(),
                    entry: beta(),
                },
            ])
        );
    }

    #[test]
    fn an_unknown_nickname_lists_the_saved_ones() {
        let err = resolve_saved(&two_entries(), Some("gamma")).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gamma"), "out was: {out}");
        assert!(out.contains("alpha, beta"), "out was: {out}");
    }

    #[test]
    fn an_empty_registry_points_at_add() {
        for nickname in [None, Some("alpha")] {
            let err = resolve_saved(&Registry::default(), nickname).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("hpds gcp add"), "out was: {out}");
        }
    }
}
