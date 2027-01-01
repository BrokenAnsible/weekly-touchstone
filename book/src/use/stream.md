# Stream live

You can stream to YouTube, Twitch, Kick, Rumble, or anything else that gives you an address and a
**stream key**. Save as many as you like. You stream to one at a time.

To be in several places at once, use a service such as Restream, which passes your stream on.

## 1. Save your service

Find your stream key on the website of your service, then run this in a terminal:

```sh
touchstone streams add
```

It asks where you want to stream to, and for the key. The key stays invisible while you paste it.

**On Rumble**, create a **static stream key**. The ordinary ones may only work for one stream.

> **Never show your stream key to anyone.** Whoever has it can stream as you. If it gets out, reset
> it on the website and add it again.
>
> Weekly Touchstone keeps it in your system's password store, such as KDE Wallet or GNOME Keyring.
> It is never written to the settings or the log.

## 2. Go live

Press `Shift+L`, choose a service, and press `Enter`. `Esc` backs out.

![Choosing where to stream to](../images/go-live.png)

The sign turns red and says **LIVE** once the service has taken your stream.

![Live, and on air](../images/live.png)

Viewers see and hear what you do, including the Green Room and everything you blur. They only hear
your microphone while you are **ON AIR**.

To end it, press `Shift+L` again and then `Enter`.

> **Trying it for the first time?** On YouTube, set the stream to **Private**. Then nobody else can
> see it.

## What the line tells you

| It says | What it means |
|---|---|
| **LIVE** and a speed | All is well |
| *your connection is too slow* | Your upload cannot keep up. Use a cable, or [send less](#send-more-or-less) |
| *your device paused* | The device sent no picture for a moment. Some do that when the screen is black. The last picture stays until it is back |
| **NOT LIVE** | The connection was lost. It keeps trying to get back |

## See how many people are watching

This works with **Rumble** for now. It needs one more thing from Rumble, next to your stream key:

1. Go to [your Live Stream API page](https://rumble.com/account/livestream-api) and copy the URL.
2. Run this, and paste it:

```sh
touchstone streams viewers
```

It says right away whether it works. From then on the live line shows how many people are watching,
and [your statistics](statistics.md) keep count of viewers, likes and followers. Chat is never saved.

> **That URL is as private as your stream key.** It is kept in the same safe place. If it gets out,
> reset it on that same page and run the command again.

If it says *viewers not known*, Rumble does not answer. Your stream is fine, and it keeps trying.

## Record at the same time

Press `R` as usual. Your recording is much sharper than the stream, and a bad connection does not
harm it.

## Send more or less

Streams are 720p at 60 pictures per second and 4500 kbit/s. That looks good on most connections.
Your upload should be at least 6 Mbit/s.

If you have a good connection, try 1080p. Put this in your [settings](../reference/settings.md):

```toml
[live]
height = 1080
bitrate = 6000
```
