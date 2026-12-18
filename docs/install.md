# Installation

## Requirements

- Gentoo, or another Portage-based system, with Python 3 and Portage, which
  every Gentoo system has
- Rust (stable) to build it
- `sudo` or `doas` to apply changes
- Optional: `app-portage/gentoolkit` for the security advisories
  (`glsa-check`), `app-eselect/eselect-repository` for overlays, and
  `app-portage/emlop` for better build-time predictions
- Optional: membership of the `portage` group for build-time estimates:
  `sudo usermod -aG portage $USER`, then log in again

## From source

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

## From an overlay

The ebuild is in [nagasrinath's overlay](https://github.com/nagasrinath/gentoo-overlay):

```sh
sudo eselect repository add nagasrinath git https://github.com/nagasrinath/gentoo-overlay.git
sudo emaint sync -r nagasrinath
echo "app-portage/emberge ~amd64" | sudo tee /etc/portage/package.accept_keywords/emberge
sudo emerge -av app-portage/emberge
```

It is also meant for [GURU](https://wiki.gentoo.org/wiki/Project:GURU); see
[packaging/gentoo](../packaging/gentoo).

---

[← emberge](../README.md)
