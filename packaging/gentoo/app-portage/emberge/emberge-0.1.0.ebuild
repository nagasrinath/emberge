# Copyright 2026 Gentoo Authors
# Distributed under the terms of the GNU General Public License v2

EAPI=8

CRATES="
	aho-corasick@1.1.5
	allocator-api2@0.2.22
	anyhow@1.0.105
	approx@0.5.1
	ar_archive_writer@0.5.5
	arrayvec@0.7.9
	autocfg@1.5.2
	base64@0.22.1
	bit-set@0.5.3
	bit-vec@0.6.3
	bitflags@1.3.2
	bitflags@2.13.2
	block-buffer@0.10.4
	bumpalo@3.20.4
	by_address@1.2.1
	castaway@0.2.4
	cc@1.14.0
	cfg-if@1.0.5
	cfg_aliases@0.1.1
	cfg_aliases@0.2.2
	compact_str@0.9.1
	console@0.16.8
	convert_case@0.10.0
	cpufeatures@0.2.17
	critical-section@1.2.0
	crossterm@0.29.0
	crossterm_winapi@0.9.1
	crypto-common@0.1.7
	csscolorparser@0.6.2
	darling@0.24.1
	darling_core@0.24.1
	darling_macro@0.24.1
	deltae@0.3.2
	deranged@0.5.9
	derive_more@2.1.1
	derive_more-impl@2.1.1
	digest@0.10.7
	document-features@0.2.12
	downcast-rs@1.2.1
	either@1.19.0
	encode_unicode@1.0.0
	equivalent@1.0.3
	errno@0.3.15
	euclid@0.22.14
	fancy-regex@0.11.0
	fastrand@2.5.0
	filedescriptor@0.8.3
	find-msvc-tools@0.1.18
	finl_unicode@1.5.1
	fixedbitset@0.4.2
	fnv@1.0.7
	foldhash@0.2.0
	futures-core@0.3.34
	futures-task@0.3.34
	futures-util@0.3.34
	generic-array@0.14.7
	getrandom@0.3.4
	getrandom@0.4.4
	hashbrown@0.17.2
	heck@0.5.0
	hex@0.4.3
	ident_case@1.0.1
	indexmap@2.15.0
	indoc@2.0.9
	insta@1.49.0
	instability@0.3.14
	itertools@0.14.0
	itoa@1.0.19
	js-sys@0.3.107
	kasuari@0.4.13
	lab@0.11.0
	lazy_static@1.5.1
	libc@0.2.191
	libm@0.2.16
	line-clipping@0.3.8
	linux-raw-sys@0.12.1
	litrs@1.1.0
	lock_api@0.4.14
	log@0.4.35
	lru@0.18.5
	mac_address@1.2.2
	memchr@2.8.4
	memmem@0.1.1
	memoffset@0.9.1
	minimal-lexical@0.2.1
	mio@1.2.6
	nix@0.28.0
	nix@0.29.0
	nix@0.32.0
	nom@7.1.3
	nucleo-matcher@0.3.1
	num-conv@0.2.2
	num-derive@0.4.2
	num-traits@0.2.19
	num_threads@0.1.8
	object@0.39.1
	once_cell@1.21.4
	ordered-float@4.6.0
	palette@0.7.7
	palette_derive@0.7.7
	palette_math@0.7.7
	parking_lot@0.12.5
	parking_lot_core@0.9.12
	pest@2.9.7
	pest_derive@2.9.7
	pest_generator@2.9.7
	pest_meta@2.9.7
	pest_stack_guard@1.0.1
	phf@0.11.3
	phf_codegen@0.11.3
	phf_generator@0.11.3
	phf_macros@0.11.3
	phf_shared@0.11.3
	pin-project-lite@0.2.19
	portable-atomic@1.15.0
	portable-pty@0.9.0
	powerfmt@0.2.1
	proc-macro2@1.0.107
	psm@0.1.32
	quote@1.0.47
	r-efi@5.3.0
	r-efi@7.2.0
	rand@0.8.8
	rand_core@0.6.4
	ratatui@0.30.2
	ratatui-core@0.1.2
	ratatui-crossterm@0.1.2
	ratatui-macros@0.7.2
	ratatui-termina@0.1.0
	ratatui-termwiz@0.1.2
	ratatui-widgets@0.3.2
	redox_syscall@0.5.18
	regex@1.13.2
	regex-automata@0.4.19
	regex-syntax@0.8.12
	rustc_version@0.4.1
	rustix@1.1.6
	rustversion@1.0.23
	ryu@1.0.23
	scopeguard@1.2.0
	semver@1.0.28
	serde@1.0.230
	serde_core@1.0.230
	serde_derive@1.0.230
	serde_json@1.0.157
	serde_spanned@1.1.3
	serial2@0.2.41
	sha2@0.10.9
	shared_library@0.1.9
	shell-words@1.1.1
	shlex@2.0.1
	signal-hook@0.3.18
	signal-hook-mio@0.2.5
	signal-hook-registry@1.4.9
	similar@2.7.0
	siphasher@1.0.5
	slab@0.4.12
	smallvec@1.16.6
	stacker@0.1.25
	static_assertions@1.1.0
	strsim@0.11.1
	strum@0.28.0
	strum_macros@0.28.0
	syn@1.0.109
	syn@2.0.119
	syn@3.0.10
	tempfile@3.27.0
	termina@0.3.3
	terminal-colorsaurus@1.0.3
	terminal-trx@0.2.6
	terminfo@0.9.0
	termios@0.3.3
	termwiz@0.23.3
	thiserror@1.0.69
	thiserror@2.0.21
	thiserror-impl@1.0.69
	thiserror-impl@2.0.21
	time@0.3.55
	time-core@0.1.9
	toml@1.2.3+spec-1.1.0
	toml_datetime@1.1.3+spec-1.1.0
	toml_parser@1.1.7+spec-1.1.0
	toml_writer@1.2.0+spec-1.1.0
	tui-input@0.15.6
	typenum@1.20.1
	ucd-trie@0.1.8
	unicode-ident@1.0.27
	unicode-segmentation@1.14.0
	unicode-truncate@2.0.1
	unicode-width@0.2.3
	utf8parse@0.2.2
	uuid@1.29.3
	version_check@0.9.5
	vt100@0.16.2
	vte@0.15.0
	vtparse@0.6.2
	wasi@0.11.1+wasi-snapshot-preview1
	wasip2@1.0.4+wasi-0.2.12
	wasm-bindgen@0.2.130
	wasm-bindgen-macro@0.2.130
	wasm-bindgen-macro-support@0.2.130
	wasm-bindgen-shared@0.2.130
	wezterm-bidi@0.2.3
	wezterm-blob-leases@0.1.1
	wezterm-color-types@0.3.0
	wezterm-dynamic@0.2.1
	wezterm-dynamic-derive@0.1.1
	wezterm-input-types@0.1.0
	winapi@0.3.9
	winapi-i686-pc-windows-gnu@0.4.0
	winapi-x86_64-pc-windows-gnu@0.4.0
	windows-link@0.101.0
	windows-link@0.2.1
	windows-sys@0.61.2
	winnow@1.0.5
	winreg@0.10.1
	wit-bindgen@0.57.1
	xterm-color@1.0.2
	zmij@1.0.23
"

PYTHON_COMPAT=( python3_{11..15} )
RUST_MIN_VER="1.88.0"

inherit cargo optfeature python-single-r1

DESCRIPTION="Terminal interface for Portage that shows what will compile before you emerge"
HOMEPAGE="https://github.com/nagasrinath/emberge"

SRC_URI="
	https://github.com/nagasrinath/emberge/archive/refs/tags/v${PV}.tar.gz -> ${P}.tar.gz
	${CARGO_CRATE_URIS}
"

LICENSE="MIT"
# Dependent crate licenses
LICENSE+="
	Apache-2.0 Apache-2.0-with-LLVM-exceptions MIT Unicode-3.0
	Unicode-DFS-2016 WTFPL-2 ZLIB
"
SLOT="0"
KEYWORDS="~amd64"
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

src_install() {
	cargo_src_install
	dodoc README.md
}

pkg_postinst() {
	optfeature "security advisories (S)" app-portage/gentoolkit
	optfeature "overlay management (O)" app-eselect/eselect-repository
	optfeature "desktop notifications when emerge ends" x11-libs/libnotify
	optfeature "running emerge as root without sudo" app-admin/doas
}
