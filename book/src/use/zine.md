# Your magazine

> New here? [Your first issue](../start/first-issue.md) goes through it step by step.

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

- **The cover.** The game you captured most of is the big story. Headlines are the first sentences
  of your opinions. Every other game has one card, so there is room for all of them. The hours, clips
  and opinions come from your history.
- **A page for each game**, with every screenshot and what you think of it. The game is the first
  of the screenshot's [tags](tags.md). Is it the wrong one, or missing? Press `T` in the gallery.

![A page about one game](../images/zine-page.png)

Scroll from page to page, or use the page numbers at the side. The button above them shows the
titles and your older issues.

## Announce a game

Give a game a title of its own, such as "The boss that took 41 tries":

1. Press `G`, and go to any screenshot of that game.
2. Press `H` and type the title. Then type a line that makes people want to read it.

The title is on the cover and above the page of that game. Every issue has its own. Without one, the
name of the game and the start of what you wrote are there.

## Interviews

Did you talk to somebody? Turn that part into an article:

1. Press `C` when it starts and again when it ends. This works while you stream or record.
2. Afterwards, press `V`, go to the clip, and press `W`. The clip's first picture becomes a page you
   can write about.
3. It offers the tag `Interview`. Press `Enter`. Interviews come before every game, so the first
   one is page 2, and the big story on the cover.
4. Press `Enter` and write. **The first line is the title.** `Ctrl+Enter` ships it.

![An interview in the finished magazine](../images/zine-interview.png)

- **A better picture**: in the clip viewer, play to the moment you like, pause, and press
  `Shift+W`.
- **The video**: on your computer, the page plays the clip itself. For your readers, put the clip on
  YouTube or Rumble. Then press `L` on the article and paste the link.

Without the `Interview` tag, the clip goes on the page of its game.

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
| `friend.png` | Somebody beside you, such as a pet or a mascot. `friend-en.png` and `friend-ja.png` are for one language only |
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
