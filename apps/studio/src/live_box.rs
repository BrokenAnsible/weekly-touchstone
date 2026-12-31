//! Asks where to stream to, or whether to end the stream.

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, col, el, row};
use touchstone_live::Service;

use crate::line;
use crate::music_box::visible;

pub struct LiveBox {
    services: Vec<Service>,
    index: usize,
    /// The service that is streamed to now. The question is another one then.
    on: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Nothing,
    Go(Service),
    End,
    Never,
}

impl LiveBox {
    pub fn choose(services: Vec<Service>, last: Option<&str>) -> Self {
        let last = services.iter().position(|s| Some(s.name.as_str()) == last);
        Self {
            index: last.unwrap_or(0),
            services,
            on: None,
        }
    }

    pub fn end(service: String) -> Self {
        Self {
            services: Vec::new(),
            index: 0,
            on: Some(service),
        }
    }

    /// Only Enter does anything that others can see.
    pub fn on_key(&mut self, event: &KeyEvent) -> Answer {
        let is = |chord: &str| Chord::parse(chord).is_ok_and(|chord| chord.matches(event));
        if is("escape") {
            return Answer::Never;
        }
        if is("enter") {
            return match self.on {
                Some(_) => Answer::End,
                None => Answer::Go(self.services[self.index].clone()),
            };
        }
        if is("j") || is("down") {
            self.index = (self.index + 1).min(self.services.len().saturating_sub(1));
        } else if is("k") || is("up") {
            self.index = self.index.saturating_sub(1);
        }
        Answer::Nothing
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let yellow = Color::srgb_u8(255, 205, 60);
        if let Some(service) = &self.on {
            let question =
                format!("End the stream to {service}?    Enter: end it    Esc: stay live");
            return col().w_full().child(line(question, yellow));
        }
        let mut list = col().w_full().gap(2.0).child(line(
            "Go live? Everyone can see and hear you then.    J K: choose    Enter: go live    \
             Esc: not now"
                .into(),
            yellow,
        ));
        for index in visible(self.index, self.services.len()) {
            let mut entry = row()
                .key(format!("service-{index}"))
                .w_full()
                .px(8.0)
                .py(2.0)
                .radius(5.0)
                .child(line(self.services[index].name.clone(), theme.text))
                .child(el().grow(1.0));
            if index == self.index {
                entry = entry.fill(theme.control_off);
            }
            list = list.child(entry);
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_service_is_suggested() {
        let service = |name: &str| Service {
            name: name.into(),
            url: "rtmp://x/live".into(),
        };
        let all = vec![service("A"), service("B")];
        assert_eq!(LiveBox::choose(all.clone(), Some("B")).index, 1);
        assert_eq!(LiveBox::choose(all.clone(), Some("gone")).index, 0);
        assert_eq!(LiveBox::choose(all, None).index, 0);
    }
}
