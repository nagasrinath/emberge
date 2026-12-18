"""Portage bridge for emberge.

Reads one request per line on stdin and answers each with one JSON object on
a line of its own:

    list        every package in the enabled repositories, and which are installed
    info CP     versions, masks, USE flags (with where each value comes from),
                and the binary packages available for it
    globals     the profiles to choose from, and the system-wide settings
                emberge edits in make.conf, with the profile's defaults
    repos       the enabled repositories (overlays) and the ones that can be
                enabled with eselect repository, from Gentoo's list

Portage itself answers, so masks, keywords and USE flags mean exactly what
emerge thinks they mean.
"""

import json
import os
import sys

# zz-gentoo-tui: the project's first name
OWN_FILES = ("zz-emberge", "zz-gentoo-tui")


def read_desc(path, prefix, descs):
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if not line or line.startswith("#"):
                    continue
                flag, sep, text = line.partition(" - ")
                if sep:
                    descs[prefix + flag.strip()] = text.strip()
    except OSError:
        pass


def load_global_descriptions(portdb):
    """use.desc, plus profiles/desc/*.desc for USE_EXPAND flags (video_cards_*, ...)."""
    descs = {}
    path = portdb.getRepositoryPath("gentoo")
    if not path:
        return descs
    profiles = os.path.join(path, "profiles")
    read_desc(os.path.join(profiles, "use.desc"), "", descs)
    desc_dir = os.path.join(profiles, "desc")
    try:
        names = os.listdir(desc_dir)
    except OSError:
        names = []
    for name in names:
        if name.endswith(".desc"):
            read_desc(os.path.join(desc_dir, name), name[: -len(".desc")] + "_", descs)
    return descs


def local_descriptions(portdb, cp, repo):
    """The package's own flags, from its metadata.xml."""
    from portage.xml.metadata import MetaDataXML

    path = os.path.join(portdb.getRepositoryPath(repo) or "", cp, "metadata.xml")
    try:
        return {u.name: " ".join(u.description.split()) for u in MetaDataXML(path, None).use()}
    except Exception:
        return {}


def config_files(path):
    """A package.* file, or the files of a package.* directory in the order
    Portage reads them (hidden files such as ._cfg0000_* are skipped)."""
    if os.path.isfile(path):
        return [path]
    files = []
    for dirpath, dirnames, filenames in os.walk(path):
        dirnames[:] = sorted(d for d in dirnames if not d.startswith("."))
        for name in sorted(filenames):
            if not name.startswith(".") and not name.endswith("~"):
                files.append(os.path.join(dirpath, name))
    return sorted(files)


def parse_package_use(path):
    """[(atom, [(flag, on), ...]), ...]; "VIDEO_CARDS: x y" becomes video_cards_x ..."""
    from portage.dep import Atom

    entries = []
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = f.readlines()
    except OSError:
        return entries
    for line in lines:
        tokens = line.split("#", 1)[0].split()
        if len(tokens) < 2:
            continue
        prefix, flags = "", []
        for token in tokens[1:]:
            if token.endswith(":"):
                prefix = token[:-1].lower() + "_"
                continue
            name = token.lstrip("-")
            if name and name != "*":
                flags.append((prefix + name, not token.startswith("-")))
        try:
            atom = Atom(tokens[0], allow_wildcard=True, allow_repo=True)
        except Exception:
            continue
        entries.append((atom, flags))
    return entries


def main():
    # Portage may print warnings; stdout carries answers only.
    out = sys.stdout
    sys.stdout = sys.stderr

    import portage
    from portage.dep import match_from_list
    from portage.versions import best, cpv_getversion

    root = portage.root
    portdb = portage.db[root]["porttree"].dbapi
    vardb = portage.db[root]["vartree"].dbapi
    settings = portage.config(clone=portage.settings)

    expand = [p.lower() + "_" for p in settings.get("USE_EXPAND", "").split()]
    hidden = [p.lower() + "_" for p in settings.get("USE_EXPAND_HIDDEN", "").split()]
    global_desc = load_global_descriptions(portdb)

    portage_dir = os.path.join(settings["PORTAGE_CONFIGROOT"], "etc", "portage")
    package_use = [
        (os.path.relpath(f, portage_dir), parse_package_use(f))
        for f in config_files(os.path.join(portage_dir, "package.use"))
    ]

    state = {"bintree": None, "binhost": False, "all_cps": None}

    def bintree():
        """The binary packages: local ones, plus the binhost's index when
        getbinpkg is on (read from its cache, fetched only when stale)."""
        if state["bintree"] is None:
            bt = portage.db[root]["bintree"]
            use_binhost = "getbinpkg" in settings.features
            try:
                bt.populate(getbinpkgs=use_binhost)
                state["binhost"] = use_binhost or bool(bt.dbapi.cpv_all())
            except Exception:
                state["binhost"] = False
            state["bintree"] = bt
        return state["bintree"]

    def all_cps():
        if state["all_cps"] is None:
            state["all_cps"] = set(portdb.cp_all())
        return state["all_cps"]

    def split_expand(name):
        for prefix in expand:
            if name.startswith(prefix):
                return prefix[:-1].upper(), name[len(prefix):]
        return None, name

    def layer_value(layer, name):
        """True/False if this layer of the configuration sets the flag, else None"""
        var, value = split_expand(name)
        if var is not None:
            return True if value in layer.get(var, "").split() else None
        result = None
        for token in layer.get("USE", "").split():
            if token == name:
                result = True
            elif token == "-" + name:
                result = False
        return result

    def origin(name, enabled, default, user):
        """Where the flag's value comes from, highest precedence first"""
        if name in settings.useforce:
            return "profile (forced)"
        if name in settings.usemask:
            return "profile (masked)"
        if name in user:
            label = user[name]
            return "emberge" if label.endswith(OWN_FILES) else label
        if layer_value(settings.configdict["conf"], name) == enabled:
            return "make.conf"
        if layer_value(settings.configdict["defaults"], name) == enabled:
            return "profile"
        if default and enabled:
            return "ebuild default"
        if not enabled and not default:
            return "off by default"
        # profile package.use, or something else stacked by Portage
        return "profile"

    def user_settings(pkg):
        """flag -> the /etc/portage file that sets it last for this package"""
        found = {}
        for label, entries in package_use:
            for atom, flags in entries:
                try:
                    matches = bool(match_from_list(atom, [pkg]))
                except Exception:
                    matches = str(atom) == pkg.cp
                if matches:
                    for flag, _on in flags:
                        found[flag] = label
        return found

    def binaries(target, names):
        """The USE flags of each binary build of the version emerge would
        install, limited to the flags shown; one entry per distinct set"""
        bt = bintree()
        version = cpv_getversion(target)
        repo = getattr(target, "repo", None)
        builds = []
        try:
            matches = bt.dbapi.match(target.cp)
        except Exception:
            matches = []
        for b in matches:
            if cpv_getversion(b) != version:
                continue
            b_repo = getattr(b, "repo", None)
            if repo and b_repo and b_repo != repo:
                continue
            try:
                use = set(bt.dbapi.aux_get(b, ["USE"])[0].split())
            except Exception:
                continue
            flags = sorted(use & names)
            if flags not in builds:
                builds.append(flags)
        return builds

    def descriptions(installed):
        """cp -> DESCRIPTION, read straight from the repositories' metadata
        cache (one version per package; fast), and from the installed
        packages for repositories without a cache"""
        from portage.versions import cpv_getkey

        descs = {}
        for repo in portdb.getRepositories():
            cache = os.path.join(portdb.getRepositoryPath(repo) or "", "metadata", "md5-cache")
            try:
                categories = os.listdir(cache)
            except OSError:
                continue
            for category in categories:
                try:
                    names = os.listdir(os.path.join(cache, category))
                except OSError:
                    continue
                for name in names:
                    cp = cpv_getkey(f"{category}/{name}")
                    if not cp or cp in descs:
                        continue
                    try:
                        with open(os.path.join(cache, category, name), encoding="utf-8", errors="replace") as f:
                            for line in f:
                                if line.startswith("DESCRIPTION="):
                                    descs[cp] = line[len("DESCRIPTION="):].strip()
                                    break
                    except OSError:
                        pass
        for cp in installed - descs.keys():
            try:
                descs[cp] = vardb.aux_get(best(vardb.match(cp)), ["DESCRIPTION"])[0]
            except Exception:
                pass
        return descs

    def list_packages():
        installed = set(vardb.cp_all())
        names = all_cps() | installed
        descs = descriptions(installed)
        return {
            "kind": "list",
            "arch": settings.get("ARCH", "amd64"),
            "repos": {r: portdb.getRepositoryPath(r) for r in portdb.getRepositories()},
            "packages": [
                {"cp": cp, "installed": cp in installed, "desc": descs.get(cp, "")} for cp in sorted(names)
            ],
        }

    def info(cp):
        available = portdb.xmatch("match-all", cp)
        installed = vardb.match(cp)
        if not available and not installed:
            raise LookupError(f"{cp} is not in any repository")
        installed_versions = {cpv_getversion(c) for c in installed}

        versions = []
        for cpv in available:
            repo = getattr(cpv, "repo", None)
            slot = portdb.aux_get(cpv, ["SLOT"], myrepo=repo)[0]
            masks = portage.getmaskingstatus(cpv, settings=settings, portdb=portdb, myrepo=repo)
            version = cpv_getversion(cpv)
            versions.append(
                {
                    "version": version,
                    "slot": slot,
                    "repo": repo or "",
                    "masks": list(masks),
                    "installed": version in installed_versions,
                }
            )

        visible = portdb.xmatch("bestmatch-visible", cp) if available else ""
        if available:
            # What emerge would install; if nothing can be, the newest version
            target = visible or best(available)
            repo = getattr(target, "repo", None)
            desc, home, lic, iuse = portdb.aux_get(
                target, ["DESCRIPTION", "HOMEPAGE", "LICENSE", "IUSE"], myrepo=repo
            )
            settings.setcpv(target, mydb=portdb)
            enabled = set(settings["PORTAGE_USE"].split())
            local = local_descriptions(portdb, cp, repo)
        else:
            # Installed, but gone from every repository
            target = best(installed)
            desc, home, lic, iuse, use = vardb.aux_get(
                target, ["DESCRIPTION", "HOMEPAGE", "LICENSE", "IUSE", "USE"]
            )
            enabled = set(use.split())
            local = {}

        installed_use = None
        if installed:
            installed_use = set(vardb.aux_get(best(installed), ["USE"])[0].split())

        user = user_settings(target)
        flags, seen = [], set()
        for token in iuse.split():
            name = token.lstrip("+-")
            if name in seen or any(name.startswith(h) for h in hidden):
                continue
            seen.add(name)
            on, default = name in enabled, token.startswith("+")
            flags.append(
                {
                    "name": name,
                    "enabled": on,
                    "default": default,
                    "installed": None if installed_use is None else name in installed_use,
                    "desc": local.get(name) or global_desc.get(name, ""),
                    "origin": origin(name, on, default, user) if available else "installed",
                    # The USE_EXPAND variable it belongs to (l10n, python_targets, ...)
                    "group": (split_expand(name)[0] or "").lower(),
                }
            )
        # Plain flags first, then the USE_EXPAND ones (python_targets_*, ...)
        flags.sort(key=lambda f: (any(f["name"].startswith(p) for p in expand), f["name"]))

        builds = binaries(target, seen) if available else []
        alternative = None
        if not cp.endswith("-bin") and cp + "-bin" in all_cps():
            alternative = cp + "-bin"

        return {
            "kind": "info",
            "cp": cp,
            "target": cpv_getversion(target),
            "visible": bool(visible),
            "description": desc,
            "homepage": home,
            "license": lic,
            "versions": versions,
            "installed": sorted(installed_versions),
            "flags": flags,
            "binhost": state["binhost"],
            "binaries": builds,
            "bin_alternative": alternative,
        }

    def incremental(value):
        """Applies an incremental variable's tokens: -* clears, -x removes"""
        result = []
        for token in value.split() if isinstance(value, str) else (value or []):
            if token == "-*":
                result = []
            elif token.startswith("-"):
                result = [t for t in result if t != token[1:]]
            elif token not in result:
                result.append(token)
        return result

    def desc_options(name):
        """name.desc in profiles/desc: [(value, description)]"""
        descs = {}
        read_desc(os.path.join(portdb.getRepositoryPath("gentoo") or "", "profiles", "desc", name + ".desc"), "", descs)
        return sorted(descs.items())

    def globals_():
        repo = portdb.getRepositoryPath("gentoo") or ""
        profiles_dir = os.path.join(repo, "profiles")
        arch = settings.get("ARCH", "amd64")
        profiles = []
        try:
            with open(os.path.join(profiles_dir, "profiles.desc"), encoding="utf-8") as f:
                for line in f:
                    parts = line.split()
                    if len(parts) >= 3 and not parts[0].startswith("#") and parts[0] == arch:
                        profiles.append({"name": parts[1], "status": parts[2]})
        except OSError:
            pass
        target = os.path.realpath(os.path.join(portage_dir, "make.profile"))
        current = os.path.relpath(target, os.path.realpath(profiles_dir))

        defaults = settings.configdict["defaults"]
        conf = settings.configdict["conf"]
        variables = []

        plain = [f for f in global_desc if not any(f.startswith(p) for p in expand) and "_" not in f[:1]]
        use_defaults = [t for t in incremental(defaults.get("USE")) if not any(t.startswith(p) for p in expand)]
        names = sorted(set(plain) | {t.lstrip("-") for t in (conf.get("USE") or "").split() if t != "-*"})
        variables.append({
            "name": "USE",
            "options": [{"name": n, "desc": global_desc.get(n, "")} for n in names],
            "defaults": use_defaults,
            "forced": sorted(f for f in settings.useforce if f in names),
            "masked": sorted(f for f in settings.usemask if f in names),
        })
        # Portage's "defaults" layer keeps only the last profile's value of a
        # USE_EXPAND variable, but the profiles stack them (default/linux has
        # VIDEO_CARDS="dummy fbdev", arch/amd64 adds the cards): stack them here
        from portage.util import getconfig

        stacked = {}
        for profile in settings.profiles:
            values = getconfig(os.path.join(profile, "make.defaults"), tolerant=True, expand=False) or {}
            for var in ("VIDEO_CARDS", "INPUT_DEVICES", "L10N"):
                if var in values:
                    stacked[var] = incremental(stacked.get(var, []) + values[var].split())
        for var in ("VIDEO_CARDS", "INPUT_DEVICES", "L10N"):
            prefix = var.lower() + "_"
            variables.append({
                "name": var,
                "options": [{"name": n, "desc": d} for n, d in desc_options(var.lower())],
                "defaults": stacked.get(var, []),
                "forced": sorted(f[len(prefix):] for f in settings.useforce if f.startswith(prefix)),
                "masked": sorted(f[len(prefix):] for f in settings.usemask if f.startswith(prefix)),
            })
        features = {
            "getbinpkg": "Download binary packages from the binhost when their USE flags match",
            "binpkg-request-signature": "Accept only signed binary packages",
            "parallel-install": "Merge several packages at once",
            "buildpkg": "Keep a binary package of everything compiled here",
            "ccache": "Cache compiler output (needs dev-util/ccache and CCACHE_DIR)",
            "split-log": "Keep each package's build log in its own file",
        }
        variables.append({
            "name": "FEATURES",
            "options": [{"name": n, "desc": d} for n, d in features.items()],
            "defaults": [f for f in incremental(defaults.get("FEATURES")) if f in features],
            "forced": [],
            "masked": [],
        })
        variables.append({
            "name": "ACCEPT_KEYWORDS",
            "options": [{"name": "~" + arch, "desc": "Use testing versions of every package (newer, less tested; most compile)"}],
            "defaults": incremental(defaults.get("ACCEPT_KEYWORDS")),
            "forced": [],
            "masked": [],
        })
        try:
            memory = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
        except (ValueError, OSError):
            memory = 0
        return {
            "kind": "globals",
            "profiles": profiles,
            "current_profile": current,
            "variables": variables,
            "cpus": os.cpu_count() or 1,
            "memory_gib": memory // 2**30,
        }

    def repos():
        import configparser
        import subprocess
        import xml.etree.ElementTree as ET

        cache = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
        xml_path = os.path.join(cache, "eselect-repo", "repositories.xml")
        note = None
        if not os.path.exists(xml_path):
            # eselect repository downloads Gentoo's list into the cache
            try:
                subprocess.run(
                    ["eselect", "repository", "list"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    timeout=60,
                    check=False,
                )
            except (OSError, subprocess.SubprocessError) as e:
                note = f"Could not run eselect repository: {e}"
        available = []
        try:
            for repo in ET.parse(xml_path).getroot().findall("repo"):
                available.append({
                    "name": repo.findtext("name") or "",
                    "description": " ".join((repo.findtext("description") or "").split()),
                    "homepage": repo.findtext("homepage") or "",
                    "quality": repo.get("quality", ""),
                    "official": repo.get("status") == "official",
                })
        except (OSError, ET.ParseError) as e:
            note = note or (
                "Gentoo's list of overlays is not available: install app-eselect/eselect-repository "
                f"and check the network ({type(e).__name__})"
            )

        managed = set()
        conf = os.path.join(portage_dir, "repos.conf")
        files = config_files(conf) if os.path.isdir(conf) else [conf]
        for path in files:
            if not path.endswith("eselect-repo.conf"):
                continue
            parser = configparser.ConfigParser(interpolation=None)
            try:
                parser.read(path, encoding="utf-8")
                managed.update(parser.sections())
            except configparser.Error:
                pass

        counts = {}
        for cpv in vardb.cpv_all():
            try:
                repo = vardb.aux_get(cpv, ["repository"])[0] or "unknown"
            except Exception:
                continue
            counts[repo] = counts.get(repo, 0) + 1
        enabled = [
            {
                "name": name,
                "location": portdb.getRepositoryPath(name) or "",
                "managed": name in managed,
                "installed": counts.get(name, 0),
            }
            for name in portdb.getRepositories()
        ]
        return {"kind": "repos", "available": available, "enabled": enabled, "note": note}

    for line in sys.stdin:
        request = line.strip()
        if not request:
            continue
        command, _, arg = request.partition(" ")
        try:
            if command == "list":
                answer = list_packages()
            elif command == "info":
                answer = info(arg)
            elif command == "globals":
                answer = globals_()
            elif command == "repos":
                answer = repos()
            else:
                raise ValueError(f"unknown request {command!r}")
        except Exception as e:
            answer = {"kind": "error", "request": request, "message": f"{type(e).__name__}: {e}"}
        out.write(json.dumps(answer) + "\n")
        out.flush()


main()
