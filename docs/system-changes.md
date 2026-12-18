# What it changes on your system

emberge is careful about what it touches:

- **Per-package settings** go only into its own files, which Portage reads
  last, so they take precedence:

  ```
  /etc/portage/package.use/zz-emberge
  /etc/portage/package.accept_keywords/zz-emberge
  /etc/portage/package.mask/zz-emberge
  /etc/portage/package.unmask/zz-emberge
  /etc/portage/package.license/zz-emberge
  /etc/portage/package.env/zz-emberge
  /etc/portage/env/emberge-*.conf   (only the build settings in use)
  ```

  A file is written only when its contents change, and the previous version
  is first copied to `/var/lib/emberge/backup/<date>/`. Each `package.*` path must
  be a directory, or not exist yet. Directories are the default on new
  installs.

- **System settings** edit `/etc/portage/make.conf` one variable at a time.
  The last assignment of the variable is rewritten in place, and every other
  line stays as you wrote it. Setting a value back to the profile's removes
  its line. The previous file is kept as `make.conf.emberge.bak`, and nothing
  is written if `make.conf` changed since emberge read it. A profile change
  runs `eselect profile set`.

- **Overlays** are enabled and disabled through `eselect repository`, so
  `/etc/portage/repos.conf/eselect-repo.conf` changes the same way as when
  you run it yourself. Overlays you added by hand are left alone.

- **Root steps** run in a visible pane, after the preview. These are writing
  the files, `emerge`, `eselect`, `emaint sync` and `glsa-check --fix`.

Portage handles the two kinds of `make.conf` variables differently, and
emberge follows it. `USE`, `FEATURES` and `ACCEPT_KEYWORDS` add to the
profile's value: `USE="-wayland"` changes one flag. `VIDEO_CARDS`,
`INPUT_DEVICES` and `L10N` replace the profile's value, so switching one
card writes the whole list.

---

[← emberge](../README.md)
