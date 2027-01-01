# If something is wrong

Start here. It tests each part by using it, and tells you what to do:

```sh
touchstone doctor
```

## There is no picture

- **The camera is in use.** Only one app can use it at a time. Close OBS, or the browser tab that has
  it open.
- **Permission denied.** Your user may need to be in the `video` group. Run
  `sudo usermod -aG video $USER`, then log out and back in.
- **A device is missing, or it is the wrong one.** Run `touchstone setup` again. It keeps the devices
  you have, and helps you find the rest.
- **The whole picture is blurred.** On a webcam, that is the cap. `Shift+0` takes it off.

## Nobody hears me

Look at the sign. If it says **OFF AIR**, press `O`. If it goes back by itself, your microphone could
not be opened, and the line at the bottom says why.

## My stream is not stable

See [what the line tells you](../use/stream.md#what-the-line-tells-you).

## The stream key cannot be saved or found

Your system needs a password store, such as KDE Wallet or GNOME Keyring, and it has to be turned on
and unlocked.

## Still stuck?

`touchstone report` puts everything about your setup in one block of text. Add it to
[an issue on GitHub](https://github.com/BrokenAnsible/weekly-touchstone/issues), and say what you did
and what happened.
