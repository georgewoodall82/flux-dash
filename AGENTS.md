# Flux

A dashboard for RGH Xbox 360s, written from scratch in Rust on a fork of
xenon-forge. The aims, in order: it looks beautiful, it does everything a
dashboard should, and it is light enough not to heat the console. The NXE,
Coverflow and Blades themes should look like what they are named after, not like
a modern take on it. Prism is Flux's own design and copies nothing.

`README.md` describes what it does for the person using it. Keep it up to date
when behaviour changes.

## Layout

| Path | What is in it |
| --- | --- |
| `core/` | `flux-core`: everything that is not the console itself. Builds on the PC and the console |
| `console/` | The console program: implements `Platform`, puts frames on screen |
| `preview/` | PC program that draws screenshots with a software renderer |
| `core/assets/` | Fonts and icons, baked by `tools/gen_assets.py` |
| `tools/` | Xenia runner, asset and scaler generators, fake library maker |
| `xenon-forge/` | Git submodule: the toolchain and console crates |
| `toolchains/`, `.buckconfig`, `PACKAGE` | Buck2 set-up |
| `sounds/`, `icons/` | Copied beside `flux.xex` on the console |
| `dev_assets/` | Gitignored: logs, videos, reference dashboards, built `.xex` files |
| `avatar/` | Gitignored: an exported avatar, used only by the preview |

In `core/src/`:

| File | What it does |
| --- | --- |
| `app.rs` | State, button handling, menus and overlays. The centre of it all |
| `platform.rs` | The `Platform` trait, all that core asks of the machine |
| `theme/mod.rs` | What themes share: colours, menus, keyboard and legend |
| `theme/{nxe,coverflow,blades,prism}.rs` | The four themes |
| `theme/shelf.rs`, `theme/listing.rs` | The other game list layouts and the list view |
| `page.rs`, `theme/page.rs` | A game's details page |
| `canvas.rs` | Shapes, images and text on a draw list |
| `art.rs`, `case_art.rs`, `card_art.rs` | Cover loading and caching, case and card pictures |
| `library.rs`, `formats.rs`, `disc.rs` | Finding and naming games, the disc drive |
| `covers.rs`, `details.rs`, `http.rs` | Downloading art and game details. `http.rs` also does HTTPS (TLS from the fork's `xbox360-tls`), forms, cookies and streamed bodies |
| `archive.rs` | The Internet Archive's list, sign-in, download, unzip (`xbox360-zip`) and install |
| `discsets.rs` | Which of the Archive's disc images are one game: releases, discs and what each is for |
| `pick.rs` | The window that asks which release and discs to get |
| `queue.rs` | The downloads not finished, kept in `download-queue.txt` to carry on with |
| `homebrew.rs` | ConsoleMods' homebrew lists, install (`xbox360-7z`) and updates |
| `store.rs`, `theme/store.rs` | The Marketplace (hub, Games, DLC, Homebrew): its state, and what every theme draws of it |
| `theme/store/{nxe,blades,modern}.rs` | Its look in each theme (`modern` is Prism and Coverflow) |
| `parallel.rs` | One file over several connections, written in order, so a `.part` is always the start of the file |
| `drive.rs` | The one thread that writes what is downloaded, and reading it from memory meanwhile |
| `iso.rs` | Installing a downloaded disc image as Games on Demand or a folder (`xbox360-god`) |
| `pieces.rs` | A file kept in pieces, for those too big for a FAT drive |
| `picker.rs` | Choosing a game's cover from XboxUnity's |
| `updates.rs` | Title updates |
| `ftp.rs` | The FTP server |
| `files.rs` | File manager and copying |
| `config.rs` | `flux.ini`: settings, favourites, recent and hidden games |
| `input.rs`, `keyboard.rs` | Controller input, on-screen keyboard |
| `avatar.rs`, `idle.rs`, `xenos.rs` | Avatar drawing and animation, GPU texture layout |
| `sound.rs`, `anim.rs`, `assets.rs` | Sounds, gliding values, baked assets |

## Build and test

Run from the project root.

```bash
xenon-forge/bin/buck2 build -m release //console:flux --show-output
```

```bash
cargo test -p flux-core
```

- Cargo builds `core` and `preview` only. Buck2 builds the console program.
- Always build the console with `-m release`. Debug builds are far too slow.
- Leave `rewrite = False` in `console/BUCK`, or Xenia hangs before the first
  frame.
- A new dependency of `core` goes in both `core/Cargo.toml` and `core/BUCK`.
- A passing `cargo test` does not show that the console build compiles. Run
  both.
- rustfmt is not installed. Match the file you are in (lines run long).

## Seeing it on the PC

Make a pretend library once, then draw screenshots of it (PPM files):

```bash
python3 tools/fake_library.py preview/out/library
```

```bash
cargo run -p flux-preview --release -- preview/out/library preview/out/shots
```

The library folder holds `hdd` ("Hard drive"), `usb` ("USB 1") and `home` (where
the dashboard runs). The preview deletes `home/flux.ini` when it starts, and the
dashboard can move and delete files in the library, so give it a throwaway copy.

| Variable | Effect |
| --- | --- |
| `FLUX_PREVIEW_INI` | Text to start `flux.ini` with, such as `theme=blades` |
| `FLUX_PREVIEW_ONLINE` | Allow downloads |
| `FLUX_PREVIEW_DISC` | Folder to stand in for the disc drive |
| `FLUX_PREVIEW_ONLY` | One scenario: `page`, `disc`, `download`, `blades`, `prism` or `covers` |
| `FLUX_PREVIEW_KEYS` | For `page` and `covers`: buttons that reach a game, such as `right,right` |
| `FLUX_PREVIEW_UPDATE` | For `page`: also download a title update and use it |

The preview has no anti-aliasing and draws at 1080p. The console draws 1280x720
and scales it up, so judge looks from a Xenia screenshot.

## Xenia

Xenia Canary and Xvfb live in `tools/xenia/` and `tools/xvfb/`. They are
gitignored, so a fresh clone does not have them.

```bash
tools/run-xenia.sh path/to/default.xex preview/out/xenia-run @30:Down,a 35 -- --readback_resolve=full
```

A number is a screenshot that many seconds in; `@30:keys` presses keys then.
Keys: `Up`, `Down`, `Left`, `Right`, `a`, `b`, `x`, `y`, `s` (Start), `q` and `e`
(bumpers). Put a `Library` folder, and `flux.ini` if wanted, beside the `.xex`;
`boot.log` is written there. `XENIA_GPU=nvidia` uses the graphics card instead of
the CPU driver.

- Without `--readback_resolve=full` the program cannot see what was drawn.
- Xenia proves nothing about GPU behaviour. It does not run the resolve's vertex
  program and ignores the scaler and anti-aliasing registers, all of which have
  been wrong on hardware while looking right here.
- It has no avatar system and no internet, and cannot start a game from a
  folder.
- Its kernel pool, where all of Rust's memory comes from, gives each allocation
  a page or more. Tens of thousands of small ones hang it ("BaseHeap::Alloc
  failed" in its log), which is why `archive::Title` borrows its words from the
  baked list.
- Its sockets reach the PC, so the FTP server can be tested at `127.0.0.1`. Set
  `ftp_port` above 1023. It has no real drives, so nothing is shared.
- A socket with nothing to read can report "os error 0" instead of
  "would block". Do not depend on that error's kind.
- Outgoing connections work, to the PC's network address. Setting a socket
  timeout fails, so `http.rs` gives up there; to try a download, ignore those
  two errors in a throwaway build.

## HTTPS and the Marketplace

- TLS is `xbox360-tls` in the fork: rustls with the pure-Rust RustCrypto
  provider (no `ring`, which needs assembly) and Mozilla's roots. Certificate
  dates are checked against the console clock, so a wrong date fails sign-in.
  A 650 KB list took about 10 s over TLS in Xenia, one reason the list is now
  baked in.
- `core/assets/games.bin` is what the digital parts 1 to 7 and the 38 disc image
  items hold, made by `python3 tools/gen_games.py` from the Archive's metadata
  (no sign-in needed). Run it again only if the collection changes. `Title::item`
  names the item a file is downloaded from.
- A disc image's zip is over 4 GiB, so it waits in 1 GiB pieces. For Games on
  Demand it is converted as it is unpacked: `xbox360_god::Locator` finds the game
  partition in the stream and `PackageWriter` writes it; the title id and trim
  are read back from the parts. Its output matches iso2god-next byte for byte,
  but the icon is Xbox Live's (the one inside `default.xex` needs decrypting).
- What the disc zips hold has not been seen by anyone but the user: an `.iso`
  is expected, and the biggest file is taken.
- After changing a dependency in `xenon-forge/Cargo.toml` or a crate there, run
  `export PATH=$PATH:$HOME/.cargo/bin; cd xenon-forge && reindeer buckify`
  (installed with `cargo install --git https://github.com/facebookincubator/reindeer reindeer --locked`).
  It rewrites `third-party/rust/BUCK`. The `xbox360` reindeer platform keeps
  `cfg(target_arch)` dependencies such as `cpufeatures` off the console.
- The console's default receive buffer is 16 KB a connection, which held a
  download to about 115 KB/s (FTP on the home network is not limited by it).
  The fork's std now asks for 256 KB on every TCP socket, but the console
  offered 64 KB (seen with `ss -tin` on the PC while connected to Flux's FTP
  server). `xbox360-tls` offers ChaCha20 first: decrypting took under a fifth
  of one thread at 2.8 MB/s. Eight connections reached that, each held by its
  window, so there were then sixteen (now 32, below).
- The Archive's `ia*.us` servers (parts 2, 3 and 5) take AES-256 whenever it is
  offered, which cost four times as much to decrypt, so it is not. Each part is
  on its own server and their speeds differ: `boot.log` names the cipher.
- Part 5's servers gave about 50 KB/s a connection, to the console and to the
  PC alike, and eight connections eight times that. So there are now 32, and the
  fork's std allows 64 stream sockets (`cfgSockMaxStreamSockets`). The "over N
  connections" in `boot.log` shows how many the console really opened.
- While a download runs, `boot.log` says every 10 s how fast it is going, how
  long decrypting and writing took, and how many slow parts were asked for a
  second time. Read that before changing anything for speed.
- Converting a disc on the console: the zip is read, unpacked and written back
  to the same drive, and reading 128 KB at a time between the writes spent most
  of it seeking (9 to 15 MB/s). It is now read ahead in 4 MB blocks on a thread
  of its own, parts are written 4 MB at a time, and content is copied in 4 MB
  steps; not yet measured on the console. `boot.log` says every 10 s where each
  step's time goes. If unzipping is most of it, that is `miniz_oxide` on one
  hardware thread.
- A disc sold as installing (`Install::adds`) is not converted. A disc's file
  list comes too late in the image to pick files out as they stream past (GTA V
  keeps some of its folders' lists at 8.3 GB of 8.4), so `iso::Segments` writes
  the partition with a new file wherever a sector starts with `LIVE`, `PIRS` or
  `CON `. Each content package is then a file of its own, shortened to its
  length and renamed into place; anything else is copied. A disc that proves to
  be a game as well is unzipped a second time and converted. Converting GTA V's
  first disc and copying it out took ten minutes and nine; the new way has not
  run on the console.
- A disc taken as a package from its first byte is converted while it
  downloads (`fetch_and_convert`): what is written to the zip is also sent to
  `iso::Live`, and `xbox360_zip::follow` unpacks it. The zip is still kept, and
  checked against its own list at the end; if following fails, the disc is
  converted from the drive as before, which is also what a resumed download
  does. `boot.log` then says "waiting for the download" in place of "reading
  the zip": if that is near nothing, the converting is holding the download up.
  Not yet run on the console.
- Stopping deletes all a download has on the drive. A download that fails, or
  is cut off by the power, is kept to carry on from.
- The whole file waits on the next chunk, so one slow connection can stop a
  download. `parallel.rs` asks a second connection for any chunk that is
  overdue (twice the usual time) at once, and up to four in all. `boot.log`
  says how long the next chunk was waited for and how many were on their way.
- `parallel.rs` holds up to 128 chunks of 512 KiB (64 MB) in memory, about
  seven seconds of download at 9 MB/s, so that a slow chunk can be had again
  before the rest have to stop. Stopping loses those
  not yet written in order.
- The Archive's password is sent once to `xauthn` and never stored; only the
  `logged-in-user` and `logged-in-sig` cookies are. The cookie goes only to
  archive.org and its subdomains and only over TLS, redirects included.
  Never put a real account in a test, a log or a commit.
- Downloaded games are never committed. The real sign-in and a real download
  have not been tried by anyone but the user.

- Homebrew comes from the lists the Aurora "Homebrew Store" script reads.
  `consolemods.org` answers other programs with a Cloudflare challenge; a
  User-Agent holding `Xbox Live Client` is let through, which its owner told
  the Store's author to use (said in `EduDicaseGameplay/HomebrewStoreXEX`,
  `http_client.cpp`). The user chose to identify Flux that way, still naming
  itself; `http.rs` does so for that site alone. ConsoleMods has not been told.
- To try installing in Xenia, point `homebrew::REPOSITORY` at an `http.server`
  on the PC and let `store_drives` take the "Dashboard folder", in a throwaway
  build. Xenia does not list what was moved until it is restarted.

## Games on several discs

- `discsets.rs` reads Redump file names. Its tests run over the whole baked
  list, and `cargo test -p flux-core dump -- --ignored --nocapture` prints every
  set of several discs: read it after changing the rules or `games.bin`.
- What a disc needs is decided from what is on it, not its name: files under
  `Content\0000000000000000\` are copied to the drive, and a disc with little
  else is not installed as a game (`iso::installs`). No one has seen inside the
  Archive's zips, and none of this has been tried with a real disc.
- Some roles are only known from outside the name (Halo 4's disc 2 adds content,
  Metal Gear Solid V's disc 1 installs). Add such cases to `discsets.rs`.
- What a disc adds to `Content` is listed in the title's folder
  (`flux-disc-content.txt`), so deleting the game can take it.
- DashLaunch's `autoswap` hands a game its other discs: packages must be on the
  same drive, folders named `disk1`, `disk2` in one parent. Flux sets it in
  memory through `launch.xex` exports 9 and 10 (`dashlaunch::Options`), once the
  user has said yes. Not yet tried on the console.

## Indie games

- They are content type `00000002` under title `584E07D2`, and hold managed code
  in a `584E07D1` folder, not a `default.xex`. Flux starts one as DashLaunch
  does: `XamLoaderSetLaunchData` with the package's file name and the hard
  drive's device id, then `Xna_TitleLauncher.xex` from the system extended
  partition. Not yet tried on the console.
- Their headers all say `584E07D2`. Each has its own title id (`5855....`) in
  `GameInfo.bin` inside the package, which is what Flux gives the game. Box art
  is at `download.xbox.com/content/xna/assets/<ID>_World/xboxboxart.jpg`;
  XboxUnity has none under these ids.

## The console

- `boot.log` beside `flux.xex` says what each step did and how long slow ones
  took, each line after the seconds since the start. Read it first.
  `Platform::note` adds to it from another thread: a synced write waits for all
  else being written to the drive, so the drawing loop must not make one.
- The user's console runs homebrew through Aurora. Ask before writing to it.
  Aurora's FTP has corrupted files, so read back anything uploaded and compare.
- A USB drive can take seconds over a file. Write downloads with `drive::file`
  and read them with `drive::read` or `drive::exists`, so nothing on screen
  waits for the drive.
- Never block the drawing thread. Start background work on a new thread that
  calls `platform.worker()` first, which moves it to another core.
- The networking can listen and connect, but not to loopback. HTTP only, no TLS.
- XboxUnity's API answers 503 to requests that overlap: ask it through
  `covers::ask_unity`. Its picture files can be fetched side by side.
- Drives are FAT: names are at most 42 characters.
- Renaming reads one byte past the new name's length and calls the name
  invalid if a `\` is there. The fork's std puts a NUL after names; anything
  that passes the kernel a name of its own must too. Xenia does not move files
  between folders, so it cannot show this.
- Change the copy (resolve) step or other GPU state only with a way to confirm
  it on the console. Check register values against a primary source.
- Measure frame rate from one flip to the next, not by loop time.
  `boot.log` reports it about every 300 moving frames, those with the aisle of
  games counted apart.
- Frames are sent from the second core (`sender.rs`), which owns the display and
  the renderer. The main loop makes textures and draws lists, and hands both
  over with `Sender::show`, so what it wants to know about the screen comes back
  from there. The chip draws each frame while the next is sent and prepared
  (`presenter.rs`), so a frame shows when the next is handed over: call
  `Sender::flush` before anything that stops the loop sending more.
- The console cuts a quad list's quads from their first corner and Xenia Canary
  from their second. Flux finds out at startup (`quad_split` in `main.rs`), so
  that both draw right, and `boot.log` says which.
- Never shut the avatar system down or free its buffers: it crashed the console.
  The `ABadAvatar` profile's avatar is never loaded, as that runs an exploit.

## Making changes

- Anything the console must do goes through the `Platform` trait, which both
  `console/src/console.rs` and `preview/src/main.rs` implement.
- A setting needs a field, a default, parsing and writing in `config.rs`, and a
  menu entry and `Action` in `app.rs`.
- Fixes and missing features in the toolchain go in `xenon-forge/`, not worked
  around here. Add new GPU paths beside working ones rather than changing them
  to suit Xenia.
- `ftp.rs` must never damage a file: no conversion of bytes, uploads replace the
  old file only when complete, no resuming uploads. Keep it that way.

## Git

- Commit and push only when asked.
- Short, plain commit messages. No `Co-Authored-By` or "Generated with" lines.
- No git user may be configured. Use the author already in `git log`.
- `xenon-forge/` is a separate repository on the `flux-dash` branch of a public
  fork. Commit there first, then commit the new submodule pointer here. Its
  `AGENTS.md` has the same commit rules.

## Never publish

- `console/src/scaler_data.rs`, `sounds/` and `icons/` come from Microsoft's and
  FreeStyle Dash's files. They are committed here for development only. Warn the
  user before this repository is pushed anywhere public, and never put them in
  the fork.
- Anything in `dev_assets/` or `avatar/`: copyrighted files and personal data.
  Copy nothing from them into either repository.
- Downloaded covers, game details and title updates.
