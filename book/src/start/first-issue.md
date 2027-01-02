# Your first issue

Weekly Touchstone turns what you play into a magazine of your own. This chapter goes the whole way
once, from playing to a finished issue.

![A cover with made-up games](../images/zine-cover.png)

## 1. Say what you play

Press `T`, type the name of the game, and press `Enter`. That [tag](../use/tags.md) decides which
page things go on.

## 2. Play

Press `Shift+S` when you see something worth talking about. It saves a picture of only the game,
[without blur](../use/write.md#clean-screenshots). If you would rather have exactly what you see,
press `S`.

You can also record, clip or stream at the same time.

## 3. Write

Stop recording or streaming first, and press `G`. Your screenshots are there, one by one.

1. Press `Enter` and write what you think. One sentence is fine.
2. Press `Ctrl+Enter`. That **ships** it, and the next screenshot comes up.

![Writing about a screenshot](../images/gallery.png)

## 4. Look at it

Run this in a terminal:

```sh
touchstone zine
```

Your magazine opens in the browser, with a cover and a page for each game. Leave it open. Whatever
you ship or change appears by itself.

## 5. Make it yours

- **A headline**: press `H` on a screenshot, and [give its game a title](../use/zine.md#announce-a-game).
- **You on the cover**: put a picture called `avatar.png`
  [in your art folder](../use/zine.md#put-yourself-on-the-cover).
- **A talk with somebody**: turn a clip into [an interview](../use/zine.md#interviews).

## 6. Finish it

```sh
touchstone zine build
touchstone zine finish
```

The first one writes the website into a folder, ready for any web server. The second closes this
issue, so that what you ship from now on goes into the next one.

Only you can see your magazine until you put that folder online yourself.
