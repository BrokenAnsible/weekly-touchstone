# Which devices work

Anything Linux supports by itself. If the box says **UVC**, or that it works on Windows, Mac and
Linux **without a driver**, it should work here.

Devices that need their maker's own driver do not. Names can be close: the Elgato HD60 S+ is a UVC
device, and the HD60 S is not.

To see what yours offers:

```sh
touchstone devices
```

The app uses the largest picture up to 1920x1080, at its best speed.

## Television sticks

Sticks with composite or S-Video sockets work too, if Linux has a driver for them. Choose the socket
in your [settings](../reference/settings.md):

```toml
[sources.3]
name = "VCR"
kind = "capture"
video = "USB TV"         # part of the device's name
input = "s-video"        # or "composite"
wide = false             # true for widescreen
```

## HDR

It is not supported. Cards that offer it also offer an ordinary picture, which is used.

## For the curious

It reads MJPG, YUYV, UYVY, NV12 and YU12.
