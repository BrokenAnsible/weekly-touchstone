# Weekly Touchstone

A minimal video capture studio for people who play games, driven from the keyboard.

Plug in a capture card or webcam, see it live, and press one key to record, clip or
take a screenshot. Mark clips while you play, and they are cut for you when you stop.

![The live view, with tags set and the keys listed below the video](docs/images/live-view.png)

- **Live preview** with a sound meter
- **Clips at any time**, whether or not you are recording
- **Automatic export** of every clip when a recording stops
- **A clip viewer** for pulling a clip's start and end out into the recording around it
- **Background music** that you can change or remove afterwards
- **Your character on screen**, from a PNG or SVG picture
- **Privacy blur** for names and anything else viewers should not see
- **Tags** that follow everything you capture, so you can find it later
- **Hardware encoding** on NVIDIA and AMD graphics, with a fallback that needs neither
- **A full history** of every change, so an edited clip can always be put back

## Status

Weekly Touchstone is young, and it is developed on Linux (CachyOS, KDE, Wayland).

- **Linux** works.
- **Windows** is planned. Video capture has not been written for it yet.
- **Hauppauge HD PVR:** written from its Linux driver, but not tried on a real one yet.
- **HDR:** not supported. Cards that offer it also offer an ordinary picture, which is used.
- **Keys** work while the window is focused. There are no global hotkeys yet.

## Quick start

You need the two programs, `touchstone` and `touchstone-studio`. There is no download yet,
so for now you build them once by following [BUILDING.md](BUILDING.md). After that you do
not need Rust or Cargo to use them.

Get everything ready:

```sh
touchstone setup
```

This downloads a tested copy of FFmpeg (about 350 MB once unpacked), finds your capture
devices and webcams, and checks that everything works. Pressing `Enter` at each question is
usually right. If a device is missing, it helps you find it by unplugging it and plugging
it back in.

![A terminal showing the checks that setup runs, all of them passing](docs/images/doctor.png)

Then open the app:

```sh
touchstone-studio
```

## Using it

### Keys

| Key | What it does |
|---|---|
| `R` | Start or stop recording |
| `C` | Start or stop a clip |
| `S` | Take a screenshot |
| `T` | Set tags |
| `M` | Listen to the sound input, on or off |
| `[` / `]` | Volume of the game or microphone: muted, 10, 25, 50, 75, 100, 150 or 200% |
| `V` | Open the clip viewer |
| `B` | Choose background music, or turn it off |
| `-` / `=` | Music volume: 10, 25, 50, 75 or 100% |
| `N` | Next song |
| `Shift+B` | Music mode: repeat, playlist or random |
| `P` | Put your overlay or character on, or take it off |
| `Shift+P` | Move or resize the overlay |
| `Shift+5` / `6` / `7` / `8` | Blur the top, bottom, right or left edge |
| `Shift+0` | Blur everything, with a message on top |
| `Ctrl+1` / `Ctrl+2` | Go to the dressing room, or the Green Room |
| `Ctrl+3` to `Ctrl+9` | Switch to a device |
| `E` / `Shift+E` | In the Green Room: edit its playlist, or choose its video |
| `1` to `9` | Change your character's mood |
| `O` | Go on the air or off it: your microphone |
| `Shift+L` | Go live, or end the stream. It asks first |
| `Shift+[` / `Shift+]` | Volume of your voice on a capture device |

Use headphones with `M` if your sound input is a microphone, or it may squeal.

### Switch between devices

Your capture devices and webcams start at `Ctrl+3`, in the order they have in your settings.
The keys are shown above the sound meter. Press one to switch to it, and its sound comes along. You cannot switch while recording or
clipping.

A capture device uses its own sound. A webcam uses its own microphone, or your default
sound input if it has none.

### Go on the air

Your microphone is **off until you turn it on**, on every device and every time you start the
studio. The sign above your tags shows it: a white **OFF AIR**, or a red **ON AIR**. `O`
switches between them, also in the middle of a recording. While it is off, the microphone is not
open at all.

You go off the air when you change to another device or go into the Green Room, and stay off
until you press `O` again. The log remembers when you were on the air in each recording.

A webcam starts with a cap on: the whole picture is blurred, with a message on it, so nobody sees
you before you are ready. `Shift+0` takes it off. If you do not want a cap, set
`webcam_cap = false` under `[blur]` in the settings.

### Stream live

You can stream to YouTube, Twitch, Kick, Rumble or anything else that gives you an RTMP address
and a stream key. That includes services such as Restream, which pass one stream on to several
places. Save as many as you like. You stream to **one at a time**.

Save a service in a terminal. It asks for the key, which stays invisible while you paste it:

```sh
touchstone streams add
touchstone streams               # what you have saved
touchstone streams remove Kick
```

**Keys are kept in your system's password store**, such as KDE Wallet or GNOME Keyring. They are
never written to the settings or the log. Anyone with your key can stream as you, so if one gets
out, reset it on the service's website and add it again.

In the studio, `Shift+L` asks where to stream to. `Enter` goes live, and `Shift+L` again asks
whether to end it. The sign turns red and says **LIVE** once the service has taken the stream.
If the connection drops, it says **NOT LIVE** and keeps trying to get back.

Next to it you see how much goes out and, if viewers see the stream stand still, why: **your
connection is too slow**, or **your device paused**, as some do when the picture is black or a
console starts. The last picture stays until the device is back.

Viewers see and hear what you do, including the Green Room and everything you blur, and your
microphone only while you are **ON AIR**. You can record at the same time, and a bad connection
does not harm the recording. As with recording, you cannot switch devices while you are live.

The picture is always sent as 720p at 60 pictures per second and 4500 kbit/s, whichever device
it comes from. That looks good on most connections. For 1080p, set `height = 1080` and
`bitrate = 6000` under `[live]` in the settings. The
music you play is part of the stream, so use music that you may stream.

### Balance the sound

`[` and `]` make the source you are on softer or louder. Each source remembers its own
volume, so set it once for a loud console and once for a quiet one. Over 100% is for sources
that come in too quiet, and loud moments are held down so they do not distort.

What you hear is what gets saved: the volume is part of your recordings and clips, so **it
cannot be undone later**. The sound meter shows the result. `-` and `=` change the music.

### Which devices work

Anything Linux supports by itself. If the box says **UVC**, or that it works on Windows, Mac
and Linux **without a driver**, it should work here. Devices that need their maker's own
driver do not. Names can be close: the Elgato HD60 S+ is a UVC device, and the HD60 S is not.

To see what a device offers, run `touchstone devices`. The app uses the largest picture up to
1920x1080, at its best speed. It reads MJPG, YUYV, UYVY, NV12 and YU12.

Television sticks with composite or S-Video sockets work too, if Linux has a driver for them.
Their picture is put together from its two halves and shown as 4:3. Add `input = "s-video"`
or `input = "composite"` to the source to choose a socket, and `wide = true` for widescreen.

### Use older consoles with a Hauppauge HD PVR

The original HD PVR (model 1212) works with the driver that comes with Linux. The HD PVR 2
does not. Run `touchstone setup` to add it, or put it in your settings yourself:

```toml
[sources.3]
name = "PS2"
kind = "capture"
video = "Hauppauge HD PVR"
input = "component"     # or "s-video" or "composite"
wide = false            # true for widescreen at 480i or 480p
```

You can add it more than once with different inputs, then switch with the number keys.
Component uses the sound sockets on the back, and the other two use those on the front.

The box takes a moment to pack its video, so the live view runs behind. Connect its outputs
to a TV and play there. The picture is always 1920x1080, with black bars beside 4:3 games.

### Tag what you are playing

The app opens with no tags. Press `T`, type them with commas in between, and press
`Enter`. Everything you capture from then on gets them.

![The tag line open under the live video, with a few tags typed in](docs/images/tags.png)

You can change tags while recording. Each clip keeps the ones that were on when it started.

### Play background music

Put songs in `~/Music/weekly-touchstone`, then press `B` and choose one. You hear it over
the game, and it is part of everything you capture while it plays.

- **Repeat** plays the same song again.
- **Playlist** plays the folder in order.
- **Random** keeps picking another song.

In the clip viewer, clips under 15 seconds choose from `~/Music/weekly-touchstone/clips`
instead, so keep short pieces there. If it is empty, you see all your music. You can change
the folder and the length in the settings.

Music is kept on a track of its own, so you can still change it in the clip viewer. If your
source uses a microphone, wear headphones, or it will hear the music too.

**You are responsible for the music you use.** Weekly Touchstone comes with none. Only use
music you have the rights to, because sites such as YouTube detect songs and may block your
video or take its earnings.

### Put a character on screen

Put a PNG or SVG picture with a transparent background in
`~/Pictures/weekly-touchstone/overlays`, then press `P`. The first time, it appears in the
bottom right corner and you can move it to where you want it:

| Key | What it does |
|---|---|
| `H` `J` `K` `L` | Move it left, down, up or right |
| `-` / `=` | Smaller or bigger |
| `Shift` with any of these | The same, in small steps |
| `Tab` | Jump to the next corner, edge or the center |
| `F` | Flip it |
| `Enter` / `Esc` | Keep it there, or cancel |

Each picture remembers its place, so next time `P` puts it straight back. Pictures shaped
like the screen, such as a 1920x1080 frame, cover it exactly as you drew them.

The overlay is part of your recordings, clips and screenshots, and viewers see it move
while you place it. A PNG about twice as tall as you need looks sharpest. An SVG is sharp at
any size.

### Let a character talk for you

A character is a folder of short clips with a transparent background, one for each mood. Put
the folder in `~/Pictures/weekly-touchstone/characters`:

```
characters/
  Robin/
    idle.webm         how it looks when nothing is going on
    talk.webm         the same, while you talk
    smile.webm        another mood
    smile-talk.webm   and talking in that mood
```

Name moods as you like. `1` is always `idle`, and the app shows the number of each. Without
a clip for talking, the character bounces along with your voice instead, so even a single
`idle.png` works. WebM (VP9), MOV, APNG, PNG, GIF and WebP can be transparent. Clips look best
when they are the same size, loop, and start and end in the same pose.

The **dressing room** is on `Ctrl+1`. Only your character is shown there and recording is
off, so you can try things in peace. `P` changes the character, or reads its clips again.

On a game, `P` puts the character on, and you move it like any overlay. It talks while you are on
the air, so press `O` first. Your voice goes on a track of its own, so changing a clip's music never removes it. Wear headphones, or the microphone hears the
game too. If the wrong microphone is used, name the right one under `[voice]` in the settings.

On a webcam, the character uses the webcam's own microphone.

### Let people wait in the Green Room

`Ctrl+2` lowers a curtain in front of your game: a video that loops, with music, while you get
ready or take a break. Going back to your device raises it, and the video fades into the game
while the music fades into the game's sound.

- Put videos in `~/Videos/weekly-touchstone/green-room`. MP4, MKV, WebM and MOV work, and so do
  pictures. `Shift+E` chooses between them.
- Everything in `~/Music/weekly-touchstone/green-room` plays, one after another, and then again.
  New songs join in by themselves. `E` changes the order with `Shift+J` and `Shift+K`, and
  `Space` skips a song without deleting it. Without any songs, you hear the video.
- If your video opens with something people should hear, let the songs start later: `.` and `,`
  move their start by a second. Until then the video's own sound plays. This is remembered for
  each video.
- Or a video can have an intro that plays once, with its own sound, before the video starts to
  loop. Give it the same name with `-intro` at the end: `show-intro.mp4` for `show.mp4`. Your
  songs start when it fades into the video. If you press `R` in the Green Room, the intro starts
  again so that your recording has all of it. After a break in the middle of a recording it is
  skipped.
- Short videos can come in between, such as a commercial for something you made. Put them in
  `~/Videos/weekly-touchstone/commercials`, press `A` in the Green Room and add them with
  `Space`. One is shown every 2 minutes, from the one you added first to the newest, and then
  again. `,` and `.` in that list change how often. Your video waits under it. If a commercial
  has sound, your songs make way for it. Recordings have the commercials too.
- The music you play during games waits, and carries on when the curtain goes up.
- Your microphone is off in there, and stays off when you leave. Your character stays on screen if you put it on.

The device keeps running behind the curtain, so you can start recording in the Green Room and
go straight into the game, or lower the curtain in the middle of a recording. The bar shows
which one is waiting, such as `[Green Room] Switch`. You still cannot change to another device
while recording.

### Blur what viewers should not see

Press `Shift+6` to blur the bottom of the picture, for example to hide your user name.
`Shift+5`, `Shift+7` and `Shift+8` do the same for the top, right and left. Press the same
keys again to clear them. `Shift+0` blurs the whole picture and writes a random message on
it, while the sound carries on. You can change the messages, and how far the edges reach,
in the settings.

What you see is what gets saved. The blur is part of your recordings, clips and
screenshots, so **it cannot be removed later**, and it only hides things from the moment
you press the key.

### Record, and mark clips as you go

Press `R` to record. When something good happens, press `C` at the start and `C` again at
the end, as many times as you like. When you press `R` to stop, every clip is exported.

![Recording, with a clip being marked and both timers running](docs/images/recording.png)

### Clip without recording

Press `C` on its own to start a clip, and again to save it. There is no recording around
it, so its start and end cannot be moved later.

### Fix a clip

Pressed `C` too late? Press `V`. The viewer shows your clip in green, with up to ten more
seconds of the recording on each side.

![The clip viewer, paused, with the start of the clip selected](docs/images/clip-viewer.png)

The end you are moving is yellow, and the picture shows exactly where the cut will be.
Pull it out to bring back what you missed, or in to tighten the clip.

![The clip viewer after moving the end, showing how far it has moved](docs/images/clip-viewer-moved.png)

| Key | What it does |
|---|---|
| `H` / `L` | Move the chosen end earlier or later |
| `Shift+H` / `Shift+L` | The same, by one frame |
| `Tab` | Switch between the start and the end |
| `Space` | Play or pause |
| `J` / `K` | Next or previous clip |
| `B` | Remove the clip's music, or choose some if it has none |
| `-` / `=` | Music volume |
| `U` | Undo |
| `O` | Go back to the clip as you first marked it |
| `Enter` | Save, and go to the next clip |
| `X` | Toss the clip, or bring it back |
| `T` / `Shift+T` | Change the tags of this clip, or of the whole recording |
| `Esc` | Back to the live view |

Saving replaces the clip's file. The recording is never changed, so any earlier version of
a clip can be made again for as long as you keep the recording.

### Find clips by tag

```sh
touchstone clips "Elden Ring, Boss Run"
```

This lists every clip that has all of those tags, and where its file is.

## Where things are saved

| What | Where |
|---|---|
| Recordings and their clips | `~/Videos/weekly-touchstone/<date and time>/` |
| Clips taken on their own | `~/Videos/weekly-touchstone/clips/` |
| What those clips are made from | `~/Videos/weekly-touchstone/clips/masters/` |
| Your music | `~/Music/weekly-touchstone/` |
| Short music for short clips | `~/Music/weekly-touchstone/clips/` |
| Screenshots | `~/Pictures/weekly-touchstone/` |
| Your overlays | `~/Pictures/weekly-touchstone/overlays/` |
| Settings | `~/.config/weekly-touchstone/config.toml` |
| History and FFmpeg | `~/.local/share/weekly-touchstone/` |

## Settings

`setup` writes a config file with every setting explained. You can change the keys,
folders, encoder, music and sources. For example:

```toml
[sources.1]
name = "Switch"
kind = "capture"
video = "USB3.0 HD"      # part of the device's name
audio = ""               # empty means the sound from the same device

[folders]
recordings = "~/Clips"

[keys]
record = "f5"
clip = "ctrl+k"
```

Restart the app after a change. If the file has a mistake in it, the app says which line
it is on and uses the defaults.

## Commands

Run these in a terminal as `touchstone <command>`.

| Command | What it does |
|---|---|
| `setup` | Download FFmpeg, find your devices and run `doctor` |
| `doctor` | Check that everything needed is there and working |
| `devices` | List video devices and sound inputs |
| `report` | Print details about your computer to share when asking for help |
| `config` | Check the config file |
| `config init` | Write a config file |
| `screenshot [SOURCE]` | Save one frame without opening the app |
| `clips [TAGS]` | List clips, or only those with all of these tags |
| `log` | Show the newest events |

## If something is wrong

Run `touchstone doctor` first. It tests each part by using it.

- **The camera is in use.** Only one app can use it at a time, so close OBS or any browser
  tab that has it open.
- **Permission denied on the camera.** Your user may need to be in the `video` group:
  `sudo usermod -aG video $USER`, then log out and back in.
- **A device is missing, or it is the wrong one.** Run `touchstone setup` again. It keeps
  the sources you have, and helps you find the rest.
- **Still stuck?** `touchstone report` puts everything about your setup in one block of text
  to share with whoever is helping you.

## Building it yourself

See [BUILDING.md](BUILDING.md) for how to compile it, run the tests and find your way
around the code.

## License

Weekly Touchstone is free to use, change and share under the [MIT License](LICENSE).

It is built with [Rune](https://github.com/anomalyco/rune), which is also MIT licensed.
FFmpeg is not part of this project. `setup` downloads it separately from
[BtbN's builds](https://github.com/BtbN/FFmpeg-Builds), which are under the GPL.
