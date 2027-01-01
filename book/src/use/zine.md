# Your magazine

Everything you [ship](write.md) becomes a magazine: a website with covers, and a page for each game.
The app makes all of it. Run this in a terminal:

```sh
touchstone zine
```

It opens in your browser. When you are done, press `Ctrl+C` in the terminal.

![A cover made from what was shipped, with made-up games](../images/zine-cover.png)

> **Only your computer can open this page.** Putting it online comes later.

**Leave it open next to the studio.** What you ship appears by itself. Undo shipping it, and it is
gone. Change a word or a tag, and the page follows.

## What is in it

- **The cover.** The game you wrote most about is the big story. Headlines are the first sentences
  of your opinions. The hours, clips and opinions come from your history.
- **A page for each game**, with every screenshot and what you think of it. The game is the first
  of the screenshot's [tags](tags.md). Is it the wrong one, or missing? Press `T` in the gallery.

![A page about one game](../images/zine-page.png)

Scroll from page to page, or use the page numbers at the side. The button above them shows the titles and your older issues.

## Finish an issue

```sh
touchstone zine finish
```

What you ship from now on goes into the next one. You can still fix an opinion in an older issue: it
stays where it is. Too early? `touchstone zine reopen` opens the last one again.

## Put yourself on the cover

`touchstone zine` shows where your `art` folder is. Usually it is
`~/Documents/weekly-touchstone/zine/art/`. Put pictures in there, and they appear:

| Name | What it does |
|---|---|
| `avatar.png` | You, on every cover. Best with a clear background |
| `avatar-3.png` | Only on issue 3 |
| `cover-3-en.png` | A finished cover for issue 3 in English, such as one from a drawing program. Best as wide as a screen, such as 1920x1080 |

SVG, WebP and JPG work too. Without any of these, the cover shows a screenshot of the big story.

![Two finished covers, in English and Japanese](../images/zine-covers.jpg)

## Its name, and more languages

They are under `[zine]` in your [settings](../reference/settings.md):

```toml
[zine]
languages = ["en", "ja"]
name = { en = "Touchstone", ja = "試金石" }
```

The English cover is blue and the Japanese one is red. Your own words are not translated yet, and
the page says so.

## The finished website

```sh
touchstone zine build
```

This writes a copy of your magazine into the `site` folder next to `art`. It works on any web server.
The copy only changes when you run this again, so nothing gets out before you want it to.
