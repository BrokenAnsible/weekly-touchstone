# Weekly Touchstone

**Play it, capture it, and turn it into your own magazine.** A small studio for people who play
games. Plug in a capture card or webcam, and go from the first key press to a finished issue in one
app.

![The cover of a magazine made with Weekly Touchstone, with made-up games](book/src/images/zine-cover.png)

## From playing to your own magazine

1. **Play.** Record, clip or stream, and take screenshots as you go.
2. **Write.** Say what you think, one screenshot at a time.
3. **Ship.** The cover, the headlines and a page for each game put themselves together, live in
   your browser.
4. **Finish.** One command writes a website that works on any web server.

Turn part of a stream into an **interview** with its video, and put **your own avatar** on the cover.
There is a Japanese edition too, with a look of its own, though your words are not translated yet.
Until you put it online, only you can see it.

**[Make your first issue](https://brokenansible.github.io/weekly-touchstone/start/first-issue.html)**

## A whole studio around it

![A game in the live view, streaming, with a character in the corner](book/src/images/live.png)

- **Record and clip.** Mark the good moments while you play, and they are cut out for you.
- **Fix a clip** when you pressed the key too late.
- **Stream live** to YouTube, Twitch, Kick, Rumble and others.
- **Put a character on screen** that talks when you do.
- **Hide your name** or anything else with a blur.
- **See your statistics**: hours, clips, and how each stream went.
- **Let viewers wait** in a Green Room, with your own video and music.

Your microphone is off and your webcam is covered until you say so.

## Get started

It runs on **Linux**. There is no download yet, so you [build it once](BUILDING.md). Then:

```sh
touchstone setup       # finds your devices and checks everything
touchstone-studio      # opens the window
touchstone zine        # opens your magazine
```

These keys are enough to begin with. The others are always listed under the picture.

| Key | What it does |
|---|---|
| `Ctrl+3` | Go to your first device |
| `R` | Start or stop recording |
| `C` | Start or stop a clip |
| `V` | Look at your clips, and fix them |
| `Shift+S` | Take a screenshot of only the game |
| `G` | Write about your screenshots |
| `O` | Turn your microphone on or off |
| `Shift+L` | Go live. It asks first |

## Read the book

**[The Weekly Touchstone Book](https://brokenansible.github.io/weekly-touchstone/)** explains
everything, one short chapter at a time. Good places to start:

- [Your first recording](https://brokenansible.github.io/weekly-touchstone/start/first-recording.html)
- [Your first issue](https://brokenansible.github.io/weekly-touchstone/start/first-issue.html)
- [Stream live](https://brokenansible.github.io/weekly-touchstone/use/stream.html)
- [Which devices work](https://brokenansible.github.io/weekly-touchstone/devices/which.html)
- [If something is wrong](https://brokenansible.github.io/weekly-touchstone/reference/help.html)

## How finished is it?

It is young, but it works: recording, clips, streaming and the magazine are in use on Linux
(CachyOS, KDE, Wayland). Putting a magazine online from the app and translating it are planned, and
so is Windows. See the [backlog](BACKLOG.md) for more.

## License

Free to use, change and share under the [MIT License](LICENSE). The window is drawn with
[Rune](https://github.com/anomalyco/rune), which is also MIT licensed. FFmpeg is not part of this
project. `setup` downloads it separately from
[BtbN's builds](https://github.com/BtbN/FFmpeg-Builds), which are under the GPL.
