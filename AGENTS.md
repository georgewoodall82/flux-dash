# Flux

A dashboard for RGH Xbox 360s, written from scratch in Rust on a fork of
xenon-forge. The aims, in order: it looks beautiful, it does everything a
dashboard should, and it is light enough not to heat the console. The NXE,
Coverflow and Blades themes should look like what they are named after, not like
a modern take on it. Prism is Flux's own design and copies nothing.

`docs/manual.md` describes what it does for the person using it. Keep it up to
date when behaviour changes. `README.md` is the front page (what it is, how to
install and build): change it when those change, and keep `CHANGELOG.md` in step
with a release.

## Layout

| Path | What is in it |
| --- | --- |
| `core/` | `flux-core`: everything that is not the console itself. Builds on the PC and the console |
| `console/` | The console program: implements `Platform`, puts frames on screen |
| `menu/` | The trainer menu shown over games: a system module (`module.rs`, carried inside `flux.xex`) and what it shares with `core` (`lib.rs`) |
| `docs/` | `manual.md` (what it does), `BUILDING.md`, and the pictures `README.md` shows (`images/`, made by the preview from a throwaway library of real games, with `FLUX_PREVIEW_ONLINE`; the NXE one has the user's own avatar, at their request, and `icons/` copied into its `home`, or the cards are plain) |
| `.github/` | CI, the release workflow, issue and pull request templates |
| `preview/` | PC program that draws screenshots with a software renderer |
| `core/assets/` | Fonts and icons, baked by `tools/gen_assets.py` |
| `tools/` | Xenia runner, asset and scaler generators, fake library maker, a made-up network (`netsim/`) |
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
| `splash.rs` | What is shown while starting, from coloured triangles alone |
| `art.rs`, `case_art.rs`, `card_art.rs` | Cover loading and caching, case and card pictures |
| `library.rs`, `formats.rs`, `disc.rs` | Finding and naming games, the disc drive |
| `covers.rs`, `details.rs`, `http.rs` | Downloading art and game details. `http.rs` also does HTTPS (TLS from the fork's `xbox360-tls`), forms, cookies and streamed bodies |
| `archive.rs` | The Internet Archive's list, sign-in, which servers have a file, and installing what is not a disc |
| `intake.rs` | A zip unpacked as it downloads, never kept, and the journal it carries on from |
| `discsets.rs` | Which of the Archive's disc images are one game: releases, discs and what each is for |
| `pick.rs` | The window that asks which release and discs to get |
| `coming.rs`, `theme/progress.rs` | Games in the library that are still downloading: what is said of them, and each theme's bar and covers |
| `queue.rs` | The downloads not finished, kept in `download-queue.txt` to carry on with |
| `homebrew.rs` | ConsoleMods' homebrew lists, install (`xbox360-7z`) and updates |
| `store.rs`, `store/browse.rs` | The Marketplace: its state, and getting about its pages, grids, game pages and lists |
| `shop.rs` | The store's games: one a game, with add-ons matched to them, series, genres and the front page's rows |
| `shopart.rs` | Fetching the store's pictures and descriptions from Microsoft, and keeping them |
| `launchbox.rs` | LaunchBox's pictures and facts, for what Microsoft has nothing of |
| `theme/store.rs`, `theme/store/{front,grid,game,tile}.rs` | What every theme draws of the store, laid out after omni360's (none of its code or pictures) |
| `theme/store/{nxe,blades,modern}.rs` | Its colours and walls in each theme (`modern` is Prism and Coverflow) |
| `parallel.rs` | One file over several connections and servers, handed on in order |
| `drive.rs` | The one thread that writes what is downloaded, and reading it from memory meanwhile |
| `iso.rs` | Making a disc image Games on Demand or a folder as it comes (`xbox360-god`) |
| `picker.rs` | Choosing a game's cover from XboxUnity's |
| `updates.rs` | Title updates |
| `upgrade.rs`, `app/update_menus.rs`, `json.rs` | Flux's own updates: asking GitHub for a newer release, fetching and checking `flux.xex`, swapping it in, and the window that offers it (`json.rs` reads GitHub's answer) |
| `trainers.rs`, `app/trainer_menus.rs` | Trainers: the baked list, downloading, their windows and what is asked at launch |
| `ftp.rs` | The FTP server |
| `remote.rs` | Commands from another machine (`remote.txt`), and `remote-status.txt` |
| `setup.rs`, `theme/setup.rs` | The first start: default dashboard (`launch.ini`), the Original Xbox partition and emulator, the indie update |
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
| `FLUX_PREVIEW_INI` | Text to start `flux.ini` with, such as `theme=blades`. Without a theme the preview uses NXE, not Flux's default (Prism), as its scenarios' presses are for that |
| `FLUX_PREVIEW_ONLINE` | Allow downloads |
| `FLUX_PREVIEW_DISC` | Folder to stand in for the disc drive |
| `FLUX_PREVIEW_ONLY` | One scenario: `script` (does the steps in `FLUX_PREVIEW_KEYS`: buttons, `shot=name`, `wait`, `do=layout`, `do=system`, `page=`, `search=`), `splash`, `missing` (the warning for no sounds or icons), `page`, `disc`, `download`, `blades`, `prism`, `covers`, `store` or `coming` (games on their way, in the theme and layout of `FLUX_PREVIEW_INI`; `FLUX_PREVIEW_KEYS=down` for lists) |
| `FLUX_PREVIEW_KEYS` | For `page` and `covers`: buttons that reach a game, such as `right,right` |
| `FLUX_PREVIEW_UPDATE` | For `page`: also download a title update and use it |
| `FLUX_PREVIEW_1080P` | Draw at 1080p, as a console set to 1080p does |

The preview has no anti-aliasing and draws at 720p, or at 1080p with
`FLUX_PREVIEW_1080P`. The console draws 1080p where its output is set to that,
and 720p otherwise, so judge looks from a Xenia screenshot.

## Sharpness at 1080p

Themes lay out a 1280x720 screen and `Canvas` scales it by 1.5, so anything
made for 720p comes out soft. What keeps it sharp:

- `core/assets/fonts_hd.bin` holds every glyph 1.5 times as large, and
  `Canvas::text` puts a texel on each pixel. Text scaled with `Canvas::sized`
  uses the nearest baked size of its weight (`BETWEEN` in `tools/gen_assets.py`);
  add one there if a theme takes to a new size.
- Rectangles, pictures and frames are moved onto whole pixels where they lie
  flat (`Canvas::snapped`), and their faded edges are one screen pixel wide.
- Corners are cut into pieces by their size on the screen (`Canvas::steps`).
- Icons have smaller copies, made at start-up (`Assets::icons`).
- Prism's selected card is larger than Microsoft's 219x300 picture, so it draws
  the wrap there instead when the two look the same printing
  (`covers::same_printing`).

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
- It cannot report a 1080p screen. To see 1080p drawing, have `output_size()` in
  `console/src/main.rs` answer (1920, 1080) in a throwaway build.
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
- `core/assets/store.bin` is each title id's rating, genres, date, makers and
  how many screenshots it has, from Microsoft's catalogue:
  `python3 tools/gen_store.py [cache folder]`. Run it after `games.bin` or
  `title_ids.tsv` changes. An id with no ratings and no screenshots is often a
  placeholder matched in place of the game's real id (Modern Warfare 3 and Halo
  3: ODST were).
- `core/assets/launchbox.bin` is what LaunchBox has of each Xbox 360 game, by
  name and title id: `python3 tools/gen_launchbox.py <folder>` (it downloads
  their 115 MB `Metadata.zip` and XboxUnity's list of titles there). Run it
  after `games.bin` changes. `tools/launchbox_ids.tsv` links each title id to
  LaunchBox's number for the game. A link there is kept, so put a wrong one right
  in that file. The script links those whose names match; about 240 more were
  picked by a model and checked. A lookup tries the name first, as editions share
  a title id. XboxUnity's IPv6 address did not answer from the PC, costing a
  timeout a request, so the script asks for the whole list at once. The store takes from
  it, field by field, what Microsoft has nothing of: with no title id, no record
  in `store.bin`, or an answer of 404 or the blank "Xbox LIVE" box
  (`covers::blank`). Grand Theft Auto: Episodes from Liberty City is one. Many of
  their picture names begin with a word (`r2_`). The library does not use it.
- `core/assets/games.bin` is what the digital parts 1 to 7 and the 38 disc image
  items hold, made by `python3 tools/gen_games.py` from the Archive's metadata
  (no sign-in needed). Run it again only if the collection changes. `Title::item`
  names the item a file is downloaded from. Its third field is the title id, put
  there from `tools/title_ids.tsv` (`gen_games.py --ids` does only that, with no
  network). The ids were matched by name against XboxUnity and Microsoft's store,
  so a game's art can be fetched before any of it is here: about 1370 of 1870
  disc names, 600 of 720 arcade ones and nearly all indie ones have one.
- `core/assets/updates.bin` is the Archive's title updates: the item
  `microsoft_xbox360_title-updates` and the updates in the digital parts, each
  with the title ids it may be for. `python3 tools/gen_updates.py <folder>`
  makes it (run after `gen_games.py`); put a wrong or missing id right in
  `tools/update_ids.tsv`. It is kept out of the store: only a game's update
  list offers them. No one has seen inside these zips but through the user's
  console: an STFS package of content type `000B0000` is expected, its title id
  is checked, and anything else in the zip is left.
- A download says its real id as soon as it can (`Progress::Title`): from the
  paths in a digital zip, or from `default.xex` once a disc's tables are read.
  That corrects a wrong one, and the cover and details are fetched anew.
- A game being downloaded is a `Game` with `coming` set and a path of
  `download:...` (`is_awaited`), never to be launched, deleted or renamed. Games
  move about when one is added or done: change the list through `App::reshape`,
  which has cursors, the open page and queued pictures follow. A download that is
  done is looked at alone (`library::look_at`), not by scanning the drives.
- A zip from the Archive never touches the drive. It goes from the network to
  memory, is unzipped, and `PackageWriter` (or `iso::Segments`, or a plain file)
  writes what comes out: every byte is written once. Before, the zip was written
  too, to the same drive as the game; that kept the drive busy all the time and
  made many chunks late. `xbox360_god::Locator` finds the game partition in the
  stream. The package matches iso2god-next's byte for byte, but the icon is Xbox
  Live's (the one inside `default.xex` needs decrypting).
- What the disc zips hold has not been seen by anyone but the user: an `.iso`
  is expected, and the biggest file is taken.
- After changing a dependency in `xenon-forge/Cargo.toml` or a crate there, run
  `export PATH=$PATH:$HOME/.cargo/bin; cd xenon-forge && reindeer buckify`
  (installed with `cargo install --git https://github.com/facebookincubator/reindeer reindeer --locked`).
  It rewrites `third-party/rust/BUCK`. The `xbox360` reindeer platform keeps
  `cfg(target_arch)` dependencies such as `cpufeatures` off the console.
- The console's default receive buffer is 16 KB a connection, which held a
  download to about 115 KB/s (FTP on the home network is not limited by it).
  `setsockopt` for 256 KB got a window of 64 KB (seen with `ss -tin` on the PC
  while connected to Flux's FTP server); it can succeed and give less, says the
  SDK's manual. The fork's std reads back what it got: `boot.log` says so beside
  the free memory ("receive buffers of"). It is 63 KB, and was no more when the
  network was started with 255 KB as every socket's default.
- The window over the round trip is what one connection can do. The PC, 145 ms
  from the Archive's `ia80*` servers, got 290 KB/s a connection with a 32 KB
  buffer, 600 with 64 KB and up to 6 MB/s with no limit. Its `ia60*` servers gave
  80 to 350 KB/s whatever the buffer. So the console needs several connections.
- `xbox360-tls` offers ChaCha20 first: decrypting took under a fifth
  of one thread at 2.8 MB/s. Eight connections reached that, each held by its
  window, so there were then sixteen.
- The Archive's `ia*.us` servers (parts 2, 3 and 5) take AES-256 whenever it is
  offered, which cost four times as much to decrypt, so it is not. Each part is
  on its own server and their speeds differ: `boot.log` names the cipher.
- Part 5's servers gave about 50 KB/s a connection, to the console and to the
  PC alike, and eight connections eight times that. So there may be up to 60, and
  the fork's std allows 128 stream sockets
  (`cfgSockMaxStreamSockets`; closed ones count for a while). The "over N
  connections" in `boot.log` shows how many the console really opened.
- Skyrim (two servers) held 6 MB/s with stalls, then 10.2 to 11.2 MB/s, the port
  all but full, once: a connection was judged slow by its own answer and not the
  usual wait, connections moved to the server quicker to answer, requests were
  long enough that waiting was a tenth of the time (a fourth left 8 MB/s), 24
  began instead of 16, and a limit set by one hiccup was forgotten after 40 s.
  One silence in six minutes took 10 s to get over.
- **Too many connections are far worse than too few.** The console's port is
  100 Mbit, about 11 MB/s. With 60 connections Portal 2 swung between 2 and
  9 MB/s, 20 to 60 of them falling silent at once. At the same minutes the PC, on
  the same line with 64 KB windows, got 35 MB/s over 60 from the same server and
  18 over 32, with no stall: more than three times what the port takes was being
  sent, and thrown away. GTA V's first disc had held 10 MB/s with 32, from a server
  that gave each 350 KB/s. So `parallel::Crowd` starts with 16, adds some while
  under 9.5 MB/s comes and it helps, and has fewer once several fall silent or
  less comes than did before ("connections allowed after N cuts" in `boot.log`).
  Portal 2 then held 8.1 to 9.8 MB/s with 26 to 34 at work, for five minutes with
  none lost, but for one dip to 6.4. Before that it had climbed to 46, and all fell
  silent: once near enough comes, it now goes no higher than that calls for, and
  began at 9.8 MB/s with 28.
- Now and then every connection falls silent for some seconds though there are not
  too many (28 had held 9.8 MB/s for a minute). Flux then had 12 and added one at
  a time, and took two and a half minutes to get 9 again. So a number that did
  well for a while is gone back to 5 s after the silence (`Crowd::proven`), and a
  server left in it is tried again after 20 s. `EVERY=25 OUT=3
  tools/netsim/push.sh 16 60 4` shows it. On the console Portal 2 was then
  downloaded and installed whole in 534 s, at 10.4 MB/s with 31 to 37 connections;
  a silence took 10 s to get over.
- The speed on the screen is measured by `store::Meter` between one word of the
  download and another, over 5 s. The log's lines are over 10 s, in KB of 1024.
- While a download runs, `boot.log` has two lines every 10 s. The first is the
  network: speed, connections at each server, decrypting, late chunks, lost
  connections, and the longest wait for the next chunk. The second is the rest:
  unzipping, waiting for the writer, hashing, writing, keeping its place, idle.
  Read both before changing anything for speed. "Waiting for the writer" near
  nothing means the drive is not what holds it up.
- Threads: connections on hardware threads 4 and 5, unzipping, hashing and
  writing on 3. Drawing (0) and sending frames (2) are left alone.
- Carrying on: every 128 MB of zip, `intake::Journal` keeps the unzipping state
  at a block boundary (`xbox360_zip::Mark`, with its 32 KB window) and the state
  of what writes. Two files take turns, each with a checksum, so one is always
  whole. What was written past the mark is written over. The sink must sync its
  own files before its state is kept.
- A disc's tables are looked for at each mark. Once the last byte any file uses
  is written and over 64 MB of zip is left, the download ends there. The zip's
  checksum cannot be checked then (TLS and TCP still cover what came).
- Portal 2 came at 5 MB/s: 31 connections at one server, which took 2 to 3.5 s
  to begin each answer and then sent 512 KiB in 1 s. Once the download stopped it
  answered in under 0.5 s, so the load was probably Flux's own. So the time to
  the first byte is measured for each server ("after" in `boot.log`), and a
  connection asks for up to four chunks at once, enough that waiting is a fourth
  of its time or less.
- `parallel.rs` holds 160 chunks of 512 KiB (80 MB) at the most, and 16 more for
  second tries. Do not make it much less: 48 was tried and speed fell from 10 to
  6 MB/s, though converting was slowing the drive at the same time.
- Never ask for what there is no room for. Connections were once let wait, full,
  for memory: some 35 stood so, the chunk all waited for came at 100 KB/s, and
  9 MB/s fell to 0.1.
- Fetching anything twice is speed lost, and so is the connection dropped for
  coming second. A small game got 8 MB/s with a fifth of its chunks asked for
  again and room to spare. So a chunk is asked for again only when the window
  would soon fill behind it, or when none are left to start.
- A connection three times slower than usual leaves the rest of its chunk to
  another and is made anew. A server twice as slow as another keeps one
  connection. The last chunks shrink, to 64 KiB where the server answers at once,
  so all finish together.
- `cargo test -p flux-core like_the_console -- --ignored --nocapture` plays the
  console's port with good and slow servers, and servers that wait 2 and 3 s
  before each answer (40 s). 174 MB came at 10 MB/s with no wait, 6 with 2 s and
  4.5 with 3 s, where asking for one chunk at a time gave 8.5, 3.3 and 2.6. Asking
  again earlier near the end was slower. So was asking for several ranges in one
  request (the Archive allows it), as chunks are used in order and the window
  filled. Use it before changing how chunks are shared out.
- All 32 connections there were then once fell silent together, with none to ask again on, and
  it took the 30 s read timeout to get going. A connection now has 10 s to
  answer and 4 s between bytes in an answer. What it did send is kept. It gives
  up after three minutes with nothing at all.
- Before blaming the Archive or the way to it, fetch a public file of the same
  item (`<item>_meta.sqlite`) from the same server on the PC, at the same time.
  This was once blamed on them for a day, wrongly.
- When most connections are lost at once they must not all go to the slowest
  server: one failure used to make Flux forget how fast a server was. Now it does
  only after 12 s of nothing. `boot.log` says why connections were lost
  ("archive: lost:").
- `push.sh` can give its two servers different waits, round trips and a silence
  (see `push.rs`). `TRIP=200 WAIT=100 WAIT_MOST=500` came near the console. It
  was never exact (it gained from more connections less than the console did),
  so try a change on the console too.
- `ORDER=1 tools/netsim/push.sh 16 60 4` runs the downloader through a network
  like the console's, to servers that go on sending whatever is lost. With
  `ORDER=1` what comes after a lost packet is thrown away, which gives the swings
  the console had; that the console does so is a guess. 16 going up got 7 to
  8.6 MB/s where 40 to 60 got 4 to 5.5. Try `TRIP=180`, `RATE=40` and `LOSS=0.003`
  too: with real losses more connections do help. `run.sh` uses Linux's own TCP,
  which backs off by itself and showed none of this. Single runs vary by a tenth
  or more.
- Most items are on two servers (`/metadata/<item>/workable_servers`), and both
  are used. Connections move from the slower to the faster and off a failing
  one. When this was written GTA V's (`g`) had one working server.
- A disc sold as installing (`Install::adds`) is not converted. A disc's file
  list comes too late in the image to pick files out as they stream past (GTA V
  keeps some of its folders' lists at 8.3 GB of 8.4), so `iso::Segments` writes
  the partition with a new file wherever a sector starts with `LIVE`, `PIRS` or
  `CON `. Each content package is then a file of its own, shortened to its
  length and renamed into place; anything else is copied. One that proves to be
  a game as well is converted from those files. A folder install is written this
  way too, and its files copied out.
- Stopping deletes all a download has on the drive. A download that fails, or
  is cut off by the power, is kept to carry on from. What versions before the
  journal left half done (`.zip.NN`, `.vol.NN`) cannot be carried on from, and is
  deleted.
- All this is tested on the PC, against slow, silent, refusing and vanishing
  servers (`parallel::tests::serve`), and in Xenia with a made-up disc, cut off
  and carried on. Portal 2 has been
  downloaded and installed this way on the console; carrying on after a cut has
  not been tried there.
- To run it in Xenia, in a throwaway build point `run` in `archive.rs` at an
  `http.server` on the PC that answers ranges, ignore the socket timeouts' errors,
  and put a `download-queue.txt` and a made-up `archive-account.txt` beside the
  `.xex`. The drive is "Dashboard folder", at `game:\Library`. A download starts
  about 9 s in.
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

## First-run setup

- Shown while `flux.ini` has no `setup=1`. The preview writes that line unless
  `FLUX_PREVIEW_ONLY=setup`.
- The partition is `\Device\Harddisk0\SystemPartition`. `setup::format_partition`
  writes an empty FATX volume only to one of exactly 256 MB with no `XTAF` at its
  start. Keep those guards. On the user's console `launch.ini` was written, and the
  emulator pack and indie update installed whole (every file matched). The
  format has not been run: that console had the partition. Nor has an Original
  Xbox or indie game been seen to start afterwards.
- With Flux as DashLaunch's `Default`, going to "the dashboard" comes back to
  Flux, so the menu names `\SystemRoot\dash.xex` then (`Exit::StockDashboard`,
  as omni360 does).
- A broken build that is the default cannot be replaced over FTP, as Flux is
  what serves it. Setup gives X at startup (`BUT_X`) to the old dashboard only
  where it is free. On the user's console it was XeXMenu's already.

## Trying a build on the console

- With the console's FTP mounted on the PC (the user types the password), copy
  `flux.xex` over, then write `restart` to `remote.txt` beside it. `download`,
  `stop` and `status` work the same way (`remote.rs`). Only the first start of a
  build with `remote.rs`, or one that crashed, needs a hand.
- **The mount shows stale files**: gvfs keeps a folder's listing and reads a
  file only up to the size in it, so `boot.log` seemed to stop growing. Writing
  any file into the folder (`status` to `remote.txt`) makes it look again.
- A test download is stopped afterwards, which deletes it. Do not stop one the
  user started.

## Covers

- A title id is shared by a game's editions (Red Dead Redemption and Undead
  Nightmare), and XboxUnity's top wrap may be the other one. Microsoft's store
  picture says which: `covers::sketch` compares the fronts (same art scored 0.8
  and more on real ones, other art 0.5 and less).
- The store picture is kept in `Covers/Fronts`, and Prism draws it in place of
  the wrap for a cover Flux fetched (`covers::front_of`): it is evenly framed. A
  `.none` there means there is none, or the cover is the user's own.
- omni360 (`dev_assets/omni360`, AGPL, C++) is where this came from. It is a
  reference for features only; none of its code or pictures are in Flux.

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

## Trainers

- A trainer is an XYZEngine DLL XEX (about 68 KB, development-kit keyed) that
  holds a block of JSON about itself. `xbox360-unxex` in the fork takes it out
  without loading the file. `core/assets/trainers.bin` is that of every trainer
  in the pack at one commit (`trainers.url`), with each file's git checksum:
  `python3 tools/gen_trainers.py <folder>` makes it. The trainers themselves are
  third-party programs and are never committed.
- `console/src/trainer.rs` starts one as the last thing before leaving: it is
  copied to `FluxTrainer.xex`, loaded as a system module by DashLaunch
  (`launch.xex` export 2), and its export 2 is called with `0x41554F41` and a bit
  for each cheat. It unloads itself after about 4 s of a title that is not its
  game, and after its game ends. Never unload it from a title: omni360 found that
  hangs the console. All load at 0x91020000, so only one can be at a time.
- The pack's title update numbers are taken to be the console's (the number in
  an update's package name). This is not verified, so a mismatch only warns.
- Xenia has no DashLaunch, so loading a trainer can only be tried on the console,
  where the user has had one working (2026-12-30). The first trainer file
  unpacked in Xenia stalls for 13 s while it translates the decompressor; the
  second is instant.
- `menu/` is loaded just before the trainer and unloads itself 10 s after the
  trainer has gone (not while anything of its own is up in the Guide). Cheats
  and switches come from the trainer's export 6 (count at 0xE4, then 16 bytes
  each: flag, name, switch), as omni360 reads them; the pack's most is 28. It is
  `no_std`, so it takes none of the system process's few thread-local slots, and
  its thread must be in the system process or the game's start ends it.
- `menu/src/guide.rs` points `hud.xex`'s stub for `XuiSceneCreate` at itself
  (as omni360's plugin does), adds a Trainer button to the Home tab, and moves
  the Guide to a page with `XuiSceneNavigateForward` from `GuideMain`. It writes
  each step to `flux-guide.log` beside the dashboard: read that first.
- The page is `menu/src/trainer.xur`, written by `tools/gen_guide_page.py` (XUR
  version 8) and loaded with a `memory://address,size` path. **A page made with
  `XuiCreateObject` is never drawn**: every call succeeds, visuals attach, and
  the screen only dims. Loading a file is what works.
- The Guide's pages paint their background with a vector figure and get their
  A/B hints and clock from somewhere Flux's page does not. Flux's uses the look
  `HUD_Bladedark` for the left panel, `RightPanelShader` for the right, and
  labels with the looks `legend_A` and `legend_B` for the hints. Those put the
  letter on its button only at a width of 160. A button called `legend_a` or
  `btnB` at (147, 639), as their pages have, is not seen.
- From `hud.xex` and XAM: `XM_DESTROY` 10, `XM_INIT` 19, `XM_KEYDOWN` 36 (key
  code first, user at byte 12), `XM_TIMER` 39, `XM_GET_CHECK` 2000,
  `XM_SET_CHECK` 2001, `XM_GET_ITEMCOUNT_ALL` 2012, `XM_GET_SOURCE_TEXT` 2015,
  `XM_SET_SOURCE_TEXT` 2016, `XM_PRESS` 2021.
- To study the Guide: `$flash_hud.xex` is in the system update package
  `dev_assets/SystemUpdate_17559_USB/$SystemUpdate/su20076000_00000000` (an
  STFS package; the XEX is sealed with the retail key, which is not to be
  committed). Its scenes are an XUIZ archive at 0x20000 of the image, and hold
  where everything on a page is. Xenia cannot run it, so work on the Guide can
  only be tried on the console. Loading `hud.xex` or `dash.xex` in Xenia (with
  the header's module flags set to 1) fails, but first logs each import by name,
  which gives XUI's ordinals.
- The Guide can be tried without a game, and photographed. In a throwaway build,
  give the menu a made-up table of cheats, open the Guide with `XamShowGuideUI`
  from a remote command, and have a timer in the module press buttons with
  `XuiProcessInput` (ordinal 841), which takes the same way as the controller.
  While the Guide is up, `Display::system_picture` is the screen with it on:
  852x480, tiled, 864 to a row, bytes R, G, B, A. Call
  `black_in_system_picture` first, then write it to a file. **A log of calls
  that all succeed says nothing about what is drawn**: look at the picture.
  Restart the dashboard afterwards, and check the test module has unloaded
  (90 s) before a game is started.
- On the console a title finds a module only if its XEX flags have
  `EXPORTS_TO_TITLE`, and DashLaunch loads with an extra hold: a module that
  unloads itself first writes 1 to the halfword at 0x40 of its handle, as the
  trainers do. Without that its thread ends and its image stays.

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
  took, each line after the seconds since the start. Read it first. The last
  start's is kept as `boot-previous.log`, so a crash's log survives the restart.
- The kernel's pool ran out at 123 MB with 259 MB of memory free, and Flux went
  black and back to Aurora. All of Rust's memory came from it then. The fork's std
  now takes blocks of 256 KB and more from virtual memory; small ones still come
  from the pool, so "in the pool" in `boot.log` must stay well under that.
- Running out of memory aborts with no panic: the alloc error hook logs
  `out of memory`, and free memory is noted every 10 s while getting games. A
  black screen and then Aurora, with neither line, is some other fault.
  `Platform::note` adds to it from another thread: a synced write waits for all
  else being written to the drive, so the drawing loop must not make one.
- The user's console runs homebrew through Aurora. Ask before writing to it.
  Aurora's FTP has corrupted files, so read back anything uploaded and compare.
- A USB drive can take seconds over a file. Write downloads with `drive::file`
  and read them with `drive::read` or `drive::exists`, so nothing on screen
  waits for the drive.
- On the user's stick a 60 KB picture took 2 to 4 s to read back while others
  were being written. What is fetched to be looked at is shown from memory:
  `drive::keep`, which also writes it, one file at a time.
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
- While starting, `opening.rs` draws the splash from the second core, so that it
  moves while the first thread runs `App::new` and then `App::load`. Textures are
  made on that first thread meanwhile, so the splash draws none. `App::load`
  reads no buttons and moves nothing: the dashboard's own movement is still to be
  seen as the splash leaves.
- Frames are sent from the second core (`sender.rs`), which owns the display and
  the renderer. The main loop makes textures and draws lists, and hands both
  over with `Sender::show`, so what it wants to know about the screen comes back
  from there. The chip draws each frame while the next is sent and prepared
  (`presenter.rs`), so a frame shows when the next is handed over: call
  `Sender::flush` before anything that stops the loop sending more.
- The renderer puts pixel centers at .5 (`PA_SU_VTX_CNTL`). On whole numbers,
  smoothing left samples of the first row and column outside everything drawn,
  showing as a line along the top, and textures were sampled between texels.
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

## Releases and updating itself

- **This repository is public** (`georgewoodall82/flux-dash`). The user made it
  so with the files in `NOTICE.md`'s first table still in it, and wants every
  release to have a zip with `sounds/` and `icons/` in it.
- A release is a `vX.Y.Z` tag. `core/Cargo.toml`'s version and `VERSION` in
  `core/src/upgrade.rs` must both be that version (a test and the workflow check),
  and `CHANGELOG.md` needs a `## [X.Y.Z]` section, which is the release's notes.
  The workflow builds `flux.xex` and publishes it with `flux.xex.sha256` and
  `flux-vX.Y.Z.zip`. The updater needs the first two as they are, loose. See
  `docs/BUILDING.md`.
- The updater asks `api.github.com/repos/<owner>/<name>/releases/latest` once, ten
  seconds after the start (not while a window is open or the setup is up), and
  offers a version newer than `VERSION` that is not `update_skip`. It needs the
  asset `flux.xex` and a checksum (the asset's `digest`, or `flux.xex.sha256`);
  without a checksum it refuses. A download goes to `flux.xex.new`, is checked
  (length, `XEX2`, SHA-256), then `flux.xex` becomes `flux.xex.old` and the new one
  takes its place, read back, and Flux starts `flux.xex` again. Nothing is put in
  place unchecked. B stops it, and `tidy` deletes a leftover `.new`.
- The updater signs in to nothing: it reads the public API and takes each
  asset from its `browser_download_url`. GitHub allows 60 such questions an hour
  from one address.
- Tested on the PC against a made-up GitHub (`upgrade::tests`), and on the
  console (2026-12-30) with a throwaway build that thought it was 0.0.9, asking
  an `http.server` on the PC: it fetched the program and checksum, swapped
  `flux.xex` while running, and restarted into the new one. Not yet seen: the
  download from GitHub itself (TLS, and the redirect to where it keeps files).
  To try it again, build with `VERSION`, `API` and `REPOSITORY` in `upgrade.rs`
  changed, serve `/repos/o/r/releases/latest` and the assets, and never commit
  that.
- The `sha2` the updater uses is listed in `xenon-forge/third-party/rust/Cargo.toml`
  so that reindeer gives it an alias.

## Never publish

- `console/src/scaler_data.rs`, `sounds/` and `icons/` come from Microsoft's and
  FreeStyle Dash's files. They are in this repository, which is public: never
  put them in the fork, or add more such files.
- Anything in `dev_assets/` or `avatar/`: copyrighted files and personal data.
  Copy nothing from them into either repository.
- Downloaded covers, game details and title updates.
