//! Puts one text in the place of another one of the same length, while the bytes pass by.

/// How a text can be found in what is there so far.
enum Match {
    /// It ends after this many bytes.
    Full(usize),
    /// It could still become one.
    Partial,
    No,
}

/// RTMP cuts messages into chunks, with one byte in between. So the text may have one byte in
/// it that does not belong there.
fn find_at(bytes: &[u8], text: &[u8]) -> Match {
    let mut at = 0;
    let mut skipped = false;
    for wanted in text {
        match bytes.get(at) {
            None => return Match::Partial,
            Some(byte) if byte == wanted => {}
            Some(_) if !skipped && at > 0 => {
                skipped = true;
                at += 1;
                match bytes.get(at) {
                    None => return Match::Partial,
                    Some(byte) if byte == wanted => {}
                    Some(_) => return Match::No,
                }
            }
            Some(_) => return Match::No,
        }
        at += 1;
    }
    Match::Full(at)
}

pub fn contains(bytes: &[u8], text: &str) -> bool {
    let text = text.as_bytes();
    (0..bytes.len()).any(|at| matches!(find_at(&bytes[at..], text), Match::Full(_)))
}

pub struct Swap {
    from: Vec<u8>,
    to: Vec<u8>,
    held: Vec<u8>,
    is_done: bool,
}

impl Swap {
    pub fn new(from: &str, to: &str) -> Self {
        assert_eq!(from.len(), to.len());
        Self {
            from: from.into(),
            to: to.into(),
            held: Vec::new(),
            is_done: false,
        }
    }

    pub fn is_short(&self, length: usize) -> bool {
        self.from.len() < length
    }

    /// Stops looking.
    pub fn rest(&mut self) {
        self.is_done = true;
    }

    /// Returns what was waiting. Once nothing more comes, it was not the text after all, and
    /// whoever gets it may be waiting for just that.
    pub fn let_go(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    /// Returns what can go on. The rest waits, because it may be the beginning of the text.
    pub fn pass(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.held.extend(bytes);
        if self.is_done {
            return std::mem::take(&mut self.held);
        }
        let mut out = Vec::with_capacity(self.held.len());
        let mut at = 0;
        while at < self.held.len() {
            let rest = &self.held[at..];
            let Some(next) = rest.iter().position(|byte| *byte == self.from[0]) else {
                out.extend(rest);
                at = self.held.len();
                break;
            };
            out.extend(&rest[..next]);
            at += next;
            let rest = &self.held[at..];
            match find_at(rest, &self.from) {
                Match::Partial => break,
                Match::No => {
                    out.push(rest[0]);
                    at += 1;
                }
                Match::Full(length) => {
                    let mut to = self.to.iter();
                    let mut from = self.from.iter().peekable();
                    for byte in &rest[..length] {
                        // The one that does not belong stays where it is.
                        let belongs = from.next_if(|wanted| *wanted == byte).is_some();
                        out.push(match belongs {
                            true => *to.next().expect("both are as long"),
                            false => *byte,
                        });
                    }
                    at += length;
                }
            }
        }
        self.held.drain(..at);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_only_looked_like_the_beginning_can_go_on() {
        let mut swap = Swap::new("abcdef", "KEYKEY");
        assert_eq!(swap.pass(b"..live a"), b"..live ");
        assert_eq!(swap.let_go(), b"a");
        assert_eq!(swap.pass(b"..abcdef"), b"..KEYKEY");
        assert!(swap.let_go().is_empty());
    }

    #[test]
    fn it_is_found_wherever_it_is_cut() {
        let message = b"..publish\x02\x00\x06abcdef\x02live a ab abcde.  ";
        let chunked = b"..publish\x02\x00\x06abc\xc3def\x02live a ab abcde.  ";
        for (message, wanted) in [
            (
                &message[..],
                &b"..publish\x02\x00\x06KEYKEY\x02live a ab abcde.  "[..],
            ),
            (
                &chunked[..],
                &b"..publish\x02\x00\x06KEY\xc3KEY\x02live a ab abcde.  "[..],
            ),
        ] {
            for size in 1..message.len() {
                let mut swap = Swap::new("abcdef", "KEYKEY");
                let mut out = Vec::new();
                for piece in message.chunks(size) {
                    out.extend(swap.pass(piece));
                }
                assert_eq!(out, wanted, "in pieces of {size}");
            }
        }
        assert!(contains(
            b"xxNetStream.Pub\xc5lish.Start",
            "NetStream.Publish.Start"
        ));
        assert!(!contains(b"xxNetStream.Pub", "NetStream.Publish.Start"));
    }
}
