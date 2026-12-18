# Copyright 2026 Gentoo Authors
# Distributed under the terms of the GNU General Public License v2

EAPI=8

PYTHON_COMPAT=( python3_{11..15} )
RUST_MIN_VER="1.88.0"

inherit cargo optfeature python-single-r1

DESCRIPTION="Terminal interface for Portage that shows what will compile before you emerge"
HOMEPAGE="https://github.com/nagasrinath/emberge"

if [[ ${PV} == 9999 ]]; then
	inherit git-r3
	EGIT_REPO_URI="https://github.com/nagasrinath/emberge.git"
else
	# Releases: generate CRATES with pycargoebuild (see packaging/gentoo/README.md)
	SRC_URI="
		https://github.com/nagasrinath/emberge/archive/refs/tags/v${PV}.tar.gz -> ${P}.tar.gz
		${CARGO_CRATE_URIS}
	"
	KEYWORDS="~amd64"
fi

LICENSE="MIT"
# Dependent crate licenses
LICENSE+="
	Apache-2.0 Apache-2.0-with-LLVM-exceptions MIT Unicode-3.0
	Unicode-DFS-2016 WTFPL-2 ZLIB
"
SLOT="0"
REQUIRED_USE="${PYTHON_REQUIRED_USE}"

# The embedded helper asks Portage itself, through its Python API
RDEPEND="
	${PYTHON_DEPS}
	$(python_gen_cond_dep '
		sys-apps/portage[${PYTHON_USEDEP}]
	')
"

QA_FLAGS_IGNORED="usr/bin/${PN}"

# Both eclasses have a pkg_setup: run each
pkg_setup() {
	python-single-r1_pkg_setup
	rust_pkg_setup
}

src_unpack() {
	if [[ ${PV} == 9999 ]]; then
		git-r3_src_unpack
		cargo_live_src_unpack
	else
		cargo_src_unpack
	fi
}

src_install() {
	cargo_src_install
	dodoc README.md
}

pkg_postinst() {
	optfeature "security advisories (S)" app-portage/gentoolkit
	optfeature "build-time predictions" app-portage/emlop
	optfeature "overlay management (O)" app-eselect/eselect-repository
	optfeature "desktop notifications when emerge ends" x11-libs/libnotify
	optfeature "running emerge as root without sudo" app-admin/doas
}
