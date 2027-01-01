# Install it

Weekly Touchstone runs on **Linux**. Windows is planned.

There is no download yet, so for now you [build it once](../developers/building.md). That gives
you two programs: `touchstone`, which you use in a terminal, and `touchstone-studio`, which is the
window.

## Get everything ready

Plug in your capture card or webcam, then run:

```sh
touchstone setup
```

It does three things:

1. Downloads FFmpeg, which does the video work. That is about 350 MB once unpacked.
2. Finds your capture devices and webcams, and asks what to call them.
3. Checks that everything works.

Pressing `Enter` at each question is usually right. If a device is missing, it helps you find it by
unplugging it and plugging it back in.

## Open it

```sh
touchstone-studio
```

You should see your game. If you do not, see [If something is wrong](../reference/help.md).

Next: [your first recording](first-recording.md).
