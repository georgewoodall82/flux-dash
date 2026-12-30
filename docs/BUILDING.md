# Building Flux

Flux has two halves. `core/` (and `preview/`) build with Cargo, on the PC. The
program for the console, `flux.xex`, builds with Buck2 and
[xenon-forge](https://github.com/georgewoodall82/xenon-forge), the toolchain
that turns Rust into something an Xbox 360 runs.

## What you need

- Linux on x86_64. (The console build has not been tried elsewhere.)
- `git`, `curl` and `tar`.
- A C library and compiler for host tools: `glibc-devel` and `gcc` on Fedora,
  `build-essential` on Debian and Ubuntu.
- [Rust](https://rustup.rs) for the tests and the preview. Not for the console
  build: Buck2 downloads the compiler it uses.
- Python 3 with Pillow, for the picture and list generators in `tools/`.

## Get the source

xenon-forge is its own repository, a [fork](https://github.com/georgewoodall82/xenon-forge)
that holds the changes Flux needed, and comes in as a submodule:

```bash
git clone --recurse-submodules https://github.com/georgewoodall82/flux-dash.git
cd flux-dash
```

Already cloned? `git submodule update --init`.

## Build the console program

```bash
xenon-forge/bin/buck2 build -m release //console:flux --show-output
```

The first build downloads Buck2, the compiler and the libraries, and takes a
while. The last line names `flux.xex`.

- **Always `-m release`.** A debug build is far too slow to use.
- **Leave `rewrite = False` in `console/BUCK`.** With it on, Xenia hangs before
  the first frame.
- A new dependency of `core` goes in both `core/Cargo.toml` and `core/BUCK`.
- A passing `cargo test` does not show that the console build compiles. Run both.

To put it on a console, see the [README](../README.md#install).

## Test

```bash
cargo test -p flux-core
```

A few tests are `#[ignore]`d because they take long or play a network: see
`AGENTS.md`.

## See it without a console

The preview draws the dashboard on the PC with a software renderer and writes
screenshots (PPM files):

```bash
python3 tools/fake_library.py preview/out/library
cargo run -p flux-preview --release -- preview/out/library preview/out/shots
```

The dashboard can move and delete files in the library, so give it a throwaway
folder. `FLUX_PREVIEW_ONLY` picks one scene (`page`, `store`, `splash`,
`update`, ...) and `FLUX_PREVIEW_INI="theme=prism"` starts with settings of
your choice. `AGENTS.md` has the whole list.

## Run it in Xenia

[Xenia Canary](https://github.com/xenia-canary/xenia-canary) runs the program on
the PC. Put its AppImage in `tools/xenia/` and Xvfb in `tools/xvfb/`, then:

```bash
tools/run-xenia.sh path/to/default.xex preview/out/xenia-run @30:Down,a 35 -- --readback_resolve=full
```

Xenia has no internet to speak of, no avatar system and no DashLaunch, and it
proves nothing about the graphics chip. Judge looks and anything to do with
trainers, downloads or starting games on a console.

## The display scaler

The console only shows a title's picture once the title has set up the display
scaler. Those numbers come from Microsoft's graphics routine, and
`console/src/scaler_data.rs` holds them for 1920x1080 and 1280x720. It is
here so that the program builds as it stands. To make it again from your own
console's `dash.xex` (unpacked to `dash.pe`, with its disassembly `dash.s`):

```bash
python3 -I tools/gen_scaler.py dash.pe dash.s
```

Do not publish the result: see [NOTICE.md](../NOTICE.md).

## Releases

A release is a tag. The workflow in `.github/workflows/release.yml` builds
`flux.xex`, checks it, and publishes it with its SHA-256, a zip for new
installs (`flux.xex` with `sounds/` and `icons/`) and the notes from
`CHANGELOG.md`.

1. Raise the version in **both** `core/Cargo.toml` and `VERSION` in
   `core/src/upgrade.rs`. A test keeps them the same, and the workflow refuses
   a tag that is not `v` plus that version.
2. Add the version's notes to `CHANGELOG.md`.
3. Commit, then tag and push:

   ```bash
   git tag v0.2.0
   git push origin main v0.2.0
   ```

Each running Flux finds the new release at its next start and offers it. An
update fetches the loose `flux.xex` and its SHA-256 and replaces only that
file, so a release must have both, and nothing outside `flux.xex` may be needed
by a new version.

## The toolchain fork

Fixes and missing features in the toolchain go in `xenon-forge/`, not around
it. It is its own repository on the `flux-dash` branch: commit there first, then
commit the new submodule pointer here.
