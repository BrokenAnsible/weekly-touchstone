# Older consoles and the Hauppauge HD PVR

The original HD PVR (model 1212) works with the driver that comes with Linux, and is great for
consoles with component cables. The HD PVR 2 does not work.

`touchstone setup` adds it for you. Or write it in your [settings](../reference/settings.md):

```toml
[sources.3]
name = "PS2"
kind = "capture"
video = "Hauppauge HD PVR"
input = "component"     # or "s-video" or "composite"
wide = false            # true for widescreen at 480i or 480p
```

You can add it more than once with different inputs, and switch between them.

**Sound:** component uses the sockets on the back. The other two use those on the front.

## Play on a TV

The box takes a moment to pack its video, so what you see in the window is a little late. Connect its
outputs to a TV, and play there.

## When the screen goes black

The box may pause when the picture is black or a console starts. Recordings and streams keep showing
the last picture until it is back.
