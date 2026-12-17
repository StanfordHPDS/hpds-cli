//! Prompt wrappers around `inquire`.
//!
//! Every interactive flow in hpds must have a flag-driven non-interactive
//! path. These wrappers enforce the output half of that contract:
//! when the process is non-interactive, i.e. the global flag is set (wired
//! to `--yes`/CI detection later) or stdin is not a TTY, prompting fails with
//! an actionable error instead of hanging or panicking.

use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Context;

use super::HintExt;
use super::capture::is_capturing;
use super::progress::suspend_spinner;

static NON_INTERACTIVE: AtomicBool = AtomicBool::new(false);

/// Mark the whole process as non-interactive (wired to `--yes` flags).
/// All prompt wrappers will then refuse to prompt.
pub fn set_non_interactive(non_interactive: bool) {
    NON_INTERACTIVE.store(non_interactive, Ordering::Relaxed);
}

/// Pure decision, factored out of the global flag and TTY probing so it is
/// unit-testable.
fn is_non_interactive(flag: bool, stdin_is_tty: bool) -> bool {
    flag || !stdin_is_tty
}

/// Whether prompting is possible right now: the process has not been
/// marked non-interactive and stdin is a terminal. Callers with an
/// optional prompt (offer something, or just print a suggestion) check
/// this instead of letting the prompt wrapper fail the whole run.
pub fn can_prompt() -> bool {
    !is_capturing()
        && !is_non_interactive(
            NON_INTERACTIVE.load(Ordering::Relaxed),
            std::io::stdin().is_terminal(),
        )
}

/// Fails instead of prompting when the process is non-interactive, or when
/// the calling thread is capturing its output: a prompt drawn there would be
/// invisible, and the work would block on an answer nobody can give.
fn ensure_interactive(prompt: &str) -> anyhow::Result<()> {
    if is_capturing() {
        return Err(capturing_error(prompt));
    }
    if is_non_interactive(
        NON_INTERACTIVE.load(Ordering::Relaxed),
        std::io::stdin().is_terminal(),
    ) {
        Err(interactivity_error(prompt))
    } else {
        Ok(())
    }
}

/// The error every prompt wrapper returns when it cannot prompt.
fn interactivity_error(prompt: &str) -> anyhow::Error {
    Err::<(), _>(anyhow::anyhow!(
        "cannot ask \"{prompt}\": hpds is running non-interactively"
    ))
    .hint("re-run from an interactive terminal, or pass the flag that answers this prompt (see --help)")
    .unwrap_err()
}

/// The error a prompt wrapper returns when called from captured work.
fn capturing_error(prompt: &str) -> anyhow::Error {
    Err::<(), _>(anyhow::anyhow!(
        "cannot ask \"{prompt}\": hpds is running this step in the background"
    ))
    .hint("run this step on its own from an interactive terminal, or pass the flag that answers this prompt (see --help)")
    .unwrap_err()
}

/// Run a prompt `f` with the calling thread's spinner, if any, suspended so
/// the prompt is not drawn over. Every prompt wrapper asks through this.
fn with_prompt<T>(f: impl FnOnce() -> T) -> T {
    suspend_spinner(f)
}

/// Ask for a line of text; `default` is used when the user just hits enter.
pub fn text(prompt: &str, default: &str) -> anyhow::Result<String> {
    ensure_interactive(prompt)?;
    with_prompt(|| inquire::Text::new(prompt).with_default(default).prompt())
        .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Ask `prompt` with `explanation`, when given, printed on its own line
/// above the question, and the answer prefilled with `prefill`, which the
/// user keeps with Enter or edits in place. Without a prefill the answer
/// starts empty. The question shows as `prompt:`.
pub fn text_explained(
    prompt: &str,
    prefill: Option<&str>,
    explanation: Option<&str>,
) -> anyhow::Result<String> {
    ensure_interactive(prompt)?;
    let question = format!("{prompt}:");
    with_prompt(|| {
        if let Some(explanation) = explanation {
            show_explanation(explanation);
        }
        let text = inquire::Text::new(&question);
        match prefill {
            Some(prefill) => text.with_initial_value(prefill).prompt(),
            None => text.prompt(),
        }
    })
    .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Ask a yes/no question. `default` is used as the highlighted answer.
pub fn confirm(prompt: &str, default: bool) -> anyhow::Result<bool> {
    ensure_interactive(prompt)?;
    with_prompt(|| inquire::Confirm::new(prompt).with_default(default).prompt())
        .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Ask a yes/no question that Esc answers with no instead of failing, for
/// an offer that is safe to decline once the work it follows has finished.
/// `default` is used as the highlighted answer.
pub fn confirm_or_decline(prompt: &str, default: bool) -> anyhow::Result<bool> {
    ensure_interactive(prompt)?;
    let answer = with_prompt(|| inquire::Confirm::new(prompt).with_default(default).prompt());
    declined_on_escape(answer).with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// `answer`, with Esc taken as no. Ctrl-C still ends the run.
fn declined_on_escape(
    answer: Result<bool, inquire::InquireError>,
) -> Result<bool, inquire::InquireError> {
    match answer {
        Err(inquire::InquireError::OperationCanceled) => Ok(false),
        other => other,
    }
}

/// Ask the user to pick exactly one of `options`.
pub fn select<T: Display>(prompt: &str, options: Vec<T>) -> anyhow::Result<T> {
    ensure_interactive(prompt)?;
    with_prompt(|| inquire::Select::new(prompt, options).prompt())
        .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Ask the user to pick exactly one of `options`, with `explanation`
/// printed on its own line above the question and inquire's own key hints
/// below the list. The first option starts highlighted. The question shows
/// as `prompt:`.
pub fn select_explained<T: Display>(
    prompt: &str,
    options: Vec<T>,
    explanation: &str,
) -> anyhow::Result<T> {
    ensure_interactive(prompt)?;
    let question = format!("{prompt}:");
    with_prompt(|| {
        show_explanation(explanation);
        inquire::Select::new(&question, options).prompt()
    })
    .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Print `explanation` above a question, on stderr where inquire draws the
/// question itself. Like the question, it is part of the prompt: it is not
/// logged, and `--quiet` does not hide it.
fn show_explanation(explanation: &str) {
    eprintln!(
        "{}",
        render_explanation(explanation, super::stderr_colors())
    );
}

/// The explanation line printed above a question: dim when `use_color`.
fn render_explanation(explanation: &str, use_color: bool) -> String {
    super::paint(EXPLANATION_STYLE, explanation, use_color)
}

/// The style of the explanation printed above a question.
const EXPLANATION_STYLE: anstyle::Style = anstyle::Style::new().dimmed();

/// Ask the user to pick any number of `options`, with the ones at
/// `default_indices` pre-selected: an opt-out checklist over a subset.
pub fn multiselect_with_defaults<T: Display>(
    prompt: &str,
    options: Vec<T>,
    default_indices: &[usize],
) -> anyhow::Result<Vec<T>> {
    ensure_interactive(prompt)?;
    with_prompt(|| {
        inquire::MultiSelect::new(prompt, options)
            .with_default(default_indices)
            .prompt()
    })
    .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

/// Ask the user to pick any number of `options`, with every option
/// pre-selected: an opt-out checklist (deselect what you don't want).
pub fn multiselect_all<T: Display>(prompt: &str, options: Vec<T>) -> anyhow::Result<Vec<T>> {
    ensure_interactive(prompt)?;
    with_prompt(|| {
        inquire::MultiSelect::new(prompt, options)
            .with_all_selected_by_default()
            .prompt()
    })
    .with_context(|| format!("could not read an answer to \"{prompt}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_declines_a_question_that_allows_it() {
        use inquire::InquireError;
        assert!(!declined_on_escape(Err(InquireError::OperationCanceled)).unwrap());
        assert!(declined_on_escape(Ok(true)).unwrap());
        assert!(!declined_on_escape(Ok(false)).unwrap());
        assert!(matches!(
            declined_on_escape(Err(InquireError::OperationInterrupted)),
            Err(InquireError::OperationInterrupted)
        ));
    }
    use crate::ui::render_error;

    #[test]
    fn prompts_suspend_the_active_spinner() {
        let term = indicatif::InMemoryTerm::new(24, 80);
        let target = indicatif::ProgressDrawTarget::term_like(Box::new(term.clone()));
        let _spinner =
            crate::ui::progress::new_spinner("[1/15] system libraries (apt)".into(), target);
        let before = term.contents();
        assert!(
            before.contains("[1/15] system libraries (apt)"),
            "the spinner must be drawn before the prompt, drawn was: {before:?}"
        );
        let during = with_prompt(|| term.contents());
        assert!(
            !during.contains("[1/15] system libraries (apt)"),
            "the spinner must not draw over a prompt, drawn was: {during:?}"
        );
    }

    #[test]
    fn explained_prompts_refuse_while_capturing() {
        let (result, transcript) = crate::ui::capture(|| {
            text_explained("Zone", Some("us-west1-c"), Some("Where the VM runs."))
        });
        let out = render_error(&result.unwrap_err(), false);
        assert!(out.contains("\"Zone\""), "out was: {out}");
        assert!(out.contains("in the background"), "out was: {out}");
        assert!(transcript.is_empty());
        let (result, transcript) = crate::ui::capture(|| {
            select_explained("Machine type", vec!["a", "b"], "How big the VM is.")
        });
        let out = render_error(&result.unwrap_err(), false);
        assert!(out.contains("\"Machine type\""), "out was: {out}");
        assert!(transcript.is_empty());
    }

    #[test]
    fn the_explanation_is_dim_with_color_and_plain_without() {
        let explanation = "Where the VM runs; us-west1-c (Oregon) is closest to Stanford.";
        assert_eq!(render_explanation(explanation, false), explanation);
        assert_eq!(
            render_explanation(explanation, true),
            format!("\x1b[2m{explanation}\x1b[0m")
        );
    }

    #[test]
    fn interactive_when_stdin_is_a_tty_and_flag_unset() {
        assert!(!is_non_interactive(false, true));
    }

    #[test]
    fn non_interactive_when_flag_is_set_even_on_a_tty() {
        assert!(is_non_interactive(true, true));
    }

    #[test]
    fn non_interactive_when_stdin_is_not_a_tty() {
        assert!(is_non_interactive(false, false));
    }

    #[test]
    fn prompting_while_capturing_fails_with_a_clear_error() {
        let (result, transcript) = crate::ui::capture(|| confirm("Install quarto?", true));
        let err = result.unwrap_err();
        let out = render_error(&err, false);
        assert!(out.contains("Install quarto?"), "out was: {out}");
        assert!(out.contains("in the background"), "out was: {out}");
        assert!(out.contains("hint:"), "out was: {out}");
        assert!(transcript.is_empty());
    }

    #[test]
    fn cannot_prompt_while_capturing() {
        let (can, _) = crate::ui::capture(can_prompt);
        assert!(!can);
    }

    #[test]
    fn interactivity_error_names_the_prompt_and_suggests_a_fix() {
        let err = interactivity_error("Initialize a git repository?");
        let out = render_error(&err, false);
        assert!(
            out.contains("Initialize a git repository?"),
            "out was: {out}"
        );
        assert!(out.contains("hint:"), "out was: {out}");
    }
}
