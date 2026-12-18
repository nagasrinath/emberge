# Keys

Run `emberge` as your normal user. It reads Portage's state directly and
asks for root, through `sudo` or `doas` in its own pane, only when you apply
something, after the preview. Press `?` at any time for the full list of
keys.

| Key | Action |
|---|---|
| *typing* | Search names and descriptions (all words must match) |
| `:` / `Ctrl-P` | Command palette: every action by name |
| `Space` | (in the list) Show the keys that work here |
| `Enter` | Open the package's USE flags |
| `Space` | Switch the highlighted flag for this package |
| `b` | Set the flags to the nearest binary build |
| `t` | Accept (or stop accepting) testing versions of the package |
| `v` | Go to the versions: `m` masks or unmasks one, `M` masks it and newer |
| `L` | Accept the licenses the package needs |
| `e` | (in the versions) The version's ebuild, and its changes |
| `w` | Why the package is installed |
| `E` | Build settings for the package (`package.env`) |
| `+` / `-` | Queue for installation / unqueue, or mark an installed package for removal |
| `c` | List the pending changes (`x` drops one, `e` saves the queue as a set file) |
| `B` | Backups: put back the files an apply replaced |
| `F1` | The welcome screen again |
| `u` / `Ctrl-R` | Undo / redo |
| `A` | Apply: preview; `A` again runs it (`e` there reads overlay ebuilds) |
| `Ctrl-X` / `Ctrl-T` | (while emerge runs) Stop after the packages building now / show each job |
| `r` / `s` | (after emerge stopped) Resume / resume without the failed package |
| `U` | Update the whole system |
| `D` | Clean up unneeded packages |
| `G` | System settings |
| `O` | Overlays |
| `N` | News |
| `S` | Security advisories |
| `I` / `s` | Installed only / cycle all, installed, world, changed, overlays |
| `!` | Log of what ran as root |
| `1`–`4` | Go to the search, packages, USE flags, versions |
| `/` | New search |
| `q` | Quit |

---

[← emberge](../README.md)
