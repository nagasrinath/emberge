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

```text
┌ Packages (6) ───────────────────────┐┌ Package ────────────────────────────────────────────────────────────┐
│  app-editors/neovim  Vim-fork focuse││app-editors/neovim  0.12.6                                           │
│  app-editors/neovim-qt  Neovim clien││Vim-fork focused on extensibility and agility                        │
│  dev-python/neovim-remote  A tool th││https://neovim.io                                                    │
│  dev-ruby/neovim-ruby-client  Ruby b││License    Apache-2.0 vim                                            │
│  app-editors/neovide  Neovide: No No││Installed  no                                                        │
│  dev-python/pynvim  Python client fo││Binary     none on the binhost: compiles                             │
│                                     │└─────────────────────────────────────────────────────────────────────┘
│                                     │┌ Versions (i installed, > would be installed) ───────────────────────┐
│                                     ││   Version            Slot     Repository       Status               │
│                                     ││   9999               0        gentoo           missing keyword      │
│                                     ││   0.12.7             0        gentoo           ~amd64 keyword       │
│                                     ││ > 0.12.6             0        gentoo           ok                   │
│                                     │└─────────────────────────────────────────────────────────────────────┘
│                                     │┌ USE flags (4) ──────────────────────────────────────────────────────┐
│                                     ││[x] nvimpager                 ebuild default                         │
│                                     ││[ ] test                      off by default                         │
│                                     │└─────────────────────────────────────────────────────────────────────┘
└─────────────────────────────────────┘
```

Queue a package and press `A` to see the preview:

```text
┌ Apply: preview ───────────────────────────────────────────────────────────────────────────┐
│19 packages: 18 prebuilt · 1 compile                                                       │
│Compiles: app-editors/neovim-0.12.6                                                        │
│Total: 19 packages (18 new, 1 in new slot, 18 binaries), Size of downloads: 15,212 KiB     │
│                                                                                           │
│  prebuilt  new       dev-lang/luajit-2.1.1787165859:2  390 KiB                            │
│  prebuilt  new       dev-libs/libutf8proc-2.12.0  80 KiB                                  │
│  prebuilt  new       dev-libs/tree-sitter-0.26.12  140 KiB                                │
│  compiles  new       app-editors/neovim-0.12.6  USE="nvimpager -test"                     │
│Enter: apply now (as root; sudo may ask for your password in the next screen)   Esc: back  │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```

## Features

### Find

- **Search everything:** search every package in your enabled repositories
  by name or description, as you type. "bittorrent client" finds the
  clients. The list opens instantly from a cache.
- **Versions and masks:** see each package's versions, slots and
  repositories, and why a version is masked (testing keyword, missing
  keyword, package.mask).

### Configure

- **Binary-aware USE flags:** see whether a package comes **prebuilt from
  the binhost or compiles**, and which of your flags differ from the nearest
  binary build (marked ⚙). `b` sets your flags to match that build, and a
  `-bin` alternative is suggested when there is one.
- **Where each value comes from:** the profile, `make.conf`, a
  `package.use` file, or forced or masked by the profile, plus what
  switching the flag does to the binary status.
- **Grouped flags:** for groups such as `l10n_*` and `python_targets_*`,
  `o` keeps only the highlighted flag on and `*` switches the whole group.
- **Testing versions:** accept `~amd64` for a single package with `t`.
- **System settings (`G`):** the profile, global USE flags, `VIDEO_CARDS`,
  `INPUT_DEVICES`, `L10N`, `FEATURES`, testing keywords for everything, and
  the number of build jobs. A system-wide change previews a full update, so
  you see what would stop coming from the binhost. For example, switching
  `i915` on means 29 packages, 3 of them compiled, mesa among them.

### Apply safely

- **Stage, then review:** queue installs with `+`, mark removals with `-`,
  list every pending change with `c` and undo with `u`. Nothing is written
  until you apply.
- **Preview:** `A` runs `emerge --pretend` as your user against a private
  copy of your configuration with the changes staged. It shows every
  package, whether it comes prebuilt or compiles, the download size and
  emerge's warnings.
- **Build-time estimates:** each compile shows how long it usually takes on
  your machine, from `/var/log/emerge.log`. Only real compiles are counted,
  not binary installs.
- **Runs in the interface:** emerge runs as root in a pane inside emberge,
  with "Emerging 3 of 19" progress. sudo's password prompt and emerge's
  questions appear right there. Afterwards emberge tells you when config
  files need `dispatch-conf`.

### Maintain

- **`U` updates the system:** runs `emerge -uDN @world` with the same
  preview. It says when the system is already up to date.
- **`D` cleans up:** previews `emerge --depclean` and warns that anything
  you use on its list is missing from your world set.
- **`-` removes a package**, but only if nothing needs it. The preview shows
  what keeps it installed.
- **`N` news:** Gentoo's news items, with the unread count in the status bar.
- **`S` security advisories (GLSA):** the ones that affect your installed
  packages, checked in the background, and fixed with `f`.

Mouse support is included, and narrow terminals get a stacked layout.

## Installation

### Requirements

- Gentoo, or another Portage-based system, with Python 3 and Portage, which
  every Gentoo system has
- Rust (stable) to build it
- `sudo` or `doas` to apply changes
- Optional: `app-portage/gentoolkit` for the security advisories
  (`glsa-check`)
- Optional: membership of the `portage` group for build-time estimates:
  `sudo usermod -aG portage $USER`, then log in again

### From source

```sh
cargo install --git https://github.com/nagasrinath/emberge
```

or

```sh
git clone https://github.com/nagasrinath/emberge
cd emberge
cargo build --release
./target/release/emberge
```

An ebuild for [GURU](https://wiki.gentoo.org/wiki/Project:GURU) is planned.

## Usage

Run `emberge` as your normal user. It reads Portage's state directly and
asks for root, through `sudo` or `doas` in its own pane, only when you apply
something, after the preview. Press `?` at any time for the full list of
keys.

| Key | Action |
|---|---|
| *typing* | Search names and descriptions (all words must match) |
| `Enter` | Open the package's USE flags |
| `Space` | Switch the highlighted flag for this package |
| `b` | Set the flags to the nearest binary build |
| `t` | Accept (or stop accepting) testing versions of the package |
| `+` / `-` | Queue for installation / unqueue, or mark an installed package for removal |
| `c` | List the pending changes (`x` drops one) |
| `u` | Undo |
| `A` | Apply: preview, then run |
| `U` | Update the whole system |
| `D` | Clean up unneeded packages |
| `G` | System settings |
| `N` | News |
| `S` | Security advisories |
| `I` | Show installed packages only |
| `/` | New search |
| `q` | Quit |

## What it changes on your system

emberge is careful about what it touches:

- **Per-package settings** go only into its own two files, which Portage
  reads last, so they take precedence:

  ```
  /etc/portage/package.use/zz-emberge
  /etc/portage/package.accept_keywords/zz-emberge
  ```

  `package.use` and `package.accept_keywords` must be directories, as they
  are by default on new installs.

- **System settings** edit `/etc/portage/make.conf` one variable at a time.
  The last assignment of the variable is rewritten in place, and every other
  line stays as you wrote it. Setting a value back to the profile's removes
  its line. The previous file is kept as `make.conf.emberge.bak`, and nothing
  is written if `make.conf` changed since emberge read it. A profile change
  runs `eselect profile set`.

- **Root steps** run in a visible pane, after the preview. These are writing
  the files, `emerge`, `eselect` and `glsa-check --fix`.

Portage handles the two kinds of `make.conf` variables differently, and
emberge follows it. `USE`, `FEATURES` and `ACCEPT_KEYWORDS` add to the
profile's value: `USE="-wayland"` changes one flag. `VIDEO_CARDS`,
`INPUT_DEVICES` and `L10N` replace the profile's value, so switching one
card writes the whole list.

## How it works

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
```

## Roadmap

- [ ] Ebuild in GURU
- [ ] `package.mask` / `package.unmask` and `package.license` editing
- [ ] Overlay management (`eselect repository`)
- [ ] Per-package environment (`package.env`)
- [ ] Configurable keys and colours

Ideas and requests are welcome in the
[issues](https://github.com/nagasrinath/emberge/issues).

## Contributing

Contributions are welcome: bug reports, ideas and pull requests.

1. Fork the repository and create a branch.
2. Make your change. Keep the code formatted with `cargo fmt`.
3. Make sure `cargo clippy --all-targets` has no warnings and `cargo test`
   passes.
4. Open a pull request that describes what changes for the user.

When reporting a bug, include your profile (`eselect profile show`), the
output of `emerge --info | head -20`, and what you did and saw.

emberge is a young project: test it on your system with care, and keep a
backup of `/etc/portage` (for example, in git).

## Related projects

- [carnage](https://github.com/dsafxP/carnage): a Portage browser in Python
  (Textual)
- [portage-tui](https://github.com/Johannesgauss/portage-tui): a Rust TUI
  for USE flags
- [emlop](https://github.com/vincentdephily/emlop): emerge log analysis and
  build-time estimates

## License

[MIT](LICENSE) © 2026 nagasrinath and the emberge contributors
