//! Asks questions in the terminal. Without one, every answer is the default.

use std::io::{self, BufRead, IsTerminal, Write};

pub trait Ask {
    /// Shows `question` and returns what was typed, or nothing for just Enter.
    fn line(&mut self, question: &str) -> String;

    fn text(&mut self, question: &str, default: &str) -> String {
        let answer = self.line(&format!("{question} [{default}] "));
        match answer.is_empty() {
            true => default.into(),
            false => answer,
        }
    }

    fn yes(&mut self, question: &str, default: bool) -> bool {
        let choices = if default { "Y/n" } else { "y/N" };
        match self
            .line(&format!("{question} [{choices}] "))
            .chars()
            .next()
        {
            Some(first) => first.eq_ignore_ascii_case(&'y'),
            None => default,
        }
    }
}

pub struct Terminal {
    interactive: bool,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            interactive: io::stdin().is_terminal(),
        }
    }
}

impl Ask for Terminal {
    fn line(&mut self, question: &str) -> String {
        print!("{question}");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        if self.interactive {
            let _ = io::stdin().lock().read_line(&mut answer);
        } else {
            println!();
        }
        answer.trim().into()
    }
}
