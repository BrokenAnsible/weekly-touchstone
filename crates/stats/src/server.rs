//! Just enough of a web server to show one page on this computer. It can only be read.

use std::error::Error;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use touchstone_log::EventLog;

use crate::page;
use crate::totals::{Filter, History, Period};

/// Always the same if it is free, so that a bookmark keeps working.
const PORT: u16 = 7416;
const LONGEST_REQUEST: u64 = 16 * 1024;
const PATIENCE: Duration = Duration::from_secs(5);

/// Shows the statistics until the program is stopped. `ready` gets the address.
pub fn serve(log: PathBuf, ready: impl FnOnce(&str)) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))
        .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
    let here = listener.local_addr()?;
    ready(&format!("http://{here}"));
    for stream in listener.incoming() {
        let (Ok(stream), log) = (stream, log.clone()) else {
            continue;
        };
        thread::spawn(move || {
            // Whoever asked is gone, so there is nobody to tell.
            let _ = answer(&stream, here, &log);
        });
    }
    Ok(())
}

struct Reply {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

impl Reply {
    fn html(status: &'static str, body: String) -> Self {
        Self {
            status,
            kind: "text/html; charset=utf-8",
            body: body.into_bytes(),
        }
    }
}

fn answer(mut stream: &TcpStream, here: SocketAddr, log: &Path) -> io::Result<()> {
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
        _ if !is_here(&host, here) => Reply::html("403 Forbidden", "Not allowed".into()),
        ["GET", path, _] => page_at(path, is_part, log).unwrap_or_else(|error| {
            let text = maud::html! { "Could not read your history: " (error.to_string()) };
            Reply::html("500 Internal Server Error", text.into_string())
        }),
        _ => Reply::html(
            "405 Method Not Allowed",
            "This page can only be read".into(),
        ),
    };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Content-Security-Policy: default-src 'self'; img-src data:; frame-ancestors 'none'\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n",
        reply.status,
        reply.kind,
        reply.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)
}

fn is_here(host: &str, here: SocketAddr) -> bool {
    let port = here.port();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn page_at(address: &str, is_part: bool, log: &Path) -> Result<Reply, Box<dyn Error>> {
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let asset = |kind, body: &[u8]| {
        Ok(Reply {
            status: "200 OK",
            kind,
            body: body.to_vec(),
        })
    };
    match path {
        "/style.css" => return asset("text/css", include_bytes!("assets/style.css")),
        "/htmx.js" => return asset("text/javascript", include_bytes!("assets/htmx.min.js")),
        _ => {}
    }
    // HTMX only needs the part that changes.
    let show = |content: maud::Html| {
        let page = match is_part {
            true => content,
            false => page::whole(&content),
        };
        Ok(Reply::html("200 OK", page.into_string()))
    };
    if path == "/close" {
        return Ok(Reply::html("200 OK", String::new()));
    }
    if !log.exists() {
        return show(page::nothing_yet());
    }
    let read = || History::read(&EventLog::open(log)?, Timestamp::now(), TimeZone::system());
    if path == "/" {
        let value = |wanted: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs
                .find(|(name, _)| *name == wanted)
                .map(|(_, value)| decode(value))
        };
        let filter = Filter {
            period: Period::from_key(&value("period").unwrap_or_default()),
            tag: value("tag").filter(|tag| !tag.is_empty()),
        };
        return show(page::content(&read()?, &filter, value("streams").is_some()));
    }
    let id = path.strip_prefix("/stream/").and_then(|id| id.parse().ok());
    if let Some(id) = id
        && let Some(stream) = read()?.stream(id)
    {
        return show(page::details(stream));
    }
    Ok(Reply::html("404 Not Found", "There is nothing here".into()))
}

fn decode(text: &str) -> String {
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

    fn ask(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn only_this_computer_can_read_it() {
        let (found, address) = std::sync::mpsc::channel();
        let none = std::env::temp_dir().join("touchstone-no-such-log.db");
        thread::spawn(move || serve(none, |address| found.send(address.to_string()).unwrap()));
        let address = address.recv().unwrap();
        let port: u16 = address.rsplit(':').next().unwrap().parse().unwrap();
        let get = |path: &str, host: &str, more: &str| {
            ask(
                port,
                &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n"),
            )
        };
        let local = format!("localhost:{port}");
        let whole = get("/", &local, "");
        assert!(whole.starts_with("HTTP/1.1 200") && whole.contains("Nothing here yet"));
        assert!(whole.contains("<html"));
        assert!(!get("/", &local, "HX-Request: true\r\n").contains("<html"));
        assert!(get("/", &format!("evil.example:{port}"), "").starts_with("HTTP/1.1 403"));
        let post = ask(port, &format!("POST / HTTP/1.1\r\nHost: {local}\r\n\r\n"));
        assert!(post.starts_with("HTTP/1.1 405"));
        assert!(get("/style.css", &local, "").contains("text/css"));
    }

    #[test]
    fn addresses_are_read_back() {
        assert_eq!(decode("Gem%20Hills+%26%20more"), "Gem Hills & more");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("Pok%C3%A9"), "Poké");
    }
}
