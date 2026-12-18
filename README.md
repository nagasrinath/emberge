# emberge

A terminal interface for finding, configuring and installing Gentoo packages.

- Start typing to search all packages in your enabled repositories, by name
  and description ("bittorrent client" finds the clients); installed ones are
  marked ●. The list appears at once from a cache in ~/.cache
- See each package's versions, slots, repositories and why a version is masked
- See whether it comes **prebuilt from the binhost or compiles**, and why:
  which of your USE flags differ from the nearest binary build. `b` sets the
  flags to that build; a `-bin` alternative is suggested when there is one
- Switch USE flags per package, with their descriptions and **where each value
  comes from** (profile, make.conf, a package.use file, forced or masked), and
  what switching it does to the binary status
- Accept testing (`~amd64`) versions of a package
- Grouped flags (`l10n_*`, `python_targets_*`, ...): `o` keeps only the
  highlighted one on, `*` switches the whole group
- Queue packages with `+`; mark installed ones for removal with `-` (the
  preview says which would go and what still needs the others); `U` updates
  the whole system (`emerge -uDN @world`); review everything pending with `c`,
  undo with `u`
- `D` cleans up: previews and runs `emerge --depclean` (what nothing needs)
- `N` reads Gentoo's news items; the status bar shows the unread count, and
  `m` marks them all read (as root, in the pane)
- `S` lists the security advisories (GLSA) that affect the installed packages,
  checked with glsa-check at start and after each apply; the status bar shows
  how many, and `f` fixes them (`glsa-check --fix`, in the pane)
- **Build-time estimates**: the preview shows how long each compile usually
  takes on this machine (from /var/log/emerge.log, counting compiles only, not
  binary installs), and the build pane shows the current package against it.
  Needs the portage group: `sudo usermod -aG portage $USER`, then log in again
- `G` opens the **system settings**: the profile, global USE flags,
  VIDEO_CARDS, INPUT_DEVICES, L10N, some FEATURES, testing keywords for
  everything, and the number of build jobs. Each value shows where it comes
  from (profile, make.conf, forced, masked). Changes that alter what packages
  are built with preview a whole-system update against the staged make.conf
  and profile, so you see what would stop coming from the binhost and compile
  (switching `i915` on: 29 packages, 3 compile, mesa among them)
- Mouse: click to select, click a highlighted flag to switch it, wheel to
  scroll. Narrow terminals get the list above the details
- Apply with `A`: a **preview** shows what emerge would do with the staged
  changes (worked out by `emerge --pretend` as your user, against a private
  copy of the configuration, so nothing changes yet): every package, whether
  it comes prebuilt or compiles, the download size, emerge's warnings
- Enter runs it **inside the interface**: the files are written and emerge runs
  as root on a pseudo-terminal in a pane, with "Emerging 3 of 19" progress;
  sudo's password prompt and any questions appear there. Afterwards it says
  when config files need `dispatch-conf`

## Build and run

```bash
cargo build --release
./target/release/emberge
```

Run it as your user. `sudo` (or `doas`) is used only to write the files and
run emerge. Press `?` for the keys.

## What it changes

For packages, only its own two files, which Portage reads last so they take
precedence:

```
/etc/portage/package.use/zz-emberge
/etc/portage/package.accept_keywords/zz-emberge
```

Both `package.use` and `package.accept_keywords` must be directories (the
default on new installs).

The system settings edit `/etc/portage/make.conf` itself, one variable at a
time: the last assignment of each variable it manages is rewritten in place
(a value back at the profile's removes the line), and every other line is
kept as it is. The previous file is saved as `make.conf.emberge.bak`, and
nothing is written if make.conf changed since emberge read it. A profile
change runs `eselect profile set`.

Two kinds of variable, as Portage treats them: USE, FEATURES and
ACCEPT_KEYWORDS add to the profile's value (`USE="-wayland"` changes one
flag), while VIDEO_CARDS, INPUT_DEVICES and L10N in make.conf replace it, so
switching one card writes the whole list.

## How it works

The Rust program (ratatui) draws the interface. A small Python helper,
`src/helper.py`, is embedded in the binary and run as a long-lived child
process: it uses Portage's own Python API, so masks, keywords and the
effective USE flags are exactly what emerge would use.

```
src/main.rs      entry point
src/app.rs       state and keys
src/ui.rs        drawing
src/portage.rs   the helper process and its JSON answers
src/helper.py    the Portage side
src/stage.rs     staged changes, emberge's files, the apply script
src/preflight.rs the preview: emerge --pretend with the staged changes
src/runner.rs    the apply script on a pseudo-terminal, and its progress
src/settings.rs  make.conf variables: reading, rewriting, each switch's state
src/history.rs   build times from emerge.log
src/news.rs      news items
src/security.rs  security advisories (glsa-check)
```

## Requirements

- Gentoo (or a Portage-based system) with Python 3 and Portage, which every
  Gentoo system has
- A recent stable Rust to build it (developed with 1.99.1)
- sudo or doas to apply changes; app-portage/gentoolkit for the security
  advisories (`glsa-check`)

emberge runs as your user. It reads Portage's state directly and only asks
for root (through sudo or doas, in its own pane, where you see the prompt)
when you apply something, after showing what will happen.

## Contributing

Issues and pull requests are welcome. Before sending a change, run
`cargo clippy --all-targets` (no warnings) and `cargo test`.

## License

MIT: see [LICENSE](LICENSE).
