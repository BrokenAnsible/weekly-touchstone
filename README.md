# Weekly Touchstone

**A small video capture studio for people who play games.** Plug in a capture card or webcam, see it
live, and press one key to record, clip, or go live.

![A game in the live view, streaming, with a character in the corner](book/src/images/live.png)

## What you can do

- **Record and clip.** Mark the good moments while you play, and they are cut out for you.
- **Fix a clip** when you pressed the key too late.
- **Stream live** to YouTube, Twitch, Kick, Rumble and others.
- **Put a character on screen** that talks when you do.
- **Hide your name** or anything else with a blur.
- **Write about your games**, one screenshot at a time.
- **See your statistics**: hours, clips, and how each stream went.
- **Let viewers wait** in a Green Room, with your own video and music.

Your microphone is off and your webcam is covered until you say so.

## Get started

It runs on **Linux**. There is no download yet, so you [build it once](BUILDING.md). Then:

```sh
touchstone setup       # finds your devices and checks everything
touchstone-studio      # opens the window
```

These keys are enough to begin with. The others are always listed under the picture.

| Key | What it does |
|---|---|
| `Ctrl+3` | Go to your first device |
| `R` | Start or stop recording |
| `C` | Start or stop a clip |
| `V` | Look at your clips, and fix them |
| `O` | Turn your microphone on or off |
| `Shift+L` | Go live. It asks first |

## Read the book

**[The Weekly Touchstone Book](https://brokenansible.github.io/weekly-touchstone/)** explains
everything, one short chapter at a time. Good places to start:

- [Your first recording](https://brokenansible.github.io/weekly-touchstone/start/first-recording.html)
- [Stream live](https://brokenansible.github.io/weekly-touchstone/use/stream.html)
- [Which devices work](https://brokenansible.github.io/weekly-touchstone/devices/which.html)
- [If something is wrong](https://brokenansible.github.io/weekly-touchstone/reference/help.html)

## How finished is it?

It is young, but it works: recording, clips and streaming are in use on Linux (CachyOS, KDE,
Wayland). Windows is planned. See the [backlog](BACKLOG.md) for what may come next.

## License

Free to use, change and share under the [MIT License](LICENSE). The window is drawn with
[Rune](https://github.com/anomalyco/rune), which is also MIT licensed. FFmpeg is not part of this
project. `setup` downloads it separately from
[BtbN's builds](https://github.com/BtbN/FFmpeg-Builds), which are under the GPL.
