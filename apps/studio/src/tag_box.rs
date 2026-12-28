//! The line where tags are typed.

use rune::tok::{self, type_};
use rune::{Color, El, TextEdit, Tx, col, el, text_input};
use touchstone_library::parse_tags;

use crate::{Studio, line};

const FIELD: &str = "tag-field";

/// What the tags are for.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Everything captured from now on.
    Live,
    Clip {
        recording: String,
        number: usize,
    },
    /// A whole recording and every clip in it.
    Recording(String),
}

pub struct TagBox {
    edit: TextEdit,
    pub target: Target,
}

impl TagBox {
    pub fn open(target: Target, tags: &[String], tx: &mut Tx) -> Self {
        let mut text = tags.join(", ");
        if !text.is_empty() {
            // Ready to add another.
            text += ", ";
        }
        let end = text.len();
        let mut edit = TextEdit::new(text);
        edit.set_caret(end);
        tx.focus(FIELD, false);
        Self { edit, target }
    }

    pub fn tags(&self) -> Vec<String> {
        parse_tags(&self.edit.text)
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let what = match self.target {
            Target::Live => "Tags for everything you capture from now on",
            Target::Clip { .. } => "Tags for this clip",
            Target::Recording(_) => "Tags for this whole recording and all of its clips",
        };
        let field = text_input(&self.edit, type_::BODY)
            .key(FIELD)
            .label("Tags")
            .single_line()
            .grow(1.0)
            .placeholder("Elden Ring, Boss Run", theme.text_secondary)
            .on_edit(|studio: &mut Studio| {
                &mut studio
                    .tag_box
                    .as_mut()
                    .expect("the field only shows while the box is open")
                    .edit
            })
            .on_submit(|studio: &mut Studio, tx| studio.close_tag_box(true, tx))
            .on_escape(|studio: &mut Studio, tx| studio.close_tag_box(false, tx));
        col()
            .w_full()
            .gap(4.0)
            .child(line(
                format!("{what}. Put commas between them.    Enter: set    Esc: cancel"),
                Color::srgb_u8(255, 205, 60),
            ))
            .child(
                el().w_full()
                    .padding(8.0)
                    .radius(6.0)
                    .fill(theme.card)
                    .child(field),
            )
    }
}

/// Such as `Elden Ring   Boss Run`.
pub fn describe(tags: &[String]) -> String {
    match tags.is_empty() {
        true => "no tags".into(),
        false => tags.join("   "),
    }
}
