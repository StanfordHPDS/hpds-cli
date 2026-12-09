//! `junk-files`: committed files that should never be in a repo: editor
//! and session droppings, caches, tool working state, and secrets-looking
//! files.
//!
//! The pattern list lives in exactly one place: [`JUNK_PATTERNS`]. A file
//! pattern yields one finding per committed file; a directory pattern
//! yields one finding per committed directory, however many files it holds.

use std::collections::HashMap;

use super::{Check, Finding, Severity, git_failed_finding, tracked_files};
use crate::audit::AuditCtx;

pub(super) struct JunkFiles;

/// How one junk pattern recognizes a committed path.
enum Matcher {
    /// The file's name is exactly this.
    Basename(&'static str),
    /// Any directory component of the path is exactly this.
    Dir(&'static str),
    /// The file's name ends with this suffix (and is longer than it).
    Suffix(&'static str),
}

/// One junk pattern: how to match, how bad it is, and what the file is.
struct JunkPattern {
    matcher: Matcher,
    severity: Severity,
    label: &'static str,
}

/// Everything the check flags. Secrets-looking files are errors; the rest
/// is hygiene. The first matching pattern wins. Secrets come first, so one
/// inside a junk directory is still reported as a secret; directories come
/// next, so any other dropping inside one is counted with its directory.
const JUNK_PATTERNS: &[JunkPattern] = &[
    JunkPattern {
        matcher: Matcher::Suffix(".pem"),
        severity: Severity::Error,
        label: "looks like a private key",
    },
    JunkPattern {
        matcher: Matcher::Basename(".env"),
        severity: Severity::Error,
        label: "looks like an environment/secrets file",
    },
    JunkPattern {
        matcher: Matcher::Dir("__pycache__"),
        severity: Severity::Warn,
        label: "Python bytecode cache",
    },
    JunkPattern {
        matcher: Matcher::Dir(".ipynb_checkpoints"),
        severity: Severity::Warn,
        label: "Jupyter checkpoint",
    },
    JunkPattern {
        matcher: Matcher::Dir(".quarto"),
        severity: Severity::Warn,
        label: "Quarto working state",
    },
    JunkPattern {
        matcher: Matcher::Basename(".DS_Store"),
        severity: Severity::Warn,
        label: "macOS Finder junk",
    },
    JunkPattern {
        matcher: Matcher::Basename(".Rhistory"),
        severity: Severity::Warn,
        label: "R session history",
    },
    JunkPattern {
        matcher: Matcher::Basename(".RData"),
        severity: Severity::Warn,
        label: "R workspace image",
    },
];

impl Check for JunkFiles {
    fn id(&self) -> &str {
        "junk-files"
    }

    fn run(&self, ctx: &AuditCtx) -> Vec<Finding> {
        let tracked = match tracked_files(&ctx.repo) {
            Ok(tracked) => tracked,
            Err(err) => return vec![git_failed_finding(self.id(), &err)],
        };
        let mut hits: Vec<(&JunkPattern, Junk)> = Vec::new();
        // Where each junk directory sits in `hits`, so further files under
        // it add to its count instead of to the report.
        let mut dir_hits: HashMap<&str, usize> = HashMap::new();
        for path in &tracked {
            let Some(pattern) = JUNK_PATTERNS
                .iter()
                .find(|pattern| matches(&pattern.matcher, path))
            else {
                continue;
            };
            let dir = match pattern.matcher {
                Matcher::Dir(name) => junk_dir(path, name).map(|dir| (dir, name)),
                Matcher::Basename(_) | Matcher::Suffix(_) => None,
            };
            let Some((dir, name)) = dir else {
                hits.push((pattern, Junk::File(path)));
                continue;
            };
            let index = *dir_hits.entry(dir).or_insert_with(|| {
                hits.push((
                    pattern,
                    Junk::Dir {
                        path: dir,
                        name,
                        files: 0,
                    },
                ));
                hits.len() - 1
            });
            if let Some((_, Junk::Dir { files, .. })) = hits.get_mut(index) {
                *files += 1;
            }
        }
        hits.iter()
            .map(|(pattern, junk)| finding(self.id(), pattern, junk))
            .collect()
    }
}

/// One thing the check reports.
enum Junk<'a> {
    /// A committed junk file, by its repo-relative path.
    File(&'a str),
    /// A committed junk directory: its repo-relative path (for example
    /// `slides/.quarto`), its name (what a `.gitignore` should list), and
    /// how many tracked files it holds.
    Dir {
        path: &'a str,
        name: &'static str,
        files: usize,
    },
}

/// The finding for one piece of committed junk.
fn finding(check_id: &str, pattern: &JunkPattern, junk: &Junk) -> Finding {
    let (message, remediation) = match (junk, pattern.severity) {
        (Junk::File(path), Severity::Error) => (
            format!("`{path}` is committed ({})", pattern.label),
            format!(
                "run `git rm --cached {path}`, add it to .gitignore, and rotate the \
                 secret if the repo was ever pushed"
            ),
        ),
        (Junk::File(path), _) => (
            format!("`{path}` is committed ({})", pattern.label),
            format!(
                "run `git rm --cached {path}` and ignore it \
                 (`hpds git vaccinate --project` adds the common patterns)"
            ),
        ),
        (Junk::Dir { path, name, files }, _) => {
            let noun = if *files == 1 { "file" } else { "files" };
            (
                format!("`{path}/` is committed ({}, {files} {noun})", pattern.label),
                format!(
                    "run `git rm -r --cached {path}` and add `{name}/` to .gitignore \
                     (`hpds git vaccinate --project` adds the common patterns)"
                ),
            )
        }
    };
    Finding {
        check_id: check_id.to_string(),
        severity: pattern.severity,
        message,
        remediation,
    }
}

/// Does `path` (slash-separated, repo-relative) match this pattern?
fn matches(matcher: &Matcher, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match matcher {
        Matcher::Basename(base) => name == *base,
        Matcher::Dir(dir) => junk_dir(path, dir).is_some(),
        Matcher::Suffix(suffix) => name.len() > suffix.len() && name.ends_with(suffix),
    }
}

/// The outermost directory of `path` named `dir`, as the path up to and
/// including that component: `slides/.quarto` for
/// `slides/.quarto/vdoc/x.r`. The file's own name is never a directory.
fn junk_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let (parents, _name) = path.rsplit_once('/')?;
    let mut start = 0;
    for part in parents.split('/') {
        let end = start + part.len();
        if part == dir {
            return path.get(..end);
        }
        start = end + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{commit_all, ctx, init_repo, write};
    use super::*;

    #[test]
    fn clean_repo_has_no_junk_findings() {
        let (_tmp, repo) = init_repo();
        write(&repo, "analysis.R", "1 + 1\n");
        write(&repo, "envelope.txt", "not a .env file\n");
        commit_all(&repo, "add code", None);
        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn committed_session_droppings_warn_wherever_they_are() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".DS_Store", "x");
        write(&repo, "data/.DS_Store", "x");
        write(&repo, ".Rhistory", "x");
        write(&repo, ".RData", "x");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 4, "{findings:?}");
        for finding in &findings {
            assert_eq!(finding.severity, Severity::Warn);
            assert_eq!(finding.check_id, "junk-files");
            assert!(
                finding.remediation.contains("git rm --cached"),
                "{finding:?}"
            );
        }
        assert!(
            findings
                .iter()
                .any(|f| f.message.contains("data/.DS_Store")),
            "{findings:?}"
        );
    }

    #[test]
    fn cache_directories_match_on_any_path_component() {
        let (_tmp, repo) = init_repo();
        write(&repo, "src/__pycache__/mod.cpython-312.pyc", "x");
        write(
            &repo,
            "notebooks/.ipynb_checkpoints/nb-checkpoint.ipynb",
            "x",
        );
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 2, "{findings:?}");
    }

    #[test]
    fn a_file_merely_named_like_a_cache_dir_is_not_junk() {
        let (_tmp, repo) = init_repo();
        write(&repo, "notes/__pycache__", "a FILE named like the dir\n");
        commit_all(&repo, "odd name", None);
        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn committed_quarto_working_state_is_one_warning_per_directory() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".quarto/vdoc/.vdoc.1.r", "x");
        write(&repo, ".quarto/vdoc/.vdoc.2.r", "x");
        write(&repo, ".quarto/idx/report.qmd.json", "{}");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.check_id, "junk-files");
        assert_eq!(finding.severity, Severity::Warn);
        assert_eq!(
            finding.message,
            "`.quarto/` is committed (Quarto working state, 3 files)"
        );
        assert_eq!(
            finding.remediation,
            "run `git rm -r --cached .quarto` and add `.quarto/` to .gitignore \
             (`hpds git vaccinate --project` adds the common patterns)"
        );
    }

    #[test]
    fn quarto_working_state_nested_in_a_subproject_is_flagged() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".quarto/vdoc/.vdoc.1.r", "x");
        write(&repo, "slides/.quarto/vdoc/.vdoc.1.r", "x");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 2, "{findings:?}");
        let nested = findings
            .iter()
            .find(|f| f.message.contains("`slides/.quarto/`"))
            .unwrap_or_else(|| panic!("no finding for slides/.quarto: {findings:?}"));
        assert_eq!(
            nested.message,
            "`slides/.quarto/` is committed (Quarto working state, 1 file)"
        );
        assert!(
            nested
                .remediation
                .contains("`git rm -r --cached slides/.quarto`"),
            "{nested:?}"
        );
        assert!(
            nested.remediation.contains("add `.quarto/` to .gitignore"),
            "{nested:?}"
        );
    }

    #[test]
    fn a_file_merely_named_quarto_is_not_junk() {
        let (_tmp, repo) = init_repo();
        write(&repo, "notes/.quarto", "a FILE named like the dir\n");
        commit_all(&repo, "odd name", None);
        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn a_junk_directory_inside_a_junk_directory_is_reported_once() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".quarto/a.json", "{}");
        write(&repo, ".quarto/cache/.quarto/b.json", "{}");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].message.contains("`.quarto/`") && findings[0].message.contains("2 files"),
            "{findings:?}"
        );
    }

    #[test]
    fn a_dropping_inside_a_junk_directory_is_counted_with_the_directory() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".quarto/.DS_Store", "x");
        write(&repo, ".quarto/a.json", "{}");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(
            findings[0].message,
            "`.quarto/` is committed (Quarto working state, 2 files)"
        );
    }

    #[test]
    fn cache_directory_fixes_remove_the_whole_directory() {
        let (_tmp, repo) = init_repo();
        write(&repo, "src/__pycache__/a.cpython-312.pyc", "x");
        write(&repo, "src/__pycache__/b.cpython-312.pyc", "x");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(
            findings[0].message,
            "`src/__pycache__/` is committed (Python bytecode cache, 2 files)"
        );
        assert_eq!(
            findings[0].remediation,
            "run `git rm -r --cached src/__pycache__` and add `__pycache__/` to .gitignore \
             (`hpds git vaccinate --project` adds the common patterns)"
        );
    }

    #[test]
    fn a_secret_inside_a_junk_directory_is_still_an_error() {
        let (_tmp, repo) = init_repo();
        write(&repo, ".quarto/vdoc/.vdoc.1.r", "x");
        write(&repo, ".quarto/key.pem", "SECRET");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert!(
            findings.iter().any(|f| f.severity == Severity::Error
                && f.message.contains("`.quarto/key.pem`")
                && f.remediation.contains("rotate")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.severity == Severity::Warn && f.message.contains("`.quarto/`")),
            "{findings:?}"
        );
    }

    #[test]
    fn rendered_outputs_are_not_junk() {
        let (_tmp, repo) = init_repo();
        write(&repo, "report.qmd", "src\n");
        write(&repo, "report.html", "rendered\n");
        write(&repo, "report.pdf", "rendered\n");
        write(&repo, "standalone.html", "hand-written\n");
        commit_all(&repo, "add", None);

        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn committed_secrets_are_errors_with_rotation_advice() {
        let (_tmp, repo) = init_repo();
        write(&repo, "deploy/key.pem", "SECRET");
        write(&repo, ".env", "TOKEN=x\n");
        commit_all(&repo, "oops", None);

        let findings = JunkFiles.run(&ctx(&repo));
        assert_eq!(findings.len(), 2, "{findings:?}");
        for finding in &findings {
            assert_eq!(finding.severity, Severity::Error);
            assert!(finding.remediation.contains("rotate"), "{finding:?}");
        }
    }

    #[test]
    fn a_bare_pem_extension_alone_is_not_a_match() {
        let (_tmp, repo) = init_repo();
        // A file literally named ".pem" has no stem; leave it alone.
        write(&repo, ".pem", "odd\n");
        commit_all(&repo, "odd", None);
        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn untracked_junk_on_disk_is_not_reported() {
        let (_tmp, repo) = init_repo();
        write(&repo, "kept.txt", "x\n");
        commit_all(&repo, "add", None);
        write(&repo, ".DS_Store", "x");
        write(&repo, ".env", "TOKEN=x\n");
        assert_eq!(JunkFiles.run(&ctx(&repo)), Vec::new());
    }

    #[test]
    fn plain_directory_yields_a_git_error_finding() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let findings = JunkFiles.run(&ctx(tmp.path()));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].severity, Severity::Error);
    }
}
