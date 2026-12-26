# Example helpers

This is the readme of CaelBit's example extension: a script for a made-up game called `Game.exe`. It shows what an extension can add, and what a readme for one can look like.

## Before you use it

- Choose the game with **Choose a program**. The extension looks for the player as soon as it has a game to look in.
- The **Status** line says how that went: *not attached*, *player not found*, or the player's gold and health.

## Gold

- **Give 1,000 gold** adds 1,000 to what you have. **Ctrl+Shift+G** does the same while the game is in front.
- **Set gold to** takes a number: type it and click **Set**.

## Health

1. Pick a number from the list next to **Lock health**: 50, 100, 200, or what your health is now.
2. Turn **Lock health** on. Your health is put back to that number about ten times a second.

Turn the switch off to let your health change again.

## What the table needs it for

The table's entry *Player name* starts from a name this extension gives, `PlayerPtr`. While the extension is off, that entry shows no value.

---

To write a readme for an extension of your own, name the file in the extension's part of the table file:

```toml
[[extension]]
file = "example-extension.rhai"
readme = "example-extension.md"
```
