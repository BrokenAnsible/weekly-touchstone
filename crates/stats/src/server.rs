//! Which page belongs to which address.

use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use touchstone_localhost::{Reply, Request, decode};
use touchstone_log::EventLog;

use crate::page;
use crate::totals::{Filter, History, Period};

const PORT: u16 = 7416;

/// Shows the statistics until the program is stopped. `ready` gets the address.
pub fn serve(log: PathBuf, ready: impl FnOnce(&str)) -> io::Result<()> {
    touchstone_localhost::serve(PORT, ready, move |request| {
        page_at(request, &log).unwrap_or_else(|error| {
            let text = maud::html! { "Could not read your history: " (error.to_string()) };
            Reply::broken(text.into_string())
        })
    })
}

fn page_at(request: &Request, log: &Path) -> Result<Reply, Box<dyn Error>> {
    let address = request.address;
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let asset = |kind, body: &[u8]| Ok(Reply::file(kind, body.to_vec()));
    match path {
        "/style.css" => return asset("text/css", include_bytes!("assets/style.css")),
        "/htmx.js" => return asset("text/javascript", touchstone_localhost::HTMX),
        _ => {}
    }
    let show = |content: maud::Html| {
        let page = match request.is_part {
            true => content,
            false => page::whole(&content),
        };
        Ok(Reply::page(page.into_string()))
    };
    if path == "/close" {
        return Ok(Reply::page(String::new()));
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
    Ok(Reply::missing())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn htmx_gets_only_the_part_that_changes() {
        let none = std::env::temp_dir().join("touchstone-no-such-log.db");
        let ask = |address, is_part| {
            page_at(
                &Request {
                    address,
                    is_part,
                    range: None,
                },
                &none,
            )
            .unwrap()
        };
        let text = |reply: Reply| String::from_utf8(reply.body().to_vec()).unwrap();
        let whole = text(ask("/", false));
        assert!(whole.contains("<html") && whole.contains("Nothing here yet"));
        let part = text(ask("/", true));
        assert!(!part.contains("<html") && part.contains("Nothing here yet"));
    }
}
