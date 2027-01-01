//! Just enough of a web server to show pages on this computer. They can only be read.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

/// For pages that change by themselves.
pub const HTMX: &[u8] = include_bytes!("htmx.min.js");

const LONGEST_REQUEST: u64 = 16 * 1024;
const PATIENCE: Duration = Duration::from_secs(5);

pub struct Request<'a> {
    /// Starts with `/`, and may end with a question mark and more.
    pub address: &'a str,
    /// HTMX asks for it, and only needs the part that changes.
    pub is_part: bool,
}

pub struct Reply {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
    /// Never changes, so the browser may keep it.
    keep: bool,
}

impl Reply {
    pub fn file(kind: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: "200 OK",
            kind,
            body,
            keep: false,
        }
    }

    pub fn page(html: String) -> Self {
        Self::file(HTML, html.into_bytes())
    }

    /// The browser may keep it for a while.
    pub fn kept(self) -> Self {
        Self { keep: true, ..self }
    }

    /// Tells HTMX that nothing changed.
    pub fn same() -> Self {
        Self {
            status: "204 No Content",
            ..Self::page(String::new())
        }
    }

    pub fn missing() -> Self {
        Self {
            status: "404 Not Found",
            ..Self::page("There is nothing here".into())
        }
    }

    /// Takes HTML, so the text has to be escaped already.
    pub fn broken(html: String) -> Self {
        Self {
            status: "500 Internal Server Error",
            ..Self::page(html)
        }
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

const HTML: &str = "text/html; charset=utf-8";

/// Shows pages until the program is stopped. Uses `port` if it is free, so that a bookmark keeps
/// working. `ready` gets the address.
pub fn serve(
    port: u16,
    ready: impl FnOnce(&str),
    answer: impl Fn(&Request) -> Reply + Send + Sync + 'static,
) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
    let here = listener.local_addr()?;
    ready(&format!("http://{here}"));
    let answer = std::sync::Arc::new(answer);
    for stream in listener.incoming() {
        let (Ok(stream), answer) = (stream, answer.clone()) else {
            continue;
        };
        thread::spawn(move || {
            // Whoever asked is gone, so there is nobody to tell.
            let _ = talk(&stream, here, &*answer);
        });
    }
    Ok(())
}

fn talk(
    mut stream: &TcpStream,
    here: SocketAddr,
    answer: &dyn Fn(&Request) -> Reply,
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut lines = BufReader::new(stream.take(LONGEST_REQUEST)).lines();
    let Some(first) = lines.next().transpose()? else {
        return Ok(());
    };
    let (mut host, mut is_part) = (String::new(), false);
    for line in lines {
        let line = line?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "host" => host = value.trim().into(),
            "hx-request" => is_part = true,
            _ => {}
        }
    }
    let reply = match first.split(' ').collect::<Vec<_>>()[..] {
        // Another website could have its own name point here, to read along.
        _ if !is_here(&host, here) => Reply {
            status: "403 Forbidden",
            ..Reply::page("Not allowed".into())
        },
        ["GET", address, _] => answer(&Request { address, is_part }),
        _ => Reply {
            status: "405 Method Not Allowed",
            ..Reply::page("This page can only be read".into())
        },
    };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\n\
         Content-Security-Policy: default-src 'self'; img-src 'self' data:; \
         frame-ancestors 'none'\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n",
        reply.status,
        reply.kind,
        reply.body.len(),
        if reply.keep {
            "private, max-age=86400"
        } else {
            "no-store"
        }
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)
}

fn is_here(host: &str, here: SocketAddr) -> bool {
    let port = here.port();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// Reads what the browser escaped in an address.
pub fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let code = after.get(..2).and_then(|code| {
            let code = std::str::from_utf8(code).ok()?;
            u8::from_str_radix(code, 16).ok()
        });
        match (first, code) {
            (b'%', Some(byte)) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            _ => {
                bytes.push(if *first == b'+' { b' ' } else { *first });
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_can_read_it() {
        let (found, address) = std::sync::mpsc::channel();
        let answer = |request: &Request| match request.address {
            "/" if request.is_part => Reply::page("part".into()),
            "/" => Reply::page("whole".into()),
            _ => Reply::missing(),
        };
        thread::spawn(move || {
            serve(
                0,
                |address| found.send(address.to_string()).unwrap(),
                answer,
            )
        });
        let address = address.recv().unwrap();
        let port: u16 = address.rsplit(':').next().unwrap().parse().unwrap();
        let ask = |request: String| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            reply
        };
        let get = |path: &str, host: &str, more: &str| {
            ask(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n"))
        };
        let local = format!("localhost:{port}");
        let whole = get("/", &local, "");
        assert!(whole.starts_with("HTTP/1.1 200") && whole.ends_with("whole"));
        assert!(get("/", &local, "HX-Request: true\r\n").ends_with("part"));
        assert!(get("/other", &local, "").starts_with("HTTP/1.1 404"));
        let other = get("/", &format!("evil.example:{port}"), "");
        assert!(other.starts_with("HTTP/1.1 403") && !other.contains("whole"));
        let post = ask(format!("POST / HTTP/1.1\r\nHost: {local}\r\n\r\n"));
        assert!(post.starts_with("HTTP/1.1 405"));
    }

    #[test]
    fn addresses_are_read_back() {
        assert_eq!(decode("Gem%20Hills+%26%20more"), "Gem Hills & more");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("Pok%C3%A9"), "Poké");
    }
}
