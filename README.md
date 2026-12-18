<div align="center">

# emberge

**A terminal interface for Gentoo's Portage that shows what will compile before you emerge.**

Search packages, switch USE flags, change system settings, and see a preview
of every change before anything is written.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](https://www.rust-lang.org)
[![Gentoo](https://img.shields.io/badge/Gentoo-Portage-54487a.svg)](https://www.gentoo.org)

</div>

---

Gentoo's binary package host means most packages no longer have to compile,
but only while your USE flags match the ones the binaries were built with.
Switching one flag, picking a testing version or trimming `VIDEO_CARDS` can
quietly make Firefox, mesa or Qt compile, and `emerge` tells you only after
you have asked it.

emberge shows this up front. Each package shows whether it comes prebuilt or
compiles, and why. Each flag shows where its value comes from. Before
anything changes, you see what `emerge` would do, with your staged changes
applied.

<p align="center">
  <img src="docs/demo.gif" alt="emberge: searching for firefox, switching the hwaccel flag (the binary status turns to compiles), matching the binary build with b, queueing it and previewing the install: 3 packages, all prebuilt" width="100%">
</p>

The demo: Firefox comes prebuilt. Switching `hwaccel` on means it would
compile, because no binary build has that flag. `b` sets the flags back to
match the binary, and the preview confirms that all 3 packages are prebuilt.

## Install

From [nagasrinath's overlay](https://github.com/nagasrinath/gentoo-overlay):

```sh
sudo eselect repository add nagasrinath git https://github.com/nagasrinath/gentoo-overlay.git
sudo emaint sync -r nagasrinath
echo "app-portage/emberge ~amd64" | sudo tee /etc/portage/package.accept_keywords/emberge
sudo emerge -av app-portage/emberge
```

or with cargo: `cargo install --git https://github.com/nagasrinath/emberge`.
More in [docs/install.md](docs/install.md).

## Quick start

Run `emberge`, type a package name, press Enter for its USE flags, `+` to
queue it and `A` to preview. Nothing is written until you press `A` again.
`?` lists every key, `:` finds any command.

## Documentation

- [Features](docs/features.md)
- [Keys](docs/usage.md)
- [Configuration](docs/configuration.md)
- [What it changes on your system](docs/system-changes.md)
- [How it works](docs/how-it-works.md)
- [Roadmap](docs/roadmap.md) · [Contributing](docs/contributing.md)

## Related projects

- [carnage](https://github.com/dsafxP/carnage): a Portage browser in Python
  (Textual)
- [portage-tui](https://github.com/Johannesgauss/portage-tui): a Rust TUI
  for USE flags
- [emlop](https://github.com/vincentdephily/emlop): emerge log analysis and
  build-time estimates

## License

[MIT](LICENSE) © 2026 nagasrinath and the emberge contributors
