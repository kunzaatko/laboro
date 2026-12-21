//! The terminal review of `item enrich --apply --interactive`: each planned item with its changes
//! and a one-key prompt, and a checkbox list to choose the changes.
//!
//! The key handling is pure ([`answer`], [`Checklist::press`]) and the screens are rendered for a
//! [`Look`] and a width; [`Prompt`] draws them on stdout and reads the keys.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use console::{Key, Style, Term};
use serde_json::Value;

use super::cli::short_value;
use super::output::{Look, Stream, change_style, render_row};
use crate::semantic::progress::{Change, Row};
use crate::text::safe_text;
use crate::zotero::translation::operation::{Decision, EnrichResult, PdfStatus, Selection};

const PROMPT: &str = "apply? [y,n,e,a,q,?] ";
const HELP: &str = "y apply, n skip, e choose fields, a apply all remaining, q stop";
const LIST_HELP: &str = "j/k move, g/G first/last, space toggle, a all, enter apply, esc back";

/// An answer at the item prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Apply,
    Skip,
    Choose,
    All,
    Stop,
    Help,
}

/// The answer a key gives at the item prompt; other keys are ignored.
pub(super) fn answer(key: &Key) -> Option<Answer> {
    match key {
        Key::Char('y' | 'Y') => Some(Answer::Apply),
        Key::Char('n' | 'N') => Some(Answer::Skip),
        Key::Char('e' | 'E') => Some(Answer::Choose),
        Key::Char('a' | 'A') => Some(Answer::All),
        Key::Char('q' | 'Q') => Some(Answer::Stop),
        Key::Char('?') => Some(Answer::Help),
        _ => None,
    }
}

/// A value as a review shows it: creators by name, other values shortened.
fn shown(value: &Value) -> String {
    let creators: Option<Vec<String>> = value.as_array().filter(|items| !items.is_empty()).and_then(|items| {
        items
            .iter()
            .map(|creator| {
                let part = |key: &str| creator.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
                match (part("lastName"), part("firstName")) {
                    (Some(last), Some(first)) => Some(format!("{last}, {first}")),
                    (Some(last), None) => Some(last.to_owned()),
                    _ => part("name").map(str::to_owned),
                }
            })
            .collect()
    });
    match creators {
        Some(names) => short_value(&Value::String(names.join("; "))),
        None => short_value(value),
    }
}

/// One change of an item and what selecting it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Fill(String),
    Overwrite(String),
    Pdf,
}

/// The changes of `result`: fills, conflicts and the PDF to attach, with their text.
fn changes(result: &EnrichResult) -> Vec<(Target, String)> {
    let fills =
        result.filled.iter().map(|(field, value)| (Target::Fill(field.clone()), format!("{field}: {}", shown(value))));
    let conflicts = result.conflicts.iter().map(|conflict| {
        let text = format!("{}: {} → {}", conflict.field, shown(&conflict.current), shown(&conflict.translated));
        (Target::Overwrite(conflict.field.clone()), text)
    });
    let pdf = result.pdf.as_ref().filter(|pdf| pdf.status == PdfStatus::WouldAttach).map(|pdf| {
        let version = pdf
            .version
            .and_then(|version| serde_json::to_value(version).ok())
            .and_then(|version| version.as_str().map(str::to_owned));
        let parts: Vec<String> = version.into_iter().chain(pdf.url.as_deref().map(safe_text)).collect();
        (Target::Pdf, format!("pdf: {}", parts.join(" ")))
    });
    fills.chain(conflicts).chain(pdf).collect()
}

/// `KEY "Title" identifier`, bold.
fn heading(result: &EnrichResult, look: Look) -> String {
    let parts: Vec<String> = [
        result.key.clone(),
        result.title.as_deref().map(|title| format!("\"{}\"", safe_text(title))),
        result.identifier.as_deref().map(safe_text),
    ]
    .into_iter()
    .flatten()
    .collect();
    look.paint(&parts.join(" "), Style::new().bold())
}

/// Fits a line to `width` (one column spare, so that it never wraps).
fn fit(line: &str, width: Option<usize>) -> String {
    match width {
        Some(width) => console::truncate_str(line, width.saturating_sub(1), "…").into_owned(),
        None => line.to_owned(),
    }
}

/// The item as the prompt shows it: its heading, then `+ field: value` per fill,
/// `~ field: current → translated` per conflict and `+ pdf: version url`.
pub(super) fn item_lines(result: &EnrichResult, look: Look, width: Option<usize>) -> Vec<String> {
    let mut lines = vec![fit(&heading(result, look), width)];
    for (target, text) in changes(result) {
        let change = match target {
            Target::Overwrite(_) => Change::Modify,
            Target::Fill(_) | Target::Pdf => Change::Add,
        };
        let row = Row {
            change,
            head: String::new(),
            title: Some(text),
            tail: String::new(),
        };
        lines.push(fit(&format!("  {}", render_row(&row, look, width.map(|width| width.saturating_sub(3)))), width));
    }
    lines
}

/// What the review made of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Everything planned is written (and perhaps chosen overwrites).
    Applied,
    /// Some planned changes are left out.
    Partial,
    /// Nothing is written.
    Declined,
}

impl Outcome {
    pub(super) fn of(result: &EnrichResult, decision: &Decision) -> Self {
        match decision {
            Decision::Apply(selection) if selection.is_empty() => Self::Declined,
            Decision::Apply(selection) => {
                let planned = Selection::planned(result);
                let all = planned.fills.iter().all(|field| selection.fills.contains(field));
                if all && (selection.pdf || !planned.pdf) {
                    Self::Applied
                } else {
                    Self::Partial
                }
            }
            Decision::Skip | Decision::Stop => Self::Declined,
        }
    }
}

/// `+2 applied  ~1 partial  -1 declined  8 left`, the signs coloured.
pub(super) fn tally_line(applied: usize, partial: usize, declined: usize, left: usize, look: Look) -> String {
    let dim = crate::theme::muted();
    let count = |change, sign: &str, count: usize, word: &str| {
        format!(
            "{}{}",
            look.paint(&format!("{sign}{count}"), change_style(change)),
            look.paint(&format!(" {word}"), dim.clone())
        )
    };
    [
        count(Change::Add, "+", applied, "applied"),
        count(Change::Modify, "~", partial, "partial"),
        count(Change::Delete, "-", declined, "declined"),
        look.paint(&format!("{left} left"), dim),
    ]
    .join("  ")
}

/// What a key did in the checkbox list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pressed {
    Stay,
    /// Enter: write the checked lines.
    Confirm,
    /// Esc or `q`: back to the item prompt, nothing chosen.
    Back,
}

/// The checkbox list of an item's changes: fills and the PDF checked, conflicts not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Checklist {
    lines: Vec<(Target, String, bool)>,
    cursor: usize,
}

impl Checklist {
    pub(super) fn new(result: &EnrichResult) -> Self {
        let lines = changes(result)
            .into_iter()
            .map(|(target, text)| {
                let checked = !matches!(target, Target::Overwrite(_));
                (target, text, checked)
            })
            .collect();
        Self {
            lines,
            cursor: 0,
        }
    }

    /// Applies a key.
    pub(super) fn press(&mut self, key: &Key) -> Pressed {
        let last = self.lines.len().saturating_sub(1);
        match key {
            Key::Char('j') | Key::ArrowDown => self.cursor = (self.cursor + 1).min(last),
            Key::Char('k') | Key::ArrowUp => self.cursor = self.cursor.saturating_sub(1),
            Key::Char('g') | Key::Home => self.cursor = 0,
            Key::Char('G') | Key::End => self.cursor = last,
            Key::Char(' ') => {
                if let Some(line) = self.lines.get_mut(self.cursor) {
                    line.2 = !line.2;
                }
            }
            Key::Char('a') => {
                let all = self.lines.iter().all(|line| line.2);
                for line in &mut self.lines {
                    line.2 = !all;
                }
            }
            Key::Enter => return Pressed::Confirm,
            Key::Escape | Key::Char('q') => return Pressed::Back,
            _ => {}
        }
        Pressed::Stay
    }

    /// The checked lines.
    pub(super) fn selection(&self) -> Selection {
        let mut selection = Selection::default();
        for (target, _, _) in self.lines.iter().filter(|line| line.2) {
            match target {
                Target::Fill(field) => selection.fills.push(field.clone()),
                Target::Overwrite(field) => selection.overwrites.push(field.clone()),
                Target::Pdf => selection.pdf = true,
            }
        }
        selection
    }

    /// The heading, a `> [x] field: value` line per change (`>` at the cursor) and the keys.
    pub(super) fn lines(&self, result: &EnrichResult, look: Look, width: Option<usize>) -> Vec<String> {
        let mut lines = vec![fit(&heading(result, look), width)];
        for (at, (_, text, checked)) in self.lines.iter().enumerate() {
            let pointer = if at == self.cursor {
                ">"
            } else {
                " "
            };
            let check = if *checked {
                look.paint("[x]", Style::new().green())
            } else {
                "[ ]".to_owned()
            };
            let line = fit(&format!("{pointer} {check} {text}"), width);
            lines.push(if at == self.cursor {
                look.paint(&line, Style::new().bold())
            } else {
                line
            });
        }
        lines.push(look.paint(&fit(LIST_HELP, width), crate::theme::muted()));
        lines
    }
}

/// The review on the terminal (stdout), one item at a time.
pub(super) struct Prompt {
    term: Term,
    look: Look,
    /// `a` was answered: the remaining items are applied without asking.
    all: AtomicBool,
    /// The `writing…` line is shown.
    writing: AtomicBool,
    /// Items applied, partly applied and declined so far.
    tally: [AtomicUsize; 3],
}

impl Prompt {
    pub(super) fn new() -> Self {
        Self {
            term: Term::stdout(),
            look: Stream::Stdout.look(),
            all: AtomicBool::new(false),
            writing: AtomicBool::new(false),
            tally: Default::default(),
        }
    }

    fn width(&self) -> Option<usize> {
        Some(usize::from(self.term.size().1))
    }

    /// Draws `lines` with the prompt after the last one; returns the rows to clear.
    fn draw(&self, lines: &[String], prompt: &str) -> std::io::Result<usize> {
        for line in lines {
            self.term.write_line(line)?;
        }
        self.term.write_str(prompt)?;
        self.term.flush()?;
        Ok(lines.len())
    }

    /// Clears what [`Prompt::draw`] drew.
    fn clear(&self, rows: usize) -> std::io::Result<()> {
        self.term.clear_line()?;
        self.term.clear_last_lines(rows)
    }

    /// Shows the tally and the item and asks what to do with it; `left` counts the items still to
    /// review, this one included. A `writing…` line stays after an apply until [`Prompt::written`].
    pub(super) fn decide(&self, result: &EnrichResult, left: usize) -> std::io::Result<Decision> {
        let decision = self.ask(result, left)?;
        let outcome = Outcome::of(result, &decision) as usize;
        self.tally[outcome].fetch_add(1, Ordering::Relaxed);
        if matches!(decision, Decision::Apply(_)) {
            self.term.write_str(&self.look.paint("writing…", crate::theme::muted()))?;
            self.term.flush()?;
            self.writing.store(true, Ordering::Relaxed);
        }
        Ok(decision)
    }

    /// Removes the `writing…` line, if shown.
    pub(super) fn written(&self) -> std::io::Result<()> {
        if self.writing.swap(false, Ordering::Relaxed) {
            self.term.clear_line()?;
        }
        Ok(())
    }

    fn ask(&self, result: &EnrichResult, left: usize) -> std::io::Result<Decision> {
        if self.all.load(Ordering::Relaxed) {
            return Ok(Decision::Apply(Selection::planned(result)));
        }
        let [applied, partial, declined] = self.tally.each_ref().map(|count| count.load(Ordering::Relaxed));
        let mut lines = vec![fit(&tally_line(applied, partial, declined, left, self.look), self.width())];
        lines.extend(item_lines(result, self.look, self.width()));
        let mut rows = self.draw(&lines, PROMPT)?;
        loop {
            let decision = match answer(&self.term.read_key()?) {
                None => continue,
                Some(Answer::Help) => {
                    if !lines.last().is_some_and(|line| line.contains(HELP)) {
                        self.clear(rows)?;
                        lines.push(self.look.paint(&fit(HELP, self.width()), crate::theme::muted()));
                        rows = self.draw(&lines, PROMPT)?;
                    }
                    continue;
                }
                Some(Answer::Choose) => {
                    self.clear(rows)?;
                    if let Some(selection) = self.choose(result)? {
                        return Ok(Decision::Apply(selection));
                    }
                    rows = self.draw(&lines, PROMPT)?;
                    continue;
                }
                Some(Answer::Apply) => Decision::Apply(Selection::planned(result)),
                Some(Answer::All) => {
                    self.all.store(true, Ordering::Relaxed);
                    Decision::Apply(Selection::planned(result))
                }
                Some(Answer::Skip) => Decision::Skip,
                Some(Answer::Stop) => Decision::Stop,
            };
            self.clear(rows)?;
            return Ok(decision);
        }
    }

    /// The checkbox list; the checked lines on Enter, `None` on Esc or `q`.
    fn choose(&self, result: &EnrichResult) -> std::io::Result<Option<Selection>> {
        let mut list = Checklist::new(result);
        loop {
            let rows = self.draw(&list.lines(result, self.look, self.width()), "")?;
            let pressed = list.press(&self.term.read_key()?);
            self.clear(rows)?;
            match pressed {
                Pressed::Stay => {}
                Pressed::Confirm => return Ok(Some(list.selection())),
                Pressed::Back => return Ok(None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::translation::merge::FieldConflict;
    use crate::zotero::translation::operation::{EnrichStatus, PdfReport};
    use crate::zotero::translation::pdf::PdfVersion;

    /// A planned item: two fills, a date and a creators conflict, and a PDF.
    fn planned() -> EnrichResult {
        let conflict = |field: &str, current: Value, translated: Value| FieldConflict {
            field: field.into(),
            current,
            translated,
            overwrite: Value::Null,
        };
        let mut result = EnrichResult::new(EnrichStatus::WouldFill);
        result.key = Some("ABCD2345".into());
        result.title = Some("Can History Be Open Source?".into());
        result.identifier = Some("doi:10.2307/4486062".into());
        result.filled.insert("abstractNote".into(), json!("History is written by many."));
        result.filled.insert("pages".into(), json!("117-146"));
        result.conflicts = vec![
            conflict("date", json!("2006"), json!("2023-08-02")),
            conflict(
                "creators",
                json!([{"creatorType": "author", "firstName": "R.", "lastName": "Rosenzweig"}]),
                json!([{"creatorType": "author", "firstName": "Roy", "lastName": "Rosenzweig"},
                       {"creatorType": "author", "name": "Wikipedia"}]),
            ),
        ];
        result.pdf = Some(PdfReport {
            status: PdfStatus::WouldAttach,
            version: Some(PdfVersion::Published),
            url: Some("https://example.org/paper.pdf".into()),
            key: None,
            message: None,
        });
        result
    }

    #[test]
    fn the_prompt_maps_keys_to_answers() {
        let keys = ['y', 'n', 'e', 'a', 'q', '?', 'x'].map(|key| answer(&Key::Char(key)));
        assert_eq!(
            keys,
            [
                Some(Answer::Apply),
                Some(Answer::Skip),
                Some(Answer::Choose),
                Some(Answer::All),
                Some(Answer::Stop),
                Some(Answer::Help),
                None
            ]
        );
        assert_eq!(answer(&Key::Enter), None);
    }

    #[test]
    fn the_list_checks_fills_and_the_pdf_and_overwrites_only_ticked_conflicts() {
        let result = planned();
        let mut list = Checklist::new(&result);
        assert_eq!(
            list.selection(),
            Selection {
                fills: vec!["abstractNote".into(), "pages".into()],
                overwrites: Vec::new(),
                pdf: true,
            }
        );
        // Untick the abstract, move to the date conflict and tick it.
        for key in [Key::Char(' '), Key::Char('j'), Key::ArrowDown, Key::Char(' ')] {
            assert_eq!(list.press(&key), Pressed::Stay);
        }
        assert_eq!(list.press(&Key::Enter), Pressed::Confirm);
        assert_eq!(
            list.selection(),
            Selection {
                fills: vec!["pages".into()],
                overwrites: vec!["date".into()],
                pdf: true,
            }
        );
    }

    #[test]
    fn the_list_moves_within_bounds_toggles_all_and_goes_back() {
        let result = planned();
        let mut list = Checklist::new(&result);
        list.press(&Key::Char('k'));
        assert_eq!(list.cursor, 0, "k stops at the first line");
        list.press(&Key::Char('G'));
        list.press(&Key::Char('j'));
        assert_eq!(list.cursor, 4, "G goes to the last line (the PDF), j stops there");
        list.press(&Key::Char('g'));
        assert_eq!(list.cursor, 0);

        list.press(&Key::Char('a'));
        assert_eq!(list.selection().overwrites, ["date", "creators"], "a checks all when some are unchecked");
        list.press(&Key::Char('a'));
        assert!(list.selection().is_empty(), "a unchecks all when all are checked");

        assert_eq!(list.press(&Key::Escape), Pressed::Back);
        assert_eq!(list.press(&Key::Char('q')), Pressed::Back);
    }

    #[test]
    fn the_tally_counts_full_partial_and_declined_reviews() {
        let result = planned();
        let all = Selection::planned(&result);
        let with_overwrite = Selection {
            overwrites: vec!["date".into()],
            ..all.clone()
        };
        let without_pdf = Selection {
            pdf: false,
            ..all.clone()
        };
        let outcomes = [
            Decision::Apply(all),
            Decision::Apply(with_overwrite),
            Decision::Apply(without_pdf),
            Decision::Apply(Selection::default()),
            Decision::Skip,
            Decision::Stop,
        ]
        .map(|decision| Outcome::of(&result, &decision));
        assert_eq!(
            outcomes,
            [
                Outcome::Applied,
                Outcome::Applied,
                Outcome::Partial,
                Outcome::Declined,
                Outcome::Declined,
                Outcome::Declined
            ]
        );
        assert_eq!(tally_line(2, 1, 1, 8, Look::PLAIN), "+2 applied  ~1 partial  -1 declined  8 left");
    }

    #[test]
    fn an_item_and_its_list_render_plain() {
        let result = planned();
        let mut list = Checklist::new(&result);
        list.press(&Key::Char('j'));
        let screen = [item_lines(&result, Look::PLAIN, None), list.lines(&result, Look::PLAIN, None)].concat();
        insta::assert_snapshot!(screen.join("\n"), @r#"
        ABCD2345 "Can History Be Open Source?" doi:10.2307/4486062
          + abstractNote: History is written by many.
          + pages: 117-146
          ~ date: 2006 → 2023-08-02
          ~ creators: Rosenzweig, R. → Rosenzweig, Roy; Wikipedia
          + pdf: published https://example.org/paper.pdf
        ABCD2345 "Can History Be Open Source?" doi:10.2307/4486062
          [x] abstractNote: History is written by many.
        > [x] pages: 117-146
          [ ] date: 2006 → 2023-08-02
          [ ] creators: Rosenzweig, R. → Rosenzweig, Roy; Wikipedia
          [x] pdf: published https://example.org/paper.pdf
        j/k move, g/G first/last, space toggle, a all, enter apply, esc back
        "#);
    }
}
