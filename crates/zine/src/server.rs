//! The live magazine: always what the log says now. Nothing is written for it.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::{fs, io};

use maud::html;
use touchstone_core::Zine;
use touchstone_localhost::{HTMX, Reply, Request, decode};

use crate::page;
use crate::site::{FIXED, Magazine};

const PORT: u16 = 7417;

/// Shows the magazine until the program is stopped. What you ship appears by itself. `ready` gets
/// the address.
pub fn serve(
    zine: Zine,
    folder: PathBuf,
    log: PathBuf,
    ready: impl FnOnce(&str),
) -> io::Result<()> {
    touchstone_localhost::serve(PORT, ready, move |request| {
        answer(&zine, &folder, &log, request).unwrap_or_else(|error| {
            let text = html! { "Could not make your magazine: " (error.to_string()) };
            Reply::broken(text.into_string())
        })
    })
}

fn answer(
    zine: &Zine,
    folder: &Path,
    log: &Path,
    request: &Request,
) -> Result<Reply, Box<dyn Error>> {
    let (path, query) = request
        .address
        .split_once('?')
        .unwrap_or((request.address, ""));
    let path = decode(path.trim_start_matches('/'));
    if path == "htmx.js" {
        return Ok(Reply::file("text/javascript", HTMX.to_vec()));
    }
    if let Some((_, body)) = FIXED.iter().find(|(name, _)| *name == path) {
        return Ok(Reply::file(kind(&path), body.to_vec()));
    }
    let magazine = Magazine::read(zine, folder, log)?;
    // Only pictures that are part of it, so nothing else on this computer can be read.
    if let Some(file) = magazine.pictures().get(&path) {
        let reply = Reply::file(kind(&path), fs::read(file)?);
        return Ok(match path.starts_with("art/") {
            true => reply,
            false => reply.kept(),
        });
    }
    if let Some(file) = magazine.clip(&path) {
        return Ok(Reply::video("video/mp4", file, request.range)?);
    }
    let address = if path.is_empty() { "index.html" } else { &path };
    let Some(page) = magazine.page(address, true) else {
        return Ok(Reply::missing());
    };
    // The page says what it shows, and only gets an answer if that changed.
    let shown = format!(
        "seen={:016x}",
        page::code(&page.content.clone().into_string())
    );
    if request.is_part && query == shown {
        return Ok(Reply::same());
    }
    let live = format!("/{path}?{shown}");
    let html = match request.is_part {
        true => page::part(Some(&live), &page.content),
        false => page::whole(
            &page.title,
            page.language,
            page.up,
            Some(&live),
            &page.content,
        ),
    };
    Ok(Reply::page(html.into_string()))
}

fn kind(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "text/plain; charset=utf-8",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::tests::{empty, ship, shot};
    use touchstone_log::EventLog;

    #[test]
    fn what_you_ship_appears_by_itself() {
        let here = empty("live");
        let (path, folder) = (here.join("log.db"), here.join("zine"));
        let zine = Zine::default();
        let ask = |address: &str, is_part| {
            let reply = answer(
                &zine,
                &folder,
                &path,
                &Request {
                    address,
                    is_part,
                    range: None,
                },
            )
            .unwrap();
            String::from_utf8_lossy(reply.body()).into_owned()
        };
        let next = |html: &str| {
            let (_, rest) = html.split_once("hx-get=\"").unwrap();
            rest.split('"').next().unwrap().to_string()
        };
        let empty = ask("/", false);
        assert!(empty.contains("<html") && empty.contains("Nothing is shipped yet"));
        assert_eq!(ask(&next(&empty), true), "");

        let log = EventLog::open(&path).unwrap();
        let one = shot(&log, &here, "one.png", &["Gem Hills"], "Nice");
        assert_eq!(ask(&next(&empty), true), "");
        ship(&log, &one);
        let now = ask(&next(&empty), true);
        assert!(now.contains("Gem Hills") && !now.contains("<html"));
        assert_eq!(ask(&next(&now), true), "");
        // Nothing was written for it.
        assert!(!folder.join("site").exists());

        let picture = now.split("pictures/").nth(1).unwrap();
        let picture = format!("/pictures/{}", picture.split('"').next().unwrap());
        assert_eq!(ask(&picture, false), "one.png");
        assert!(ask("/../log.db", false).contains("nothing here"));
    }
}
