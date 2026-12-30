<div align="center">

# Flux

**A beautiful, fast dashboard for RGH Xbox 360s.**

Four themes, a built-in Marketplace, trainers, title updates, and it updates itself.
Written from scratch in Rust.

[![Release](https://img.shields.io/github/v/release/georgewoodall82/flux-dash?style=flat-square)](https://github.com/georgewoodall82/flux-dash/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/georgewoodall82/flux-dash/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/georgewoodall82/flux-dash/actions/workflows/ci.yml)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue?style=flat-square)](LICENSE)

<img src="docs/images/prism-home.png" alt="Flux's Prism theme" width="880">

</div>

## Why Flux

- **It looks good.** NXE, Coverflow and Blades look like what they are named
  after. Prism is Flux's own: the chosen game's cover fills the screen, in its
  own colours. A moving splash screen replaces the blue wait at start.
- **It does what a dashboard should.** Games from every drive with covers,
  ratings and descriptions, a page for each game, a file manager, an FTP server,
  disc and tray control, Original Xbox games and emulators.
- **A Marketplace inside.** Xbox 360 games, add-ons, homebrew and trainers in
  one place, with a game's add-ons on its own page. Downloads go straight to the
  console and fill its network port (about 11 MB/s).
- **Title updates and trainers.** Press Y on a game for its title updates from
  XboxUnity and the Internet Archive, in one list. Trainers download from the
  same page, start with the game and switch their cheats from the Guide.
- **Light.** It redraws only when something changes, so the console stays cool.
- **It updates itself.** Flux checks GitHub for a newer release, says what is
  new, and with your yes downloads it, checks it, installs it and restarts.

<p align="center">
  <img src="docs/images/coverflow.png" width="49%" alt="The Coverflow theme">
  <img src="docs/images/game-page.png" width="49%" alt="A game's page">
  <img src="docs/images/blades.png" width="49%" alt="The Blades theme">
  <img src="docs/images/nxe-home.png" width="49%" alt="The NXE theme's home">
</p>

## Install

You need an Xbox 360 that runs homebrew (RGH or JTAG) and a way to start it:
Aurora, XeXMenu, Freestyle Dash or DashLaunch.

1. Download **`flux.xex`** from the [latest release](https://github.com/georgewoodall82/flux-dash/releases/latest).
   The zip beside it also holds the `sounds` and `icons` folders, if it has them.
2. Make a folder on the console, such as `Hdd1:\Homebrew\Flux\`, and copy
   `flux.xex` into it (over FTP, or from a USB drive). **Keep the name
   `flux.xex`**: the updater looks for it. Put `sounds` and `icons` beside it.
3. Start it from Aurora, XeXMenu or Freestyle Dash.
4. The first time, Flux offers to set the console up: to be the default
   dashboard, and to add the Original Xbox partition and emulator and the indie
   games update. B skips any of it, and **Settings, Set up this console** brings
   it back.

That is all. Flux finds your games on its own, and downloads covers as you look
at them. [The manual](docs/manual.md) says where it looks and what everything does.

### Updating

Flux asks GitHub ten seconds after it starts. When there is a newer release a
window says what is new:

<p align="center"><img src="docs/images/update.png" width="60%" alt="Flux 0.2.0 is out"></p>

**Update and restart** downloads `flux.xex`, checks it against the checksum in
the release, puts it in place (the old one stays as `flux.xex.old`) and starts
the new one. Settings, **Flux updates** checks by hand and turns the check off.
The details, a private repository's token and how to go back are in
[the manual](docs/manual.md#updates).

If Flux ever fails to start, hold the power button and read `boot.log` beside
`flux.xex`. The last line is the last step that finished.

## Build it yourself

```bash
git clone --recurse-submodules https://github.com/georgewoodall82/flux-dash.git
cd flux-dash
xenon-forge/bin/buck2 build -m release //console:flux --show-output
```

That prints the path of `flux.xex`. Tests, the PC preview, Xenia and releases are
in [docs/BUILDING.md](docs/BUILDING.md). Flux is built on
[a fork of xenon-forge](https://github.com/georgewoodall82/xenon-forge), a
Buck2 and LLVM toolchain that runs Rust on the Xbox 360.

## Documentation

| | |
| --- | --- |
| [The manual](docs/manual.md) | Everything Flux does, the themes, the Marketplace, controls |
| [Building](docs/BUILDING.md) | Build, test, preview, release |
| [AGENTS.md](AGENTS.md) | How the code is laid out, and what the console taught us |
| [Changelog](CHANGELOG.md) | What each release changed |
| [Contributing](CONTRIBUTING.md) | Bug reports, ideas and pull requests |

## Good to know

- Flux holds no games. It downloads what you ask for, from Microsoft's store
  pictures, XboxUnity, the Internet Archive, ConsoleMods, LaunchBox and GitHub.
  What you download, and whether you may, is yours to answer for. Dump your own
  discs.
- Flux is not affiliated with Microsoft. Xbox and Xbox 360 are their trademarks.
- [NOTICE.md](NOTICE.md) says what in this repository is not Flux's.

## Licence

[MIT](LICENSE), for Flux's own source. See [NOTICE.md](NOTICE.md) for the rest.
