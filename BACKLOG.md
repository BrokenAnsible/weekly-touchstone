# Backlog

Ideas for later, in no fixed order. New things should have safe defaults: nothing is recorded,
saved or sent unless someone asks for it.

## Streaming

- **Record while streaming.** A choice in the "Go live?" list, off by default and remembered in the
  log. Ending the stream also stops a recording that it started, but not one started with `R`. If
  the connection drops, the recording goes on.
- **Viewers on Twitch, YouTube and Kick**, like on Rumble. Each needs a sign-in of its own.
- **Chat in the window**, without saving it.
- **Title and game from the tags**, for services that allow it.

## Capturing

- **Hauppauge at 720p**, as a setting. Less work for the computer, a little softer for 1080i games.
- **Hauppauge on black or very still pictures**: small gaps between pictures.
- **Hauppauge sound**: check that it matches the picture.
- Try the Elgato HD60 S and HD60 S+, and an EVGA card.
- Open on the device that was used last.

## Characters

- **Move with your head**, using the webcam only for tracking. All on this computer.
- **Make a character from any video**: a clip that loops and that you can see through.
- **A mouth of its own**: one clip for the body, and five small pictures of a mouth (closed, half,
  open, "e" and "u") that follow your voice. Loudness chooses how far it opens, and how bright the
  sound is chooses its shape. First on a still picture, and then following a moving face. The idea
  is from [MotionPNGTuber](https://github.com/rotejin/MotionPNGTuber) (MIT).
- **Make clips with AI**, through a service or a computer at home. Shows the price and asks first,
  with a limit per month. Keys go to the system's password store.
- How loud a sound has to be before a character talks.

## Magazine

- **Publish it** to Cloudflare or a server of your own.
- **Shorts**: remember where a clip was published, so that a thought about a screenshot finds its
  video. Several in a row make a lesson. Tall clips for YouTube need a way to choose the part of
  the picture.
- Write without a picture.
- **Upload a clip to YouTube or Rumble** when publishing, and fill in its link.
- **A canvas for the magazine** in the window: choose the big story, and change what is now
  in the settings file.
- **Translate with AI**, with a model at home or a paid one. Nothing goes online before someone
  approved it, and a change in one language marks the others as out of date.
- Smaller pictures for the website, so that it loads faster.
- An EPUB may come later.
- A commercial for each new issue in the Green Room.
- An AI editor that asks questions and helps with the words. Opinions and scores stay yours.

## A control board

A board with buttons, knobs and lights, made for this app, that anyone can build.

- **Take commands from outside**, and say what is going on: recording, live, on air, a connection
  that is too slow. A page on a phone could be the first "board".
- **An open description of the messages**, so that any chip and any language works.
- **A command that tests a board**, and shows each button as it is pressed.
- **Example firmware for the Raspberry Pi Pico** in Rust, with a wiring picture, a parts list and a
  case to print. Look at [RMK](https://github.com/rmk-rs/rmk) first.
- **The same board in Blood**, as an experiment. It has been made to run
  [without an operating system](https://tinycomputers.io/posts/blood-on-z80-porting-a-systems-language-to-a-retroshield-emulator.html).
  USB would come from the Pico's own C library.
- Going live takes holding a button, not a tap. Lights show what the app says, not what was pressed.

## Later

- Upload clips and recordings.
- Capture the desktop.
- Windows.
