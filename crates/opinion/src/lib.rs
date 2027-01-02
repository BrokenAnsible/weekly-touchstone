//! What you think of a screenshot: the words, and what can happen to them.

mod issues;
mod opinion;
mod shelf;
mod words;

pub use issues::{Finished, Headline, Issues};
pub use opinion::{Command, Opinion, Refused, Stage, tell};
pub use shelf::{Picture, pictures, retag};
pub use words::{Line, Run, Words, is_web_address};
