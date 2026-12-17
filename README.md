# hpds-cli

[![CI](https://github.com/StanfordHPDS/hpds-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/StanfordHPDS/hpds-cli/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/StanfordHPDS/hpds-cli?label=release)](https://github.com/StanfordHPDS/hpds-cli/releases/latest)

`hpds` is the command-line tool for the Stanford Health Policy Data Science lab.
It is a single binary for macOS, Linux, and Windows that does three jobs:

1. **Scaffold** projects from lab templates (`hpds init`, `hpds use ...`).
2. **Set up machines** with the lab toolchain (`hpds install ...`, `hpds setup`).
3. **Audit repos** against lab standards, locally and across the GitHub org (`hpds audit`, `hpds audit all`).

Formatting and linting are provided by the lab's separate [togi](https://github.com/StanfordHPDS/togi) tool.

Everything works with zero configuration; `hpds.toml` only overrides defaults.
The defaults encode several of the lab's agreements.

## Install

The install script downloads a prebuilt binary for your platform and places it on your `PATH`:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/StanfordHPDS/hpds-cli/releases/latest/download/hpds-installer.sh | sh
```

On Windows, use the PowerShell installer:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/StanfordHPDS/hpds-cli/releases/latest/download/hpds-installer.ps1 | iex"
```

With Homebrew:

```sh
brew install StanfordHPDS/tap/hpds
```

From source with Cargo (needs a stable Rust toolchain):

```sh
cargo install --git https://github.com/StanfordHPDS/hpds-cli hpds
```

Confirm the install:

```console
$ hpds version
hpds 0.1.0   # no-verify
```

## Quickstart

### Scaffold a project

`hpds init` walks you through a new or existing project interactively.
For scripts and CI, drive it non-interactively with flags:

```console
$ hpds init
$ hpds init --yes --language both --use pipeline,readme
```

Add individual components to a project that already exists.
`hpds use` with no argument lists what's available:

```console
$ hpds use
$ hpds use hpds.toml
$ hpds use readme
$ hpds use pipeline --kind targets
```

Generate Docker, Apptainer, or both container definitions with the project
runtime metadata available in the current directory:

```console
$ hpds use container --kind docker --language r
$ hpds use container --kind both --language both --r-version 4.4.3
```

For R projects, `--r-version` takes precedence over `R.Version` in
`renv.lock`. When neither is available, hpds resolves the current R release.
For Python projects, an existing `.python-version` is copied before the first
locked `uv sync`; projects without that optional file continue to use their
`pyproject.toml` and `uv.lock` metadata. Regenerate the container files if you
add or remove `.python-version` later. Docker generation also creates a
`.dockerignore` that excludes host environments and caches while retaining
project source, lockfiles, `.Rprofile`, and vendored files under `renv/`.
During a container build, the generated files download the matching hpds
release for Linux amd64 or arm64 and verify its published SHA256 checksum
before installing it.

To use the same locked environment in Visual Studio Code or Positron, first
generate a Dockerfile and then add the opt-in Dev Container configuration:

```console
$ hpds use container --kind docker --language both
$ hpds use devcontainer
```

In either editor, run `Dev Containers: Reopen in Container` from the Command
Palette. After changing the configuration, run `Dev Containers: Rebuild
Container`. To open the production analysis image interactively outside an editor, use
`docker build --target hpds-analysis -t my-project-analysis .` and then
`docker run --rm -it my-project-analysis`.

`hpds use devcontainer` runs offline. It checks for the generated `hpds-dev` target
and creates `.devcontainer/devcontainer.json` plus setup guidance in
`.devcontainer/README.md`; it does not build or start a container. The editor
workspace is mounted under `/workspaces/<checkout-folder>`, while Python, R,
and their caches remain under `/opt` so the source mount cannot hide them.
Existing customized Dockerfiles are validated and left untouched. Projects
with older Dockerfiles must regenerate or manually adopt the `hpds-project`,
`hpds-dev`, and final `hpds-analysis` stage contract first.

The generated configuration uses the checkout folder literally because
Positron does not substitute variables in build arguments. Regenerate it with
`hpds use devcontainer --force` after renaming the checkout. On Linux, set its
literal `HPDS_UID` and `HPDS_GID` arguments from `id -u` and `id -g`, then
rebuild. Windows Dev Container use has not yet been validated.

Formatting and linting the code you write there is [togi](https://github.com/StanfordHPDS/togi)'s job (`togi format`, `togi lint`). `hpds install togi` installs the latest stable release by default; run it again to update the installed entry point. Use `--version X.Y.Z` when you need an exact entry-point release. Project-level togi version locks and dispatch are planned upstream and are not interpreted by hpds.

### Slides, posters, and dissertations

Fetch the lab's document templates into the current directory:

```console
$ hpds use slides
$ hpds use poster
$ hpds use thesis
```

Each command creates a subdirectory named after its template repository.
Use `thesis` for the Stanford dissertation and thesis template.

| Component | Template repository | Destination subdirectory |
| --- | --- | --- |
| `slides` | [StanfordHPDS/hpds-slides-theme](https://github.com/StanfordHPDS/hpds-slides-theme) | `hpds-slides-theme/` |
| `poster` | [StanfordHPDS/hpds-poster](https://github.com/StanfordHPDS/hpds-poster) | `hpds-poster/` |
| `thesis` | [StanfordHPDS/typst-stanford-thesis](https://github.com/StanfordHPDS/typst-stanford-thesis) | `typst-stanford-thesis/` |

All three commands require network access. For slides and posters, `hpds`
uses `quarto use template` when Quarto is on `PATH`; otherwise it clones
the repository. The thesis template is always cloned. Cloning uses the
GitHub CLI (`gh`) when available, or `git` otherwise, and requires Git
even when using `gh`.

Existing destination directories are refused, including empty directories
and when `--force` is given. Choose another working directory or move the
existing destination before fetching again.

### Set up a machine

Install a single tool:

```console
$ hpds install quarto
✓ quarto 1.8.27 already installed
```

On a Linux server, `hpds install rstudio-server` also checks the
`rstudio-server` service, including when the current version is already
installed, and resets and restarts it when it is not running. The service
needs R, so install R first (`hpds install r`); when the service still will
not start, the command fails and says how to recover.

`hpds setup` runs the whole toolchain bundle.
Preview the plan before it runs:

```console
$ hpds setup --plan
$ hpds setup --profile dev
```

The supported way to provision a lab server is:

```console
$ hpds setup --profile server --yes
```

The Linux-only server profile first applies pending Ubuntu updates: it
refreshes the package lists (`apt-get update`) and upgrades the installed
packages (`apt-get upgrade`). Because it runs `upgrade` rather than
`full-upgrade`, apt may keep back an update that needs new packages, such as
a new kernel; run `sudo apt-get full-upgrade` yourself to take those. When the
updates leave a reboot pending, setup says so under its next steps; it never
reboots the server itself. The profile then installs the official Docker
Engine packages, stable Rust, R, Python, Quarto, TinyTeX, RStudio Server,
code-server, and the lab command-line tools. It adds the invoking user to the
Docker group, merges the managed RStudio and code-server preferences (the
code-server ones also turn off its AI chat features and telemetry), and
enables that user's code-server service. Log in again after the run before
using Docker without `sudo`. The profile does not install Miniconda. With
`--yes`, the user-space installs (Rust, Quarto, TinyTeX, gh, DuckDB, and uv
with its tools) run on a background thread while the system steps run, so
some steps can finish before steps planned ahead of them. `dev` (the
default) installs the toolchain on your own machine.

Either profile keeps the terminal short. It opens with one line that names
the profile, the number of steps, and the log; shows one `[n/N] title` line
per step, marked ✓ or ✗ when the step finishes, with a failed step's error
indented beneath it (n counts the steps finished so far, so the lines read 1
to N in the order the steps finish, while the log numbers each step by its
place in the plan); and ends with a one-line tally and a `Next steps:` list
of anything left for you to do, such as setting a git identity or logging in
to GitHub with `gh auth login`.

Everything else goes to `~/hpds-setup.log` in your home directory. Each run
appends a section that starts with a `=== hpds setup --profile <profile> ===`
header and the hpds version, start time, and OS. The section holds the run's
full output, including each step's header (a background step's is marked as
having run in the background) and every warning, and every command the run
ran, git and gh included, with whether it succeeded, its stdout, and its stderr. It ends
with the setup summary and the tally. When `HOME` is not set, setup runs
without a log and says so on its opening line.

`-v` (`--verbose`) shows the full output on the terminal as well, echoing
each command as it runs; the log is still written.
`-q` (`--quiet`) hides the opening line, the step lines, and the tally, but
never a failed step's error or the next steps.

### Audit a repo

Audit the current repo against lab standards, or emit JSON for the bot:

```console
$ hpds audit
errors:
  ✗ [lifecycle-metadata] the repo has no hpds.toml
    fix: run `hpds use hpds.toml`
  ✗ [readme] the repo has no README
    fix: add one, for example with `hpds use readme`

$ hpds audit --format json
```

Sweep every repo in the org into one report:

```console
$ hpds audit all --limit 50
```

### Git & GitHub helpers

Apply the lab's global git ignore patterns, configure sensible git defaults, and create a repo the lab-manual way:

```console
$ hpds git vaccinate
✓ added 22 ignore pattern(s) to ~/.gitignore

$ hpds git setup
$ hpds repo create
```

### What is waiting on you

List the open GitHub work waiting on you in the lab's organization: pull requests requesting your review (by name or through a team), pull requests assigned to you, and issues assigned to you.
Each section lists the most recently updated work first.
It needs the GitHub CLI, logged in with `gh auth login`.

```console
$ hpds inbox
StanfordHPDS: waiting on @alice-example

Review requests (2)
  lorem-ipsum#51 Consectetur adipiscing elit
    by @carol-example · updated today · approved
  dolor-sit#7 Sed do eiusmod tempor
    by @bob-example · updated 19 days ago · draft · via team ipsum-team

Assigned PRs (0)
  none

Assigned issues (1)
  lorem-ipsum#60 Magna aliqua ut enim
    updated 1 day ago
```

In a terminal, each `repo#number` is a link to its pull request or issue.
With color off (`--no-color`, `NO_COLOR`, or output piped to another program), the URL follows on a line of its own.
Pass `--org <ORG>` to search another organization, `--all` to search everything on GitHub you can see, `--format markdown` for a linked report, or `--format json` for scripts:

```console
$ hpds inbox --all
$ hpds inbox --format json
```

When GitHub returns only part of the results, for example because an organization requires single sign-on for your token, `hpds inbox` lists what came back and warns on stderr.
The markdown report then ends with a note, and the JSON document lists GitHub's messages in its `warnings` array, which is empty when the results are complete.
A name given to `--org` that matches no organization or user on GitHub is an error, not an empty list.

### GCP instances

Save short nicknames for the lab's Google Cloud VM instances.
The `hpds gcp` commands need the Google Cloud CLI ([install it](https://cloud.google.com/sdk/docs/install)); when gcloud is not logged in, or its login has expired, they offer to run `gcloud auth login` for you, and outside an interactive terminal they stop with an error that says to run it.
The lab's Nero projects accept requests only from the Stanford network: when gcloud's request is refused by the organization's policy, hpds says so and suggests connecting to the Stanford Full Traffic VPN (or running hpds from a Nero VM) before retrying.

`hpds gcp setup` creates a new instance and sets it up for lab work.
It asks for the project (from a list you can filter by typing), the instance name, the zone, the machine type (from a short list of sizes, or any other type you name), the disk size, and a nickname, offering the lab's defaults: Ubuntu 24.04 LTS on an n1-standard-8 (8 vCPUs, 30 GB of memory) with a 200 GB disk in us-west1-c, saved under the instance name.
Each question is explained in a sentence above it, and the suggested answer is already filled in: press Enter to keep it, or edit it in place.
An answer that does not fit is refused with a warning and a hint, such as the full instance naming rules or how to list a zone's machine types, and the question is asked again with your answer ready to fix.
It then shows a short summary of the new instance and asks before creating it, since the instance is billed until you stop or delete it.
Once the instance exists, hpds saves it, waits until it accepts ssh connections, and runs the lab's setup script on it.
The run is shown as four numbered phases (create instance, wait for ssh, install software, reboot), each on one line that starts with a spinner while the phase runs and a ✓ or ✗ once it ends, followed by a short detail such as how many steps have finished.
The setup script's own steps appear indented under the phases as they finish, and the run ends with a short block that says where RStudio Server and code-server open, how to connect, and how to stop the instance:

```text
Where the VM runs; us-west1-c (Oregon) is closest to Stanford.
? Zone: us-west1-c
...
If setup is interrupted, save it with `hpds gcp add --project example-lab-analysis --instance gamma-box --name gamma`.

✓ 1/4 create instance   gamma-box, saved as gamma
✓ 2/4 wait for ssh
  3/4 install software
    ✓ install hpds
    ✓ system updates (apt upgrade)
    ...
✓ 3/4 install software  16 of 16 steps
✓ 4/4 reboot            back up

✓ `gamma` is ready
    RStudio      http://localhost:8787
    code-server  http://localhost:8080
    connect      hpds gcp ssh gamma
    stop         hpds gcp stop gamma
    setup log    ~/hpds-setup.log on the instance
```

Run it with questions, or answer them with flags:

```console
$ hpds gcp setup
$ hpds gcp setup --project example-lab-analysis --instance gamma-box --name gamma --yes
$ hpds gcp setup --project example-lab-analysis --instance gamma-box --plan
```

Each question has a flag: `--project`, `--instance`, `--zone`, `--machine-type`, `--disk-size`, and `--name`.
`--yes` uses the defaults for anything not given and creates the instance without asking, and `--plan` prints the summary and the full `gcloud compute instances create` command without creating anything; `--verbose` shows that command before running it.
Outside an interactive terminal, `--project`, `--instance`, and `--yes` (or `--plan`) are required.
The setup script takes several minutes, and its full log is `~/hpds-setup.log` on the instance.
When the system updates need it, the script reboots the instance at the end; hpds then waits for the instance to come back, reads the end of the log there to say whether every step succeeded, and tells you how to connect once the instance is ready.
gcloud's own output is shown only when something fails, quoted in the error; `--quiet` hides the phases and the steps that succeeded but still shows failures and the instance's next steps.
If the setup does not finish, or one of its steps fails, the instance is still saved and hpds exits with an error: look at the log, then finish the setup with `hpds gcp update`.

`hpds gcp add` saves an instance that already exists.
It asks which project and instance to save, with a list you can filter by typing, then asks for a nickname, offering the instance name:

```console
$ hpds gcp add
$ hpds gcp add --project example-lab-analysis --instance alpha-workbench --zone us-west1-b --name alpha
```

Flags skip the matching questions: with `--project` and `--instance`, hpds looks up the zone itself.
With all three, it lists nothing and does not ask for a nickname: the instance is saved under its own name unless `--name` gives another.
Saving a different instance over a nickname that already exists asks first; pass `--force` to replace it without asking.
Saved instances live in `gcp.toml` in the hpds user config directory, beside `config.toml`.

`hpds gcp remove` forgets a saved nickname; it never touches the VM itself.
In an interactive terminal, leave the nickname out to pick from the saved ones:

```console
$ hpds gcp remove alpha
$ hpds gcp remove
```

`hpds gcp list` shows every saved instance with the status gcloud reports for it:

```console
$ hpds gcp list
NAME   INSTANCE         STATUS      ZONE           PROJECT
alpha  alpha-workbench  RUNNING     us-west1-b     example-lab-analysis
beta   beta-gpu-box     TERMINATED  us-central1-a  example-lab-analysis
$ hpds gcp list --format json
```

`NOT_CREATED` means the saved instance no longer exists in its zone and project; forget it with `hpds gcp remove`.
Before checking any status, `hpds gcp list` checks the gcloud login like the other commands, so an expired login is one error rather than a table of unavailable rows.
`UNAVAILABLE` means gcloud could not say, for example because the request came from outside the Stanford network; the table still lists every saved entry, and the reason follows it with what to do next, said once when every unavailable instance failed for the same reason.

`hpds gcp start` and `hpds gcp stop` start and stop a saved instance, with a spinner while gcloud works; when gcloud fails, hpds quotes its complaint and says what to do.
`hpds gcp start` also resumes a suspended instance, and leaves one that is already running as it is.
`hpds gcp stop --all` stops every saved instance, carries on past any that fail, and exits non-zero if one did:

```console
$ hpds gcp start alpha
$ hpds gcp stop alpha
$ hpds gcp stop --all
```

`hpds gcp ssh` connects to a saved instance and forwards local ports 8787 and 8080 to it, so RStudio Server opens at <http://localhost:8787> and code-server at <http://localhost:8080> while the session lasts.
Pass `--no-ports` to connect without forwarding.
When the instance is stopped, hpds offers to start it first (or to resume a suspended one); outside an interactive terminal it stops with the command to run instead.
hpds exits with ssh's exit code.
As with `remove`, leave the nickname out of `start`, `stop`, or `ssh` in an interactive terminal to pick from the saved instances:

```console
$ hpds gcp ssh alpha
$ hpds gcp ssh alpha --no-ports
$ hpds gcp ssh
```

`hpds gcp update` updates the lab software on a saved instance: it runs the lab's update script there over ssh as its update software phase, showing the script's steps as they finish.
The full log is `~/hpds-setup.log` on the instance.
When the update reboots the instance to finish the system updates, hpds waits for it to come back and reads the log to say whether every step succeeded.
When the update instead leaves a reboot pending, hpds asks whether to reboot now, defaulting to no because a reboot interrupts anything running on the instance; on a yes it reboots the instance and waits for it to come back.
Without a terminal to ask in, it never reboots, and the pending reboot stays among the next steps.
It ends with a short block of aligned rows: how the update's own reboot went (when it made one; a reboot you asked for has its own line above the block), how to connect, and where the log is, followed by any next steps left on the instance.
As with `ssh`, a stopped instance is offered a start first, and the nickname can be left out to pick one:

```console
$ hpds gcp update alpha
$ hpds gcp update
```

## Documentation

- [docs/audit-bot.md](docs/audit-bot.md): how the audit bot files issues and comments on pull requests.

## Development

Requires a stable Rust toolchain (Rust 2024 edition; `rust-toolchain.toml` pins the channel and components).
See [CONTRIBUTING.md](CONTRIBUTING.md) for the developer workflow. CI requires these gates on Linux, macOS, and Windows (the typos check runs on Linux only):

```sh
cargo fmt --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked
typos
```

CI also runs `cargo test --features online-tests` in a separate job that is allowed to fail; those tests exercise the network and real tool downloads and are not required.

Container runtime validation is explicit because it downloads base images and
package runtimes. Build hpds, start Docker, and run:

```sh
cargo build --locked
python3 tests/container-runtime/run.py
```

The harness exits with an error when Docker or its daemon is unavailable. It
builds and runs R, Python, and mixed fixtures, then removes the temporary image
tags it created. Each fixture also checks the installed hpds release. Native
Linux CI exercises Docker with a non-default host UID and validates bind-mount,
environment, source-edit, lock-rebuild, and analysis-target behavior. With
Apptainer installed, pass `--engine all` to validate both generated formats,
as that CI job does. Where unprivileged Apptainer builds are unavailable, add
`--apptainer-build-as-root`; runtime checks still execute as the calling user
with a fresh home directory. Real Visual Studio Code and Positron launches are
validated separately on macOS because they require the desktop applications.

## License

MIT.
See [LICENSE](LICENSE).
