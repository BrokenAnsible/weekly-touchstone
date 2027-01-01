# Building Weekly Touchstone

How to compile it, run the tests, and find your way around the code. To learn how to use
it, see [the book](https://brokenansible.github.io/weekly-touchstone/).

## What you need

[Rust](https://rustup.rs) 1.99 or newer and a few system packages.

Arch, CachyOS and similar:

```sh
sudo pacman -S --needed base-devel clang git curl alsa-lib libxkbcommon wayland
```

Debian, Ubuntu and similar:

```sh
sudo apt install build-essential clang libclang-dev pkg-config git curl xz-utils \
    libasound2-dev libxkbcommon0 libwayland-client0
```

## Build and install

```sh
git clone https://github.com/BrokenAnsible/weekly-touchstone.git
cd weekly-touchstone
cargo install --path apps/cli
cargo install --path apps/studio
```

This puts `touchstone` and `touchstone-studio` in `~/.cargo/bin`. The studio takes several
minutes to build. Run the last two commands again whenever you want to update them.

If your terminal cannot find them, add `~/.cargo/bin` to your `PATH`.

Then carry on with `touchstone setup` in [the book](https://brokenansible.github.io/weekly-touchstone/start/install.html).

To build without installing, use `cargo build --release`. Both programs end up in
`target/release`. They run on their own, but only on systems about as new as yours.

For a version to give to others, use the `dist` profile. The studio is about a third smaller
that way, but every build takes minutes, even after a small change:

```sh
cargo build --profile dist
```

Those programs end up in `target/dist`.

## Working on the code

While you are making changes, this is quicker than installing each time:

```sh
cargo run -p touchstone-studio        # the window
cargo run -p touchstone -- doctor     # any command goes after the --
```

The first build takes a few minutes, and later ones are quick.

Run the tests with:

```sh
cargo test
```

They need FFmpeg, so run `setup` first. They do not need a camera.

## How it is built

Each part is its own library, and the two apps on top are thin.

| Folder | Job |
|---|---|
| `crates/core` | The config file |
| `crates/capture` | Video and sound in, and live listening |
| `crates/record` | Recording and screenshots |
| `crates/play` | Playback for the clip viewer |
| `crates/music` | Background music |
| `crates/overlay` | Pictures on top of the game, such as a character |
| `crates/cover` | Privacy blur. Includes the Anton font, under the SIL Open Font License |
| `crates/edit` | Cutting clips out of recordings |
| `crates/curtain` | The Green Room and its commercials |
| `crates/character` | Characters that talk along |
| `crates/live` | Streaming, and the connection that keeps the key safe |
| `crates/opinion` | What you write about screenshots, and the events for it |
| `crates/localhost` | The small web server behind pages that only this computer can open |
| `crates/zine` | The magazine, made from the event log as a website in a folder |
| `crates/stats` | The page with your statistics, which uses [HTMX](https://htmx.org) |
| `crates/secrets` | The system's password store |
| `crates/media` | Finding, installing and running FFmpeg |
| `crates/log` | The event log and background jobs |
| `crates/library` | Recordings, clips and tags, rebuilt from the log |
| `apps/studio` | The window |
| `apps/cli` | The `touchstone` command |

Everything that happens is added to an event log in SQLite. Nothing in it is ever updated
or deleted, and the database itself refuses to. That is what makes undo, crash recovery
and going back to an original clip simple.

### The book

It is made with [mdBook](https://rust-lang.github.io/mdBook/). Each chapter is a file in `book/src`,
and `SUMMARY.md` lists them. To see it while you write:

```sh
cargo install mdbook
mdbook serve book --open
```

Once a change is on GitHub, the book is put online by itself.

### The window library

The window is drawn with [Rune](https://github.com/anomalyco/rune), which has no stable
release yet. `apps/studio/Cargo.toml` pins one commit that is known to work, because the
newest commit does not always compile. If you change it, build and try the app before
keeping the change.

### Adding a new kind of system

Video capture for Linux is in `crates/capture/src/linux.rs`. Another system gets its own
file beside it, with the same functions. Sound, recording and playback use libraries that
also support Windows, but they have only been tested on Linux.
