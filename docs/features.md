# Features

## Find

- **Search everything:** search every package in your enabled repositories
  by name or description, as you type. "bittorrent client" finds the
  clients. The list opens instantly from a cache. `cat:www` limits the
  search to matching categories, `::guru` to an overlay (`::gentoo` to
  packages in no overlay), `desc:word` requires a word in the description,
  and `!bin` leaves out what has "bin"; `s` switches between all,
  installed, world, changed and overlay packages.
- **Versions and masks:** see each package's versions, slots and
  repositories, and why a version is masked (testing keyword, missing
  keyword, package.mask). `e` shows a version's ebuild, and what changed
  from the installed one.
- **Why is it installed (`w`):** the chain from your world file down to the
  package, and every installed package that needs it.

## Configure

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
- **Masks and licenses:** in the versions table (`v`), `m` masks a single
  version, or unmasks one that the repository masks. `M` masks a version and
  everything newer, to hold a package back. `L` accepts the licenses a
  package needs. Masking the installed version shows the downgrade in the
  preview.
- **Build settings (`E`):** per package, through `package.env`: 2 build
  jobs, no link-time optimisation, Clang or GCC, debugging symbols, or
  building on disk instead of a tmpfs.
- **System settings (`G`):** the profile, global USE flags, `VIDEO_CARDS`,
  `INPUT_DEVICES`, `L10N`, `FEATURES`, testing keywords for everything, and
  the number of build jobs. A system-wide change previews a full update, so
  you see what would stop coming from the binhost. For example, switching
  `i915` on means 29 packages, 3 of them compiled, mesa among them.

## Apply safely

- **Stage, then review:** queue installs with `+`, mark removals with `-`,
  list every pending change with `c` and undo with `u`. Nothing is written
  until you apply.
- **Preview:** `A` runs `emerge --pretend` as your user against a private
  copy of your configuration with the changes staged. It shows every
  package, whether it comes prebuilt or compiles, the download size and
  emerge's warnings. When emerge needs a USE, keyword, license or mask
  change to go on, the preview lists it and `a` stages it. Tabs (`Tab`)
  show the overview, the packages grouped as new, upgraded, downgraded,
  rebuilt and removed, the risks (blockers, downgrades, the toolchain and
  other foundation packages, removals, overlay builds, unread news,
  compiles), and the exact `emerge --pretend` line and the script that will
  run as root. `A` opens the preview and `A` again runs it. Packages compiled from
  an overlay are flagged, because Gentoo's developers have not reviewed
  them, and `e` reads each one's ebuild before you run it.
- **Build-time estimates:** each compile shows how long it usually takes on
  your machine. With [emlop](https://github.com/vincentdephily/emlop)
  installed, the preview passes emerge's plan to `emlop predict`; without it,
  emberge reads `/var/log/emerge.log` itself, counting only real compiles,
  not binary installs. Either way, reading the log needs the `portage`
  group.
- **Runs in the interface:** emerge runs as root in a pane inside emberge,
  with "Emerging 3 of 19" progress. sudo's password prompt and emerge's
  questions appear right there. With `--jobs`, every package being built is
  listed with its time so far. `Ctrl-Z` zooms the pane, and `Ctrl-B` hides
  it so you can browse while emerge runs. `Ctrl-X` stops emerge once the
  packages building now are done, and `Ctrl-T` shows each of them with the
  end of its build log, its phase (configuring, compiling, installing…) and
  how long it usually takes. After a stop or a failure, `r` resumes
  (`emerge --resume`) and `s` resumes without the package that failed. When
  it ends, emberge rings the
  terminal bell and sends a desktop notification. Afterwards it tells you
  when config files need `dispatch-conf`.
- **Backups (`B`):** every apply keeps the files it replaces in
  `/var/lib/emberge/backup/<date>/`. `B` lists them and puts one back,
  after showing the exact commands, and keeps the current files first.
- **Undo, redo and a log:** `u` and `Ctrl-R` undo and redo staged changes.
  `!` shows every command run as root, as shell commands, and failures with
  the end of their output. The log is kept in `~/.local/state/emberge/log`.

## Maintain

- **`U` updates the system:** runs `emerge -uDN @world` with the same
  preview. It says when the system is already up to date.
- **`D` cleans up:** previews `emerge --depclean` and warns that anything
  you use on its list is missing from your world set.
- **`-` removes a package**, but only if nothing needs it. The preview shows
  what keeps it installed.
- **`N` news:** Gentoo's news items, with the unread count in the status bar.
  `f` shows only the unread ones, and the preview reminds you of them.
- **`O` overlays:** every overlay in Gentoo's list, with its description,
  whether it is official, and how many of your installed packages come from
  it. Space stages enabling one, which runs `eselect repository enable` and a
  sync before anything else, or disabling one (its files stay). `s` syncs
  all repositories.
- **`S` security advisories (GLSA):** the ones that affect your installed
  packages, checked in the background, and fixed with `f`. The last result
  shows at once, and offline, until the new check is done.

## Find your way

- **Badges:** a package shows when it comes only from an overlay, has a
  live (9999) ebuild, needs a maintainer, or is masked for removal (with
  Gentoo's reason).
- **First start:** a short welcome with the keys that matter and a few
  choices (colours, mouse, symbols, notifications, screen reader, vim or
  emacs movement keys), saved to the config file. It also says how emberge
  gets root here (sudo, doas or running as root). `F1` opens it again. Later starts show a tip of the day.
- **Command palette (`:` or `Ctrl-P`):** every action by name, with its key,
  found by fuzzy matching (nucleo, as in helix).
- **Keys here (`Space` in the list):** a which-key popup of every key that
  works in the list; press one to run it.
- **Help (`?`):** every key, grouped by where it works; type to filter.
- **Hints:** the status bar shows the keys of the focused pane, most
  important first, and always `? help`.
- **Typing:** the search box edits like a shell line: arrows, `Home`/`End`,
  `Ctrl-A`/`E`/`U`/`K`/`W`, `Alt-B`/`F`.
- **Panes by number:** `1` search, `2` packages, `3` USE flags, `4`
  versions. The focused pane has a thick border.
- **Mouse:** click and scroll. `Alt-m` or `F2` hands the mouse back to the
  terminal, to select and copy text. `y` copies the package's name through
  the terminal (OSC 52), over SSH too.

Narrow terminals get a stacked layout.

## Accessibility

- `NO_COLOR` (or `--no-color`) gives a theme without colour: every state is
  also shown with a mark (`●`, `+`, `−`, `[x]`, `⚙`) or text, and focus
  with a thick border.
- Light terminals are detected and get a light theme.
- `screen_reader = true` keeps the terminal cursor on the selected row of
  whichever list is in front (packages, flags, versions, changes, news,
  advisories, settings, overlays) and stops the clocks that redraw the
  screen. While you type, the cursor is where the typing goes.
- `emberge --plain search|info|why|news|security` answers in plain,
  labelled text, for scripts and screen readers.
- emberge draws only when something changes, and each frame in one
  synchronized update. Idle, it sends nothing to the terminal, which also
  helps over SSH.

---

[← emberge](../README.md)
