//! The saved-instance registry: `gcp.toml` in the hpds user config
//! directory (beside `config.toml`), mapping nicknames to GCP VM instances:
//!
//! ```toml
//! [instances.alpha]
//! project = "example-lab-analysis"
//! zone = "us-west1-b"
//! instance = "alpha-workbench"
//! ```
//!
//! People may edit the file by hand. Loading reads only the modeled
//! fields; saving edits the file as it stands, so comments (including one
//! after a value hpds changes), key order, and keys hpds does not know
//! survive.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::install::shell_word;
use crate::ui::{self, HintExt};

/// The registry's file name inside the user config directory.
pub(crate) const FILE_NAME: &str = "gcp.toml";

/// The hint for a registry file hpds cannot use.
const FIX_FILE_HINT: &str = "fix the file by hand (each entry is an `[instances.<nickname>]` table \
     with project, zone, and instance keys), or delete it to start over";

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
        write!(
            f,
            "{} in {}, project {}",
            self.instance, self.zone, self.project
        )
    }
}

/// Every saved instance, keyed by nickname.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Registry {
    #[serde(default)]
    instances: BTreeMap<String, SavedInstance>,
}

impl Registry {
    /// The registry file: `gcp.toml` in the user config directory.
    pub(crate) fn path() -> anyhow::Result<PathBuf> {
        crate::config::user_config_dir()
            .map(|dir| dir.join(FILE_NAME))
            .ok_or_else(|| anyhow::anyhow!("could not find the hpds user config directory"))
            .hint("make sure your home directory is set (HOME, or USERPROFILE on Windows), then retry")
    }

    /// Read the registry at `path`; a missing file is an empty registry.
    /// A file that cannot be read or parsed, or that holds an entry breaking
    /// the nickname rules or with an empty field, is an error naming the
    /// path, so commands can trust every entry they load. So is a symlink
    /// to a file that does not exist, which [`Registry::save`] could not
    /// write through.
    pub(crate) fn load(path: &Path) -> anyhow::Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Ok(target) = std::fs::read_link(path) {
                    return Err(anyhow::anyhow!(
                        "`{}` is a link to `{}`, which does not exist",
                        path.display(),
                        target.display()
                    ))
                    .hint(format!(
                        "create the file the link points to, or remove the link `{}` to start over",
                        path.display()
                    ));
                }
                return Ok(Self::default());
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                return Err(err)
                    .with_context(|| format!("`{}` is not UTF-8 text", path.display()))
                    .hint(FIX_FILE_HINT);
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("could not read `{}`", path.display()))
                    .hint("check the file's permissions, then retry");
            }
        };
        let registry: Self = toml::from_str(&text)
            .with_context(|| format!("could not parse `{}`", path.display()))
            .hint(FIX_FILE_HINT)?;
        for (nickname, entry) in &registry.instances {
            if let Some(problem) = entry_problem(nickname, entry) {
                return Err(anyhow::anyhow!("`{}`: {problem}", path.display())).hint(FIX_FILE_HINT);
            }
        }
        Ok(registry)
    }

    /// Write the registry to `path` atomically, creating its directory.
    /// The file as it stands is edited rather than rewritten (see
    /// [`Registry::apply_to`]), so comments, key order, and unknown keys
    /// survive. A symlinked registry is replaced at the file it points to,
    /// so the link stays a link.
    pub(crate) fn save(&self, path: &Path) -> anyhow::Result<()> {
        let is_symlink =
            std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink());
        let target = if is_symlink {
            std::fs::canonicalize(path)
                .with_context(|| format!("could not follow the link `{}`", path.display()))
                .hint(FIX_FILE_HINT)?
        } else {
            path.to_path_buf()
        };
        let path = target.as_path();
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        let hint = format!("check that `{}` is writable, then retry", dir.display());
        let current = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("could not read `{}`", path.display()))
                    .hint(FIX_FILE_HINT);
            }
        };
        let mut document: toml_edit::DocumentMut = current
            .parse()
            .with_context(|| format!("could not parse `{}`", path.display()))
            .hint(FIX_FILE_HINT)?;
        self.apply_to(&mut document);
        let text = document.to_string();
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create `{}`", dir.display()))
            .hint(hint.clone())?;
        let write = || -> std::io::Result<()> {
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(text.as_bytes())?;
            tmp.persist(path).map_err(|err| err.error)?;
            Ok(())
        };
        write()
            .with_context(|| format!("could not write `{}`", path.display()))
            .hint(hint)
    }

    /// Make the `instances` of `document` match this registry: entries it
    /// lacks are removed, and each saved entry's project, zone, and
    /// instance are set where they differ, keeping a changed value's
    /// spacing and same-line comment. Everything else, such as
    /// comments, other keys in an entry, and other top-level keys and
    /// tables, is left as it is. A new entry gets a blank line before it
    /// unless it is the first thing in the file.
    fn apply_to(&self, document: &mut toml_edit::DocumentMut) {
        use toml_edit::{Item, Table};

        let mut empty = document.to_string().trim().is_empty();
        // New entry tables go after every table already in the file.
        let mut next_position = last_position(document.as_table()).map_or(0, |last| last + 1);
        let root = document.as_table_mut();
        if !root.get("instances").is_some_and(Item::is_table_like) {
            let mut instances = Table::new();
            instances.set_implicit(true);
            root.insert("instances", Item::Table(instances));
        }
        let Some(instances) = root.get_mut("instances").and_then(Item::as_table_like_mut) else {
            return;
        };
        let stale: Vec<String> = instances
            .iter()
            .map(|(nickname, _)| nickname.to_string())
            .filter(|nickname| !self.instances.contains_key(nickname))
            .collect();
        for nickname in stale {
            instances.remove(&nickname);
        }
        for (nickname, entry) in &self.instances {
            if !instances.get(nickname).is_some_and(Item::is_table_like) {
                let mut table = Table::new();
                table.set_position(Some(next_position));
                next_position += 1;
                if !empty {
                    table.decor_mut().set_prefix("\n");
                }
                instances.insert(nickname, Item::Table(table));
            }
            empty = false;
            let Some(table) = instances
                .get_mut(nickname)
                .and_then(Item::as_table_like_mut)
            else {
                continue;
            };
            for (key, value) in [
                ("project", &entry.project),
                ("zone", &entry.zone),
                ("instance", &entry.instance),
            ] {
                match table.get_mut(key) {
                    Some(item) if item.as_str() == Some(value.as_str()) => {}
                    Some(item) => {
                        // Assign in place so the key keeps its spacing,
                        // and carry the old value's decor over so a
                        // same-line comment survives the change.
                        let decor = item.as_value().map(|old| old.decor().clone());
                        let mut replacement = toml_edit::Value::from(value.as_str());
                        if let Some(decor) = decor {
                            *replacement.decor_mut() = decor;
                        }
                        *item = Item::Value(replacement);
                    }
                    None => {
                        table.insert(key, toml_edit::value(value.as_str()));
                    }
                }
            }
        }
    }

    /// The instance saved under `nickname`.
    pub(crate) fn get(&self, nickname: &str) -> Option<&SavedInstance> {
        self.instances.get(nickname)
    }

    /// Save `entry` under `nickname`, returning the entry it replaced. An
    /// entry that [`Registry::load`] would refuse is an error, so a saved
    /// registry always loads again.
    pub(crate) fn insert(
        &mut self,
        nickname: String,
        entry: SavedInstance,
    ) -> anyhow::Result<Option<SavedInstance>> {
        if let Some(problem) = entry_problem(&nickname, &entry) {
            return Err(anyhow::anyhow!("cannot save this instance: {problem}")).hint(
                "use a nickname and project, zone, and instance names that start with a letter \
                 or digit, with no surrounding spaces or control characters",
            );
        }
        Ok(self.instances.insert(nickname, entry))
    }

    /// Forget `nickname`, returning what it pointed at.
    pub(crate) fn remove(&mut self, nickname: &str) -> Option<SavedInstance> {
        self.instances.remove(nickname)
    }

    /// Every saved nickname and the instance it points at, sorted by
    /// nickname.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &SavedInstance)> {
        self.instances
            .iter()
            .map(|(nickname, entry)| (nickname.as_str(), entry))
    }

    /// Every saved nickname, sorted.
    pub(crate) fn nicknames(&self) -> Vec<&str> {
        self.instances.keys().map(String::as_str).collect()
    }

    /// Whether nothing is saved.
    pub(crate) fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// The largest document position of `table` and the tables below it, if
/// any has one.
fn last_position(table: &toml_edit::Table) -> Option<isize> {
    let below = table.iter().filter_map(|(_, item)| match item {
        toml_edit::Item::Table(child) => last_position(child),
        toml_edit::Item::ArrayOfTables(array) => array.iter().filter_map(last_position).max(),
        _ => None,
    });
    table.position().into_iter().chain(below).max()
}

/// Why `value` cannot be saved as a nickname or as a project, zone, or
/// instance name, if it cannot: it must not be empty, have surrounding
/// whitespace, start with `-` (it would read as a flag on a command line),
/// or hold control characters.
fn value_problem(value: &str) -> Option<&'static str> {
    if value.trim().is_empty() {
        Some("is empty")
    } else if value.trim() != value {
        Some("starts or ends with whitespace")
    } else if value.starts_with('-') {
        Some("starts with `-`")
    } else if value.chars().any(char::is_control) {
        Some("holds a control character")
    } else {
        None
    }
}

/// Why `entry` cannot be saved under `nickname`, if it cannot. The one
/// rule both [`Registry::load`] and [`Registry::insert`] apply.
fn entry_problem(nickname: &str, entry: &SavedInstance) -> Option<String> {
    if let Some(problem) = value_problem(nickname) {
        return Some(format!("the nickname {nickname:?} {problem}"));
    }
    [
        ("project", &entry.project),
        ("zone", &entry.zone),
        ("instance", &entry.instance),
    ]
    .into_iter()
    .find_map(|(field, value)| {
        value_problem(value)
            .map(|problem| format!("the {field} {value:?} of `{nickname}` {problem}"))
    })
}

/// Whether `nickname` follows the nickname rules as it stands.
pub(crate) fn is_valid_nickname(nickname: &str) -> bool {
    value_problem(nickname).is_none()
}

/// A nickname as typed, trimmed. It must not be empty, start with `-`, or
/// hold control characters.
pub(crate) fn validate_nickname(raw: &str) -> anyhow::Result<String> {
    let nickname = raw.trim();
    if let Some(problem) = value_problem(nickname) {
        return Err(anyhow::anyhow!("the nickname {nickname:?} {problem}")).hint(
            "pass a nickname with --name that starts with a letter or digit, \
             or leave --name out to use the instance name",
        );
    }
    Ok(nickname.to_string())
}

/// A `--project`, `--instance`, or `--zone` value (named by `label`),
/// trimmed and checked against the rules every saved field follows.
pub(crate) fn validate_field(label: &str, raw: &str) -> anyhow::Result<String> {
    let value = raw.trim();
    if let Some(problem) = value_problem(value) {
        return Err(anyhow::anyhow!("{label} {value:?} {problem}")).hint(format!(
            "pass a non-empty {label} value that starts with a letter or digit"
        ));
    }
    Ok(value.to_string())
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
    match (force, can_prompt) {
        (true, _) => ReplaceStep::Replace,
        (false, true) => ReplaceStep::Ask,
        (false, false) => ReplaceStep::Refuse,
    }
}

/// The error for adding `nickname` when it is already saved and the
/// session cannot ask whether to replace it.
pub(crate) fn nickname_taken_error(nickname: &str, existing: &SavedInstance) -> anyhow::Error {
    Err::<(), _>(anyhow::anyhow!(
        "`{nickname}` is already saved ({existing})"
    ))
    .hint(format!(
        "pass --force to replace it, choose another nickname with --name, \
         or run `hpds gcp remove {}` first",
        shell_word(nickname)
    ))
    .unwrap_err()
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
        write!(f, "{}: {}", self.nickname, self.entry)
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
/// registry, an unknown nickname, and a missing nickname when the session
/// cannot prompt are errors that say what to do next; the last shows
/// `usage`, the command line with its nickname placeholder (for example
/// `hpds gcp remove <NICK>`).
pub(crate) fn resolve_saved(
    registry: &Registry,
    nickname: Option<&str>,
    can_prompt: bool,
    usage: &str,
) -> anyhow::Result<SavedChoice> {
    if registry.is_empty() {
        return Err(anyhow::anyhow!("no GCP instances are saved"))
            .hint("save one with `hpds gcp add`");
    }
    match nickname {
        Some(nickname) if registry.get(nickname).is_some() => {
            Ok(SavedChoice::Named(nickname.to_string()))
        }
        Some(nickname) => Err(anyhow::anyhow!(
            "no saved GCP instance is named `{nickname}`"
        ))
        .hint(format!(
            "saved nicknames: {}; leave the nickname out to pick one",
            registry.nicknames().join(", ")
        )),
        None if !can_prompt => Err(anyhow::anyhow!(
            "no nickname given, and hpds is running non-interactively so it cannot ask for one"
        ))
        .hint(format!(
            "name one of the saved instances ({}): `{usage}`",
            registry.nicknames().join(", ")
        )),
        None => Ok(SavedChoice::Pick(
            registry
                .instances
                .iter()
                .map(|(nickname, entry)| SavedOption {
                    nickname: nickname.clone(),
                    entry: entry.clone(),
                })
                .collect(),
        )),
    }
}

/// The nickname of a saved instance: `nickname` when given and saved,
/// otherwise picked with `prompt` from the saved entries. `usage` is shown
/// when no nickname was given and the session cannot prompt (see
/// [`resolve_saved`]).
pub(crate) fn pick_saved(
    registry: &Registry,
    nickname: Option<&str>,
    prompt: &str,
    usage: &str,
) -> anyhow::Result<String> {
    match resolve_saved(registry, nickname, ui::can_prompt(), usage)? {
        SavedChoice::Named(nickname) => Ok(nickname),
        SavedChoice::Pick(options) => Ok(ui::select(prompt, options)?.nickname),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_error;

    const USAGE: &str = "hpds gcp remove <NICK>";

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
        registry.insert("beta".into(), beta()).unwrap();
        registry.insert("alpha".into(), alpha()).unwrap();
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

    const COMMENTED: &str = r#"# Lab VMs, also edited by hand.
schema = 1

[instances.alpha]
# the main workbench
project = "example-lab-analysis"
zone = "us-west1-b"
instance = "alpha-workbench"
note = "shared with the methods group"

[instances.beta]
project = "example-lab-analysis"
zone = "us-central1-a"
instance = "beta-gpu-box"

[settings]
editor = "vim"
"#;

    const BETA_BLOCK: &str = "\n[instances.beta]\nproject = \"example-lab-analysis\"\n\
        zone = \"us-central1-a\"\ninstance = \"beta-gpu-box\"\n";

    fn commented_file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, COMMENTED).unwrap();
        (dir, path)
    }

    #[test]
    fn a_new_file_is_written_as_one_table_per_nickname() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        two_entries().save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[instances.alpha]\n\
             project = \"example-lab-analysis\"\n\
             zone = \"us-west1-b\"\n\
             instance = \"alpha-workbench\"\n\
             \n\
             [instances.beta]\n\
             project = \"example-lab-analysis\"\n\
             zone = \"us-central1-a\"\n\
             instance = \"beta-gpu-box\"\n"
        );
    }

    #[test]
    fn saving_unchanged_entries_leaves_the_file_as_it_was() {
        let (_dir, path) = commented_file();
        Registry::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), COMMENTED);
    }

    #[test]
    fn adding_an_entry_keeps_comments_order_and_unknown_keys() {
        let (_dir, path) = commented_file();
        let mut registry = Registry::load(&path).unwrap();
        registry
            .insert(
                "gamma".into(),
                entry("lorem-ipsum-study", "us-east1-b", "gamma-box"),
            )
            .unwrap();
        registry.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(COMMENTED), "text was:\n{text}");
        assert!(
            text.ends_with(
                "\n[instances.gamma]\nproject = \"lorem-ipsum-study\"\nzone = \"us-east1-b\"\n\
                 instance = \"gamma-box\"\n"
            ),
            "text was:\n{text}"
        );
        let reloaded = Registry::load(&path).unwrap();
        assert_eq!(reloaded.nicknames(), ["alpha", "beta", "gamma"]);
    }

    #[test]
    fn removing_an_entry_keeps_everything_else() {
        let (_dir, path) = commented_file();
        let mut registry = Registry::load(&path).unwrap();
        registry.remove("beta");
        registry.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            COMMENTED.replace(BETA_BLOCK, "")
        );
    }

    #[test]
    fn replacing_an_entry_changes_only_its_modeled_fields() {
        let (_dir, path) = commented_file();
        let mut registry = Registry::load(&path).unwrap();
        registry
            .insert(
                "alpha".into(),
                entry("example-lab-analysis", "us-west1-c", "alpha-workbench"),
            )
            .unwrap();
        registry.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            COMMENTED.replace("zone = \"us-west1-b\"", "zone = \"us-west1-c\"")
        );
    }

    #[test]
    fn replacing_a_value_keeps_its_same_line_comment_and_spacing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let text = "[instances.alpha]\n\
                    project = \"p\"\n\
                    zone   =   \"z\"   # the zone\n\
                    instance = \"i\"\n";
        std::fs::write(&path, text).unwrap();
        let mut registry = Registry::load(&path).unwrap();
        registry
            .insert("alpha".into(), entry("p", "us-west1-c", "i"))
            .unwrap();
        registry.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text.replace("\"z\"", "\"us-west1-c\"")
        );
    }

    #[test]
    fn replacing_an_inline_value_keeps_its_spacing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let text = "[instances]\nalpha = { project = \"p\", zone =  \"z\" , instance = \"i\" }\n";
        std::fs::write(&path, text).unwrap();
        let mut registry = Registry::load(&path).unwrap();
        registry
            .insert("alpha".into(), entry("p", "z2", "i"))
            .unwrap();
        registry.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text.replace("\"z\"", "\"z2\"")
        );
    }

    #[test]
    fn inline_entries_are_edited_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let text = "[instances]\nalpha = { project = \"p\", zone = \"z\", instance = \"i\", note = \"n\" }\n";
        std::fs::write(&path, text).unwrap();
        let mut registry = Registry::load(&path).unwrap();
        registry
            .insert("alpha".into(), entry("p", "z2", "i"))
            .unwrap();
        registry.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("note = \"n\""), "text was:\n{saved}");
        assert_eq!(
            Registry::load(&path).unwrap().get("alpha"),
            Some(&entry("p", "z2", "i"))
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
        assert_eq!(registry.insert("alpha".into(), alpha()).unwrap(), None);
        assert_eq!(
            registry.insert("alpha".into(), beta()).unwrap(),
            Some(alpha())
        );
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
            resolve_saved(&two_entries(), Some("beta"), false, USAGE).unwrap(),
            SavedChoice::Named("beta".into())
        );
    }

    #[test]
    fn no_nickname_offers_every_saved_entry() {
        assert_eq!(
            resolve_saved(&two_entries(), None, true, USAGE).unwrap(),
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
        let err = resolve_saved(&two_entries(), Some("gamma"), true, USAGE).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("gamma"), "out was: {out}");
        assert!(out.contains("alpha, beta"), "out was: {out}");
    }

    #[test]
    fn an_empty_registry_points_at_add() {
        for nickname in [None, Some("alpha")] {
            let err = resolve_saved(&Registry::default(), nickname, true, USAGE).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("hpds gcp add"), "out was: {out}");
        }
    }

    #[test]
    fn no_nickname_without_a_prompt_lists_the_saved_ones_and_the_usage() {
        let err = resolve_saved(&two_entries(), None, false, USAGE).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("non-interactively"), "out was: {out}");
        assert!(out.contains("alpha, beta"), "out was: {out}");
        assert!(out.contains("hpds gcp remove <NICK>"), "out was: {out}");
    }

    #[test]
    fn nicknames_must_not_start_with_a_dash_or_hold_control_characters() {
        for bad in ["-x", "--force", "a\tb", "line\nbreak", "bell\u{7}"] {
            let err = validate_nickname(bad).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("hint:"), "nickname {bad:?}, out was: {out}");
        }
        assert_eq!(validate_nickname("alpha-1").unwrap(), "alpha-1");
        assert_eq!(validate_nickname("my box").unwrap(), "my box");
    }

    #[test]
    fn entries_with_an_empty_field_are_rejected_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        for field in ["project", "zone", "instance"] {
            let mut values = vec![
                ("project", "\"p\""),
                ("zone", "\"z\""),
                ("instance", "\"i\""),
            ];
            for value in &mut values {
                if value.0 == field {
                    value.1 = "\"  \"";
                }
            }
            let body: String = values
                .iter()
                .map(|(key, value)| format!("{key} = {value}\n"))
                .collect();
            std::fs::write(&path, format!("[instances.alpha]\n{body}")).unwrap();
            let err = Registry::load(&path).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains(&path.display().to_string()), "out was: {out}");
            assert!(out.contains(field), "field {field}, out was: {out}");
            assert!(out.contains("hint:"), "out was: {out}");
        }
    }

    #[test]
    fn a_nickname_breaking_the_rules_is_rejected_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[instances.\"-x\"]\nproject = \"p\"\nzone = \"z\"\ninstance = \"i\"\n",
        )
        .unwrap();
        let err = Registry::load(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        assert!(out.contains("-x"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
    }

    #[test]
    fn a_file_that_is_not_utf8_gets_the_fix_or_delete_hint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, b"[instances.alpha]\nproject = \"\xff\"\n").unwrap();
        let err = Registry::load(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        assert!(out.contains("delete it to start over"), "out was: {out}");
        assert!(!out.contains("permissions"), "out was: {out}");
    }

    #[cfg(unix)]
    #[test]
    fn save_writes_through_a_symlinked_registry() {
        let dir = tempfile::tempdir().unwrap();
        let target_dir = dir.path().join("dotfiles");
        std::fs::create_dir(&target_dir).unwrap();
        let target = target_dir.join("gcp.toml");
        std::fs::write(&target, "").unwrap();
        let link = dir.path().join(FILE_NAME);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        two_entries().save(&link).unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link must stay a link"
        );
        assert_eq!(Registry::load(&target).unwrap(), two_entries());
    }

    #[test]
    fn insert_refuses_what_load_would_refuse() {
        let mut registry = Registry::default();
        let cases = [
            ("alpha-workbench ", alpha()),
            ("-x", alpha()),
            ("", alpha()),
            ("ok", entry("  ", "us-west1-b", "alpha-workbench")),
            (
                "ok",
                entry("example-lab-analysis", "us-west1-b ", "alpha-workbench"),
            ),
            ("ok", entry("example-lab-analysis", "us-west1-b", "-x")),
        ];
        for (nickname, entry) in cases {
            let err = registry
                .insert(nickname.into(), entry.clone())
                .expect_err(&format!("{nickname:?} -> {entry:?} must be refused"));
            let out = render_error(&err, false);
            assert!(out.contains("hint:"), "out was: {out}");
        }
        assert!(registry.is_empty());
    }

    #[test]
    fn padded_or_dash_fields_are_rejected_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        for (project, instance) in [(" p", "i"), ("p", "-x")] {
            std::fs::write(
                &path,
                format!(
                    "[instances.alpha]\nproject = {project:?}\nzone = \"z\"\ninstance = {instance:?}\n"
                ),
            )
            .unwrap();
            let err = Registry::load(&path).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains(&path.display().to_string()), "out was: {out}");
            assert!(out.contains("hint:"), "out was: {out}");
        }
    }

    #[test]
    fn field_values_are_trimmed_and_checked() {
        assert_eq!(
            validate_field("--instance", " alpha-workbench ").unwrap(),
            "alpha-workbench"
        );
        for bad in ["", "   ", "-x", "a\tb"] {
            let err = validate_field("--instance", bad).unwrap_err();
            let out = render_error(&err, false);
            assert!(out.contains("--instance"), "value {bad:?}, out was: {out}");
            assert!(out.contains("hint:"), "value {bad:?}, out was: {out}");
        }
    }

    #[test]
    fn a_failed_save_names_the_path_as_given() {
        // A directory where the file belongs makes the final rename fail.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::create_dir(&path).unwrap();
        let err = two_entries().save(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        // Where the temp dir's path holds a symlink (macOS `/var` is
        // `/private/var`), the canonical form must not appear: only a
        // symlinked registry file is followed.
        let canonical = std::fs::canonicalize(dir.path()).unwrap().join(FILE_NAME);
        if canonical != path {
            assert!(
                !out.contains(&canonical.display().to_string()),
                "out was: {out}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_through_a_symlinked_directory_keeps_the_path_as_given() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        // A directory where the file belongs makes the final rename fail.
        std::fs::create_dir(real.join(FILE_NAME)).unwrap();
        let path = linked.join(FILE_NAME);

        let err = two_entries().save(&path).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&path.display().to_string()), "out was: {out}");
        assert!(
            !out.contains(&real.join(FILE_NAME).display().to_string()),
            "out was: {out}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlinked_registry_is_an_error_naming_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfiles").join("gcp.toml");
        let link = dir.path().join(FILE_NAME);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = Registry::load(&link).unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains(&link.display().to_string()), "out was: {out}");
        assert!(
            out.contains(&target.display().to_string()),
            "out was: {out}"
        );
        let hint = out
            .lines()
            .find(|line| line.starts_with("hint:"))
            .unwrap_or_else(|| panic!("no hint in: {out}"));
        assert!(
            hint.contains(&link.display().to_string()),
            "hint was: {hint}"
        );
    }
}
