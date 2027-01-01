# Pictures and characters

You can put a picture on top of your game, or a character that talks when you do.

## A picture

1. Put a PNG or SVG with a transparent background in `~/Pictures/weekly-touchstone/overlays`.
2. Press `P`.
3. Move it where you want it, and press `Enter`.

| Key | What it does |
|---|---|
| `H` `J` `K` `L` | Move it left, down, up or right |
| `-` / `=` | Smaller or bigger |
| `Shift` with any of these | The same, in small steps |
| `Tab` | Jump to the next corner, edge or the center |
| `F` | Flip it |
| `Enter` / `Esc` | Keep it there, or cancel |

Next time, `P` puts it straight back. `Shift+P` moves it again.

A PNG about twice as tall as you need looks sharpest. A picture shaped like the screen, such as a
1920x1080 frame, covers it exactly as you drew it.

## A character

A character is a folder of short clips, one for each mood. Put it in
`~/Pictures/weekly-touchstone/characters`:

```
characters/
  Robin/
    idle.webm         how it looks when nothing is going on
    talk.webm         the same, while you talk
    smile.webm        another mood
    smile-talk.webm   and talking in that mood
```

Just one picture called `idle.png` is enough to start. Without a clip for talking, the character
bounces along with your voice.

![Robin talks along with the player](../images/character.png)

`P` puts it on, and the numbers `1` to `9` change its mood. It talks while you are **ON AIR**, so
press `O` [first](microphone.md).

## Try it in the dressing room

`Ctrl+1` goes to the dressing room. Only your character is there, and nothing can be recorded, so you
can try things in peace. `P` changes the character, or reads its clips again.

![Robin in the dressing room](../images/dressing-room.png)

## Make your own clips

- WebM (VP9), MOV, APNG, PNG, GIF and WebP can be transparent.
- Make them all the same size.
- Let them loop, and start and end in the same pose.
