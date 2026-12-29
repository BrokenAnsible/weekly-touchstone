//! An FFmpeg whose output is read in pieces of equal size.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub struct Decoder<T> {
    child: Child,
    /// Closed once everything has been read.
    pub items: Receiver<T>,
}

impl<T: Send + 'static> Decoder<T> {
    /// Keeps up to `ahead` pieces ready.
    pub fn start(
        mut command: Command,
        piece_bytes: usize,
        ahead: usize,
        convert: fn(Vec<u8>) -> T,
    ) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = child.stdout.take().expect("stdout was piped");
        let (sender, items) = mpsc::sync_channel(ahead);
        thread::spawn(move || {
            loop {
                let mut piece = vec![0; piece_bytes];
                // Ends when FFmpeg does, or when nobody wants more.
                if output.read_exact(&mut piece).is_err() || sender.send(convert(piece)).is_err() {
                    return;
                }
            }
        });
        Ok(Self { child, items })
    }
}

impl<T> Drop for Decoder<T> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Turns raw bytes into samples, for `Decoder`.
pub fn samples(bytes: Vec<u8>) -> Vec<f32> {
    let samples = bytes.as_chunks().0.iter();
    samples.map(|sample| f32::from_le_bytes(*sample)).collect()
}
