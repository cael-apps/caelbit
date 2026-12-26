# Example game

This is the readme of CaelBit's example table. Whoever makes a table can write one to say how the table is used. CaelBit shows it when you click **Readme** next to the table's name.

## What this table is

A made-up table for a made-up game called `Game.exe`. Its addresses are invented, so it shows no values with a real game. Look at it to see what a table can hold, and use it as a start for your own.

## Using a table like this one

1. Start the game and load a save.
2. In CaelBit, choose the game with **Choose a program**.
3. Open the table. Its groups start folded: click a heading to see what is in it.
4. Turn on the extensions you want. The one that comes with this table, **Example helpers**, has a readme of its own.

## What is in it

- **Gold (plain address)** is in no group. A plain address like this one stops working when the game restarts.
- **World** holds *Difficulty* and *Weather*. Both have names for their values: the table shows *Hard* where the number 2 would be.
- **Player** holds *Silver*, *Income*, *Health* and *Player name*. *Income* has a multiplier: the game keeps 100 times the number it shows, and the table shows the game's number. *Player name* starts from a name the extension gives, so it is empty until **Example helpers** is on.

## Writing a readme

A readme is a Markdown file in the table's folder. The table file says which file it is:

```toml
readme = "example-table.md"
```

CaelBit draws headings, lists, **bold**, *italic*, `code`, quotes and lines across. Everything else stays the text you typed.

> A link is shown with the address it leads to, and CaelBit opens nothing: [an example](https://example.com/).
