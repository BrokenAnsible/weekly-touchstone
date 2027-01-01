# Settings

Your settings are in `~/.config/weekly-touchstone/config.toml`. `touchstone setup` writes the file
for you, and `touchstone config init` writes it on its own.

Every line is optional. **Restart the app after a change.** If there is a mistake in the file, the app
says which line it is on, and uses the defaults.

An example, with two keys and a folder changed:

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

## Everything you can change

This is the file the app starts with, including all the defaults:

```toml
{{#include ../../../crates/core/src/default.toml}}
```
