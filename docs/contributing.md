# Contributing

Contributions are welcome: bug reports, ideas and pull requests.

1. Fork the repository and create a branch.
2. Make your change. Keep the code formatted with `cargo fmt`.
3. Make sure `cargo clippy --all-targets` has no warnings and `cargo test`
   passes. The screens are covered by snapshot tests (`src/snapshots`): when
   a change to a screen is intended, review it with `cargo insta review`.
4. Open a pull request that describes what changes for the user.

When reporting a bug, include your profile (`eselect profile show`), the
output of `emerge --info | head -20`, and what you did and saw.

emberge is a young project: test it on your system with care, and keep a
backup of `/etc/portage` (for example, in git).

---

[← emberge](../README.md)
