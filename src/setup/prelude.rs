//! The apt prelude: the server profile's second step installs, in one apt
//! transaction, the packages every selected step needs.
//!
//! Each step declares its share ([`AptShare`]). The prelude registers the
//! third-party repositories the selected steps need and refreshes the
//! package lists once while, on threads of their own, it downloads and
//! verifies their package files; then it runs one `apt-get install` of
//! everything. An install that fails because the lists went out of date
//! in the meantime refreshes them and is retried, once per run. Anything
//! it cannot prepare is left out with a warning, and the owning step
//! installs it later through its own path, where a failure is reported as
//! that step's error.

use std::thread::{Scope, ScopedJoinHandle};

use anyhow::anyhow;

use super::{SYSTEM_UPDATES, SetupDeps, Step, server};
use crate::install::installers::rig;
use crate::install::{self, DownloadedPackage};
use crate::ui::{self, HintExt};

/// What a step contributes to the apt prelude when it is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AptShare {
    /// Nothing.
    None,
    /// Packages from the distribution's own repositories.
    Packages(&'static [&'static str]),
    /// Packages from a third-party repository the prelude registers first.
    Repo(AptRepo),
    /// A package file the prelude downloads and verifies.
    LocalDeb(LocalDeb),
}

/// A third-party apt repository a step installs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AptRepo {
    Docker,
    Rig,
}

impl AptRepo {
    /// The packages the owning step installs from this repository.
    fn packages(self) -> &'static [&'static str] {
        match self {
            AptRepo::Docker => server::DOCKER_PACKAGES,
            AptRepo::Rig => &[rig::RIG_APT_PACKAGE],
        }
    }

    /// The plan lines for registering this repository.
    fn plan(self) -> Vec<String> {
        match self {
            AptRepo::Docker => vec![server::DOCKER_REPO_PLAN.to_string()],
            AptRepo::Rig => rig::rig_repo_plan(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            AptRepo::Docker => "Docker",
            AptRepo::Rig => "rig",
        }
    }
}

/// A package file a step installs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalDeb {
    RstudioServer,
    CodeServer,
}

impl LocalDeb {
    /// The plan line for downloading and verifying this package.
    fn plan(self) -> &'static str {
        match self {
            LocalDeb::RstudioServer => {
                "download the latest stable RStudio Server amd64 package from Posit and verify its Debian package identity with dpkg-deb"
            }
            LocalDeb::CodeServer => server::CODE_SERVER_PACKAGE_PLAN,
        }
    }

    /// How the merged install line in the plan names this package.
    fn placeholder(self) -> &'static str {
        match self {
            LocalDeb::RstudioServer => "<verified rstudio-server package>",
            LocalDeb::CodeServer => "<verified code-server package>",
        }
    }

    /// When the prelude skips this package.
    fn skipped_when(self) -> &'static str {
        match self {
            LocalDeb::RstudioServer => "unless the installed version is current",
            LocalDeb::CodeServer => "unless code-server is installed",
        }
    }

    fn name(self) -> &'static str {
        match self {
            LocalDeb::RstudioServer => "RStudio Server",
            LocalDeb::CodeServer => "code-server",
        }
    }

    /// The name of the thread that prepares this package.
    fn thread_name(self) -> &'static str {
        match self {
            LocalDeb::RstudioServer => "hpds-prepare-rstudio-server",
            LocalDeb::CodeServer => "hpds-prepare-code-server",
        }
    }
}

/// What the prelude would do for a selection, before probing the host.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PreludePlan {
    /// Distribution packages, deduplicated, in plan order.
    pub(super) base: Vec<&'static str>,
    /// Third-party repositories, with the step each belongs to.
    pub(super) repos: Vec<(AptRepo, &'static str)>,
    /// Package files, with the step each belongs to.
    pub(super) debs: Vec<(LocalDeb, &'static str)>,
}

/// Collect the selected steps' shares, in plan order.
pub(super) fn prelude_plan(selected: &[Step]) -> PreludePlan {
    let mut plan = PreludePlan {
        base: Vec::new(),
        repos: Vec::new(),
        debs: Vec::new(),
    };
    for step in selected {
        match step.apt {
            AptShare::None => {}
            AptShare::Packages(packages) => push_unique(&mut plan.base, packages),
            AptShare::Repo(repo) => {
                if !plan.repos.iter().any(|(known, _)| *known == repo) {
                    plan.repos.push((repo, step.title));
                }
            }
            AptShare::LocalDeb(deb) => {
                if !plan.debs.iter().any(|(known, _)| *known == deb) {
                    plan.debs.push((deb, step.title));
                }
            }
        }
    }
    plan
}

fn push_unique<'a>(list: &mut Vec<&'a str>, items: &[&'a str]) {
    for item in items {
        if !list.contains(item) {
            list.push(item);
        }
    }
}

/// The hint on a prelude failure the user must fix by hand.
const RERUN_HINT: &str =
    "fix the apt error above and rerun server setup; completed steps are idempotent";

/// The `apt-get install -y <packages>` arguments.
fn install_args<'a>(packages: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["install", "-y"];
    args.extend_from_slice(packages);
    args
}

/// The plan lines for the prelude over `all`, the whole profile: what it
/// does when every step is selected. Unselected steps' shares are left
/// out at run time, as are repositories and packages already installed.
pub(super) fn describe(all: &[Step]) -> Vec<String> {
    let plan = prelude_plan(all);
    let mut lines = Vec::new();
    for (repo, title) in &plan.repos {
        for line in repo.plan() {
            lines.push(format!("for {title}, unless installed: {line}"));
        }
    }
    for (deb, title) in &plan.debs {
        lines.push(format!(
            "for {title}, {}: {}",
            deb.skipped_when(),
            deb.plan()
        ));
    }
    let refresh = install::apt_get_command_line(&["update"]);
    if all.iter().any(|step| step.title == SYSTEM_UPDATES) {
        lines.push(format!(
            "{refresh} (unless {SYSTEM_UPDATES} refreshed the lists and this run added no apt sources)"
        ));
    } else {
        lines.push(refresh);
    }
    if !plan.repos.is_empty() {
        lines.push(
            "if the refresh fails: remove the apt sources this run added and refresh again (their steps then install their own packages)"
                .to_string(),
        );
    }
    let mut merged = plan.base.clone();
    for (repo, _) in &plan.repos {
        push_unique(&mut merged, repo.packages());
    }
    for (deb, _) in &plan.debs {
        merged.push(deb.placeholder());
    }
    lines.push(install::apt_get_command_line(&install_args(&merged)));
    if merged != plan.base {
        lines.push(format!(
            "if that install fails: {} (the other steps then install their own packages)",
            install::apt_get_command_line(&install_args(&plan.base))
        ));
    }
    lines.push(
        "if an install fails because the package lists are out of date: refresh them, then retry that install once (at most one such refresh per run)"
            .to_string(),
    );
    lines
}

/// Run the prelude for `selected`, returning the titles of the steps
/// whose [`AptShare::Packages`] it installed. `lists_fresh` says the
/// package lists were already refreshed in this run; the prelude then
/// refreshes them only when it registers an apt repository. An install
/// that fails because the lists are out of date refreshes them and is
/// retried, once per run. Fails only when the package lists cannot be
/// refreshed even without this run's repositories; when an install finds
/// the lists out of date and refreshing them fails, in which case this
/// run's repositories stay registered and the install of the distribution
/// packages alone is not tried; or when the install of the distribution
/// packages alone fails.
pub(super) fn run(
    selected: &[Step],
    deps: &SetupDeps,
    lists_fresh: bool,
) -> anyhow::Result<Vec<&'static str>> {
    let plan = prelude_plan(selected);
    let base_titles: Vec<&'static str> = selected
        .iter()
        .filter(|step| matches!(step.apt, AptShare::Packages(_)))
        .map(|step| step.title)
        .collect();

    // Each package file is prepared on a thread of its own while this
    // thread registers the repositories and refreshes the package lists.
    // The files stay on disk until this function returns, after apt has
    // installed them.
    let (refreshed, registered, packages) = std::thread::scope(|scope| {
        let preparations: Vec<Preparation> = plan
            .debs
            .iter()
            .map(|(deb, title)| Preparation::start(scope, *deb, title, deps))
            .collect();
        let mut registered = register_missing(&plan, deps);
        let refreshed = if lists_fresh && registered.is_empty() {
            Ok(())
        } else {
            refresh(deps, &mut registered)
        };
        let running: Vec<&str> = preparations
            .iter()
            .filter(|preparation| preparation.is_running())
            .map(|preparation| preparation.deb.name())
            .collect();
        if let Some(line) = waiting_line(&running) {
            ui::println(&line);
        }
        let packages: Vec<(DownloadedPackage, String)> = preparations
            .into_iter()
            .filter_map(|preparation| preparation.finish(deps))
            .collect();
        (refreshed, registered, packages)
    });
    refreshed?;
    let mut extra: Vec<&'static str> = Vec::new();
    for registered in &registered {
        push_unique(&mut extra, registered.repo.packages());
    }

    let mut merged = plan.base.clone();
    push_unique(&mut merged, &extra);
    merged.extend(packages.iter().map(|(_, path)| path.as_str()));
    if merged.is_empty() {
        return Ok(base_titles);
    }
    let mut may_refresh = true;
    let first = match install_or_refresh(
        deps,
        "installing the system libraries and the selected steps' packages",
        &merged,
        &mut may_refresh,
    ) {
        Ok(()) => return Ok(base_titles),
        Err(InstallFailure::Refresh(err)) => return Err(err),
        Err(InstallFailure::Install(err)) => err,
    };
    if merged == plan.base || plan.base.is_empty() {
        // After a recovery from out-of-date lists the failure is one the
        // user must look into, so it carries the same advice as a failed
        // fallback; the new error replaces the step's own hint, which would
        // otherwise win. Without a recovery, apt's error is reported as it
        // always has been.
        let recovered = !may_refresh;
        return if recovered {
            Err(anyhow!(
                "{first:#}; the install was retried after refreshing the out-of-date package lists"
            ))
            .hint(RERUN_HINT)
        } else {
            Err(first)
        };
    }
    ui::warn(&format!(
        "the combined apt install failed ({first:#}); retrying with the distribution packages only, and the other steps will install their own"
    ));
    match install_or_refresh(
        deps,
        "installing the distribution packages",
        &plan.base,
        &mut may_refresh,
    ) {
        Ok(()) => Ok(base_titles),
        Err(InstallFailure::Refresh(err)) => Err(err),
        Err(InstallFailure::Install(second)) => Err(anyhow!(
            "{second:#}; the combined install had failed first: {first:#}"
        ))
        .hint(RERUN_HINT),
    }
}

/// Why [`install_or_refresh`] failed.
enum InstallFailure {
    /// The install failed, and was retried when the package lists were
    /// out of date.
    Install(anyhow::Error),
    /// The install found the package lists out of date, and refreshing
    /// them failed. Another install would meet the same lists.
    Refresh(anyhow::Error),
}

/// Install `packages`, announced as `what`. When the install fails
/// because the package lists are out of date and `may_refresh` is still
/// set, clear it, refresh the lists, and retry the install once.
fn install_or_refresh(
    deps: &SetupDeps,
    what: &str,
    packages: &[&str],
    may_refresh: &mut bool,
) -> Result<(), InstallFailure> {
    let failed = match deps.install.run_apt_step(what, &install_args(packages)) {
        Ok(_) => return Ok(()),
        Err(err) => err,
    };
    if !*may_refresh || !lists_out_of_date(&format!("{failed:#}")) {
        return Err(InstallFailure::Install(failed));
    }
    *may_refresh = false;
    ui::warn(&format!(
        "the apt package lists are out of date ({failed:#}); refreshing them and retrying the install once"
    ));
    // Unlike [`refresh`], a failure here keeps this run's apt sources and
    // the caller skips the install of the distribution packages alone. The
    // lists were refreshed with those sources in place moments ago and
    // `packages` may name their packages, so removing them would not help
    // the retry; and the distribution-only install would read the same
    // stale lists. The trade-off is that the run stops at this step with
    // the sources still registered, for the owning steps to use or retry.
    if let Err(err) = deps
        .install
        .run_apt_step("refreshing the out-of-date apt package lists", &["update"])
    {
        let refresh_failed: anyhow::Result<()> = Err(anyhow!(
            "{err:#}; the install had failed because the package lists were out of date: {failed:#}"
        ));
        return refresh_failed
            .hint(RERUN_HINT)
            .map_err(InstallFailure::Refresh);
    }
    deps.install
        .run_apt_step(what, &install_args(packages))
        .map(|_| ())
        .map_err(InstallFailure::Install)
}

/// Whether `error`, the display text of a failed apt command, has a
/// `Failed to fetch` line that carries a 404 status or a `Hash Sum
/// mismatch`. The first means the package lists name a package version
/// the archive has since removed; the second, that they disagree with the
/// file the mirror serves now. A refresh of the lists can cure both. Other
/// download failures, such as DNS errors, timeouts, and 5xx responses,
/// return false: apt follows them with the same `Unable to fetch some
/// archives` line, but a refresh does not cure them.
fn lists_out_of_date(error: &str) -> bool {
    error.lines().any(|line| {
        line.contains("Failed to fetch")
            && (line.split_whitespace().any(|word| word == "404")
                || line.contains("Hash Sum mismatch"))
    })
}

/// Register the repositories in `plan` whose packages still need
/// installing. One that cannot be registered is left out with a warning.
fn register_missing(plan: &PreludePlan, deps: &SetupDeps) -> Vec<Registered> {
    let mut registered = Vec::new();
    for (repo, title) in &plan.repos {
        if !repo_missing(*repo, deps) {
            continue;
        }
        match register(*repo, deps) {
            Ok(created) => registered.push(Registered {
                repo: *repo,
                created,
            }),
            Err(err) => ui::warn(&format!(
                "could not register the {} apt repository ({err:#}); {title} will install it itself",
                repo.name()
            )),
        }
    }
    registered
}

/// A verified package file and the path `apt-get` installs it from, or
/// `None` when the package is current.
type Prepared = anyhow::Result<Option<(DownloadedPackage, String)>>;

/// One package file being prepared.
struct Preparation<'scope> {
    deb: LocalDeb,
    title: &'static str,
    /// The thread preparing it, with its output captured; `None` when no
    /// thread could be started, and the package is prepared on this one
    /// when it is collected.
    thread: Option<ScopedJoinHandle<'scope, (Prepared, ui::Transcript)>>,
}

impl<'scope> Preparation<'scope> {
    /// Start preparing `deb` on a thread of its own. The preparation only
    /// probes, downloads, and runs `dpkg-deb`: it never asks for sudo or
    /// prompts, so capturing its output costs it nothing.
    fn start<'a: 'scope>(
        scope: &'scope Scope<'scope, '_>,
        deb: LocalDeb,
        title: &'static str,
        deps: &SetupDeps<'a>,
    ) -> Self {
        let thread_deps = deps.for_thread();
        let log_path = ui::log_path();
        let spawned = std::thread::Builder::new()
            .name(deb.thread_name().to_string())
            .spawn_scoped(scope, move || {
                ui::with_log_path(log_path, || ui::capture(|| prepare_file(deb, &thread_deps)))
            });
        Preparation {
            deb,
            title,
            thread: started(spawned, deb),
        }
    }

    /// Whether its thread is still preparing the package.
    fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    /// Wait for the package and replay what its preparation printed. A
    /// package that could not be prepared, including one whose thread
    /// panicked, is left out with a warning.
    fn finish(self, deps: &SetupDeps) -> Option<(DownloadedPackage, String)> {
        let prepared = match self.thread {
            Some(thread) => match thread.join() {
                Ok((prepared, transcript)) => {
                    ui::replay(&transcript);
                    prepared
                }
                // The panic hook has already reported the panic itself.
                Err(_) => Err(anyhow!("its preparation stopped unexpectedly")),
            },
            None => prepare_file(self.deb, deps),
        };
        match prepared {
            Ok(found) => found,
            Err(err) => {
                ui::warn(&format!(
                    "could not prepare the {} package ({err:#}); {} will install it itself",
                    self.deb.name(),
                    self.title
                ));
                None
            }
        }
    }
}

/// The thread that `spawned` started, or `None` with a warning when it
/// could not start; `deb` is then prepared after the refresh instead.
fn started<T>(spawned: std::io::Result<T>, deb: LocalDeb) -> Option<T> {
    match spawned {
        Ok(thread) => Some(thread),
        Err(err) => {
            ui::warn(&format!(
                "could not start a background thread ({err}); preparing the {} package after the apt refresh instead",
                deb.name()
            ));
            None
        }
    }
}

/// The line announcing the package downloads in `running`, which are
/// still under way once the package lists are refreshed, or `None` when
/// every download has finished.
fn waiting_line(running: &[&str]) -> Option<String> {
    let (last, rest) = running.split_last()?;
    let (names, noun) = if rest.is_empty() {
        ((*last).to_string(), "download")
    } else {
        (format!("{} and {last}", rest.join(", ")), "downloads")
    };
    Some(format!("waiting for the {names} {noun} to finish"))
}

/// Prepare `deb` and resolve the path `apt-get` installs it from.
fn prepare_file(deb: LocalDeb, deps: &SetupDeps) -> Prepared {
    let Some(package) = prepare(deb, deps)? else {
        return Ok(None);
    };
    let path = server::absolute_package_path(&package)?;
    Ok(Some((package, path)))
}

/// A repository the prelude registered in this run.
struct Registered {
    repo: AptRepo,
    /// The source file this run created, if it did not exist before.
    created: Option<&'static str>,
}

/// Refresh the package lists. If that fails while this run's own
/// repository sources are in place, remove those sources, leave their
/// repositories out of `registered`, and refresh once more: one
/// unreachable third-party repository must not stop the distribution
/// packages from installing. The owning steps register their repositories
/// again later and report their own errors.
fn refresh(deps: &SetupDeps, registered: &mut Vec<Registered>) -> anyhow::Result<()> {
    let first = match deps
        .install
        .run_apt_step("refreshing apt package lists", &["update"])
    {
        Ok(_) => return Ok(()),
        Err(err) => err,
    };
    if !registered.iter().any(|repo| repo.created.is_some()) {
        return Err(first);
    }
    let mut unwound = Vec::new();
    registered.retain(|registered| {
        let Some(path) = registered.created else {
            return true;
        };
        let what = format!(
            "removing the {} apt source this run added",
            registered.repo.name()
        );
        if let Err(err) = deps.install.run_sudo_step(&what, "rm", &["-f", path]) {
            ui::warn(&format!("could not remove `{path}`: {err:#}"));
        }
        unwound.push(registered.repo.name());
        false
    });
    ui::warn(&format!(
        "refreshing the apt package lists failed ({first:#}); retrying without the {} apt {}, whose steps will install their own packages",
        unwound.join(" and "),
        if unwound.len() == 1 {
            "repository"
        } else {
            "repositories"
        }
    ));
    deps.install
        .run_apt_step("refreshing apt package lists again", &["update"])
        .map(|_| ())
        .map_err(|second| anyhow!("{second:#}; the first refresh had failed too: {first:#}"))
        .hint(RERUN_HINT)
}

/// Whether the packages from `repo` still need installing.
fn repo_missing(repo: AptRepo, deps: &SetupDeps) -> bool {
    match repo {
        AptRepo::Docker => server::docker_missing(deps.install.runner),
        AptRepo::Rig => (deps.installer_lookup)("rig")
            .map(|installer| installer.detect(&deps.install).is_none())
            .unwrap_or(true),
    }
}

/// Register `repo`, returning the source file this call created, if it
/// did not exist before.
fn register(repo: AptRepo, deps: &SetupDeps) -> anyhow::Result<Option<&'static str>> {
    match repo {
        AptRepo::Docker => {
            let created = server::register_docker_repo(deps.server_host, deps.install.runner)?;
            Ok(created.then_some(server::DOCKER_SOURCES))
        }
        AptRepo::Rig => {
            let existed = deps
                .server_host
                .exists(std::path::Path::new(rig::RIG_SOURCES));
            rig::register_rig_repo(&deps.install)?;
            Ok((!existed).then_some(rig::RIG_SOURCES))
        }
    }
}

/// The verified package file for `deb`, or `None` when it is current.
fn prepare(deb: LocalDeb, deps: &SetupDeps) -> anyhow::Result<Option<DownloadedPackage>> {
    match deb {
        LocalDeb::RstudioServer => {
            (deps.installer_lookup)("rstudio-server")?.prepare_package(&deps.install)
        }
        LocalDeb::CodeServer => server::prepare_code_server(deps.server_host, deps.install.runner),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_line_names_every_download_still_running() {
        assert_eq!(waiting_line(&[]), None);
        assert_eq!(
            waiting_line(&["code-server"]).as_deref(),
            Some("waiting for the code-server download to finish")
        );
        assert_eq!(
            waiting_line(&["RStudio Server", "code-server"]).as_deref(),
            Some("waiting for the RStudio Server and code-server downloads to finish")
        );
        assert_eq!(
            waiting_line(&["a", "b", "c"]).as_deref(),
            Some("waiting for the a, b and c downloads to finish")
        );
    }

    #[test]
    fn a_thread_that_cannot_start_is_reported_and_left_to_this_one() {
        let (thread, transcript) = ui::capture(|| {
            started::<()>(
                Err(std::io::Error::other("resource temporarily unavailable")),
                LocalDeb::CodeServer,
            )
        });
        assert_eq!(thread, None);
        let recorded = transcript.lines();
        let lines: Vec<&str> = recorded.iter().map(|(_, line)| line.as_str()).collect();
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert!(
            lines[0].contains(
                "could not start a background thread (resource temporarily unavailable); preparing the code-server package after the apt refresh instead"
            ),
            "{lines:#?}"
        );
    }

    /// The error `apt-get install` raised on a fresh Ubuntu 24.04 server
    /// whose package lists named security updates the archive had since
    /// superseded.
    const STALE_INSTALL: &str = "`apt-get` failed: E: Failed to fetch http://security.ubuntu.com/ubuntu/pool/main/p/python3.12/libpython3.12-dev_3.12.3-1ubuntu0.19_amd64.deb  404  Not Found [IP: 91.189.91.82 80]
E: Failed to fetch http://security.ubuntu.com/ubuntu/pool/main/p/python3.12/python3.12-dev_3.12.3-1ubuntu0.19_amd64.deb  404  Not Found [IP: 91.189.91.82 80]
E: Failed to fetch http://security.ubuntu.com/ubuntu/pool/universe/p/python3.12/python3.12-venv_3.12.3-1ubuntu0.19_amd64.deb  404  Not Found [IP: 91.189.91.82 80]
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?";

    #[test]
    fn stale_package_lists_are_recognized_in_apt_errors() {
        assert!(lists_out_of_date(STALE_INSTALL));
        assert!(lists_out_of_date(
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.5.0-2ubuntu10.6_amd64.deb  404  Not Found"
        ));
        assert!(lists_out_of_date(
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.5.0-2ubuntu10.6_amd64.deb  Hash Sum mismatch
   Hashes of expected file:
    - SHA256:2b5d0f9c4e8a1f7b3c6d9e0a4b8c2f1e7d3a9b5c0e6f4a8d2b7c1e9f3a5d0b6c
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?"
        ));
    }

    #[test]
    fn other_apt_errors_are_not_taken_for_stale_package_lists() {
        for error in [
            "`apt-get` failed: E: Unable to locate package foo",
            "`apt-get` failed: E: Sub-process /usr/bin/dpkg returned an error code (1)",
            "`apt-get` failed: dpkg: error processing package docker-ce (--configure):\n installed docker-ce package post-installation script subprocess returned error exit status 1",
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.5.0-2ubuntu10.6_amd64.deb  Temporary failure resolving 'archive.ubuntu.com'
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?",
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.5.0-2ubuntu10.6_amd64.deb  Could not connect to archive.ubuntu.com:80 (185.125.190.36), connection timed out
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?",
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.5.0-2ubuntu10.6_amd64.deb  503  Service Unavailable [IP: 185.125.190.36 80]
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?",
            "`apt-get` failed: E: Failed to fetch http://archive.ubuntu.com/ubuntu/pool/main/l/libx404/libx404_1.404-1_amd64.deb  503  Service Unavailable [IP: 185.125.190.36 80]
E: Unable to fetch some archives, maybe run apt-get update or try with --fix-missing?",
            "`apt-get` failed: E: You don't have enough free space in /var/cache/apt/archives/.",
        ] {
            assert!(!lists_out_of_date(error), "{error}");
        }
    }

    #[test]
    fn a_started_thread_is_kept_without_a_warning() {
        let (thread, transcript) = ui::capture(|| started(Ok(7), LocalDeb::RstudioServer));
        assert_eq!(thread, Some(7));
        assert!(transcript.is_empty());
    }
}
