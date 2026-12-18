# Gentoo packaging

`app-portage/emberge` is the ebuild meant for the
[GURU](https://wiki.gentoo.org/wiki/Project:GURU) repository.

- `emberge-9999.ebuild` builds the latest commit (cargo fetches the crates).
- A release ebuild needs a tag and the crate list:

  ```sh
  git tag v0.1.0 && git push origin v0.1.0
  cp emberge-9999.ebuild emberge-0.1.0.ebuild
  pycargoebuild -i emberge-0.1.0.ebuild /path/to/emberge   # fills CRATES
  pkgdev manifest && pkgcheck scan
  ```

  Then add `CRATES="..."` above `inherit`, keep `${CARGO_CRATE_URIS}` in
  `SRC_URI`, and submit it to GURU following its
  [guidelines](https://wiki.gentoo.org/wiki/Project:GURU/Information_for_Contributors).

To try the live ebuild locally, copy `app-portage/emberge` into a local
overlay (for example one made with `eselect repository create`), then run
`ebuild emberge-9999.ebuild manifest` and `emerge -av =app-portage/emberge-9999`.
