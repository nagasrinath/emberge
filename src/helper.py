"""Portage bridge for gentoo-tui.

Reads one request per line on stdin and answers each with one JSON object on
a line of its own:

    list        every package in the enabled repositories, and which are installed
    info CP     versions, masks, USE flags (with where each value comes from),
                and the binary packages available for it

Portage itself answers, so masks, keywords and USE flags mean exactly what
emerge thinks they mean.
"""

import json
import os
import sys

OWN_FILE = "zz-gentoo-tui"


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
            return "gentoo-tui" if label.endswith(OWN_FILE) else label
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
            else:
                raise ValueError(f"unknown request {command!r}")
        except Exception as e:
            answer = {"kind": "error", "request": request, "message": f"{type(e).__name__}: {e}"}
        out.write(json.dumps(answer) + "\n")
        out.flush()


main()
