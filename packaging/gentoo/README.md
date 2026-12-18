# Gentoo packaging

`app-portage/emberge` is the ebuild meant for the
[GURU](https://wiki.gentoo.org/wiki/Project:GURU) repository.

- `emberge-9999.ebuild` builds the latest commit (cargo fetches the crates).
- `emberge-0.1.0.ebuild` builds the v0.1.0 tag offline: its `CRATES` list
  comes from `Cargo.lock`, and `Manifest` has the checksums of the tarball
  and every crate. It builds and installs with `ebuild ... install`.

For a new release: tag it, copy the ebuild to the new version, regenerate
`CRATES` (`pycargoebuild -i emberge-X.Y.Z.ebuild /path/to/emberge`), then
`pkgdev manifest` and `pkgcheck scan`, and submit it to GURU following its
[guidelines](https://wiki.gentoo.org/wiki/Project:GURU/Information_for_Contributors).

To try either ebuild locally, copy `app-portage/emberge` into a local
overlay (for example one made with `eselect repository create`), then run
`ebuild emberge-0.1.0.ebuild manifest` and `emerge -av =app-portage/emberge-0.1.0`.
