//! One question under the prompt: choose one, tick several, or type an answer. `ork init` is made of them
//! (v0.9.5 T05), and `ork key set` asks for its key with one.
//!
//! What a key does and what's shown is pure (`Asking`), so tests press keys and look at the picture; only
//! [`on_terminal`] touches a real terminal. Whoever asks goes through [`Asker`], so a test can answer.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::tui::theme::Theme;

/// So many rows at once; a longer list scrolls, and typing searches it.
pub const VISIBLE: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    /// What to know before answering: a line each, at most 74 characters.
    pub help: Vec<String>,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    One(Vec<Row>),
    Many(Vec<Row>),
    Text {
        /// Shown as a star for each character.
        secret: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub note: String,
    /// For [`Kind::Many`].
    pub ticked: bool,
}

impl Row {
    pub fn new(name: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            note: note.into(),
            ticked: false,
        }
    }

    pub fn ticked(mut self, ticked: bool) -> Self {
        self.ticked = ticked;
        self
    }
}

/// By the rows' places in the question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    One(usize),
    Many(Vec<usize>),
    Text(String),
}

/// Whoever answers: a person at a terminal, or a test. `None`: they stopped (Esc).
pub trait Asker: Send + Sync {
    fn ask(&mut self, question: Question) -> anyhow::Result<Option<Answer>>;
}

/// A person at a terminal.
pub struct Person(pub Theme);

impl Asker for Person {
    fn ask(&mut self, question: Question) -> anyhow::Result<Option<Answer>> {
        on_terminal(question, self.0)
    }
}

/// What a key press led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Asking,
    Done(Answer),
    Stopped,
}

/// A question while it's being answered.
#[derive(Debug, Clone)]
pub struct Asking {
    pub question: Question,
    /// The place in [`Asking::shown`].
    pub cursor: usize,
    /// The answer to a text question; the search in a long list.
    pub typed: String,
}

impl Asking {
    pub fn new(question: Question) -> Self {
        Self {
            question,
            cursor: 0,
            typed: String::new(),
        }
    }

    pub fn rows(&self) -> &[Row] {
        match &self.question.kind {
            Kind::One(rows) | Kind::Many(rows) => rows,
            Kind::Text { .. } => &[],
        }
    }

    /// Whether typing searches the list.
    pub fn searches(&self) -> bool {
        matches!(self.question.kind, Kind::One(_)) && self.rows().len() > VISIBLE
    }

    /// The rows that fit what was typed (each word of it, anywhere), by their place in the question.
    pub fn shown(&self) -> Vec<usize> {
        let typed = self.typed.to_lowercase();
        let words: Vec<&str> = typed.split_whitespace().collect();
        let rows = self.rows().iter().enumerate();
        rows.filter(|(_, row)| {
            let text = format!("{} {}", row.name, row.note).to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .map(|(i, _)| i)
        .collect()
    }

    /// The first row on the screen, by its place in [`Asking::shown`]: the cursor's is always there.
    pub fn first(&self) -> usize {
        (self.cursor + 1).saturating_sub(VISIBLE)
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Step {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return match key.code {
                KeyCode::Char('c') => Step::Stopped,
                _ => Step::Asking,
            };
        }
        let last = self.shown().len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => return Step::Stopped,
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(VISIBLE),
            KeyCode::PageDown => self.cursor = (self.cursor + VISIBLE).min(last),
            KeyCode::Enter => return self.answer(),
            KeyCode::Backspace => {
                self.typed.pop();
                self.cursor = 0;
            }
            KeyCode::Char(' ') if matches!(self.question.kind, Kind::Many(_)) => {
                let cursor = self.cursor;
                if let Kind::Many(rows) = &mut self.question.kind
                    && let Some(row) = rows.get_mut(cursor)
                {
                    row.ticked = !row.ticked;
                }
            }
            KeyCode::Char(c) if self.searches() => {
                self.typed.push(c);
                self.cursor = 0;
            }
            KeyCode::Char(c) if matches!(self.question.kind, Kind::Text { .. }) => {
                self.typed.push(c);
            }
            KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
            _ => {}
        }
        Step::Asking
    }

    fn answer(&self) -> Step {
        match &self.question.kind {
            // Nothing fits the search: nothing to choose.
            Kind::One(_) => match self.shown().get(self.cursor) {
                Some(&row) => Step::Done(Answer::One(row)),
                None => Step::Asking,
            },
            Kind::Many(rows) => {
                let ticked = rows.iter().enumerate().filter(|(_, row)| row.ticked);
                Step::Done(Answer::Many(ticked.map(|(i, _)| i).collect()))
            }
            Kind::Text { .. } => Step::Done(Answer::Text(self.typed.trim().to_string())),
        }
    }
}

/// Asks at the terminal, inline: the rest of the screen stays, and the question goes once it's answered.
pub fn on_terminal(question: Question, theme: Theme) -> anyhow::Result<Option<Answer>> {
    let asking = std::cell::RefCell::new(Asking::new(question));
    let height = super::ui::question_height(&asking.borrow());
    super::inline(
        height,
        |frame| super::ui::draw_question(frame, &theme, &asking.borrow(), frame.area()),
        |key| match asking.borrow_mut().on_key(key) {
            Step::Asking => None,
            Step::Done(answer) => Some(Some(answer)),
            Step::Stopped => Some(None),
        },
    )
}
