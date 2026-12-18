# How it works

The interface is written in Rust with [ratatui](https://ratatui.rs). A small
Python helper, embedded in the binary, runs as a long-lived child process
and answers through Portage's own API. Masks, keywords and effective USE
flags are therefore exactly what `emerge` would use, with no parsing of its
output and no reimplementation of its rules.

```
src/main.rs        entry point
src/app.rs         state and keys
src/ui.rs          drawing
src/portage.rs     the helper process and its JSON answers
src/helper.py      the Portage side
src/stage.rs       staged changes, emberge's files, the apply script
src/preflight.rs   the preview: emerge --pretend against a staged config root
src/runner.rs      the apply script on a pseudo-terminal, and its progress
src/settings.rs    make.conf variables: reading, rewriting, each switch's state
src/history.rs     build times from emerge.log
src/news.rs        news items
src/security.rs    security advisories (glsa-check)
src/repos.rs       overlays (eselect repository, Gentoo's repositories.xml)
src/keys.rs        every action and its keys: hints, help, palette, rebinding
src/theme.rs       colours by role: dark, light and mono themes
src/config.rs      the config file
src/plain.rs       emberge --plain: text answers
```

---

[← emberge](../README.md)
