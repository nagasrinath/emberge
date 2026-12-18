# Configure emberge

Keys and colours are configurable in `~/.config/emberge/config.toml`.
`emberge --dump-config` prints an example with every action and its keys:

```toml
[ui]
theme = "auto"        # auto (follows the terminal's background), dark, light or mono
mouse = true
marks = "auto"        # ASCII marks on the Linux console
notify = true
screen_reader = false # cursor on the selected row, no ticking clocks

[theme]
accent = "#8ab4f8 bold"
flag_on = "red bold"

[keys.global]
apply = ["A", "ctrl-a"]
undo = ["u", "ctrl-z"]

[keys.flags]
toggle = "x"
```

Mistakes in the file are reported in the status bar, and the rest of the
file still applies.

---

[← emberge](../README.md)
