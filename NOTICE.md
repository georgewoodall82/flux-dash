# Notice

Flux's own source is under the [MIT licence](LICENSE). These parts of the
repository are not Flux's, and the licence does not cover them.

## Not for publishing

These come from Microsoft's and FreeStyle Dash's files. They are here for
development, on the understanding that **this repository stays private**. Take
them out, and out of the history, before it is made public or any copy is
given away.

| Path | What it is |
| --- | --- |
| `console/src/scaler_data.rs` | Numbers for the display scaler, computed by running a routine out of Microsoft's `dash.xex` (`tools/gen_scaler.py`). Without them the console shows nothing. |
| `icons/` | Card pictures from a FreeStyle Dash 3 skin. Flux draws plain icons of its own without them. |
| `sounds/` | The NXE dashboard's sounds, FreeStyle Dash 3's `btn_focus` and `coverflow`, and the Blades dashboard's in `sounds/blades`. Flux is silent without them. |

The release workflow adds `icons/` and `sounds/` to a release's zip only while
the repository is private.

## Made from other people's data

| Path | Source and terms |
| --- | --- |
| `core/assets/launchbox.bin` | Descriptions and facts from the [LaunchBox Games Database](https://gamesdb.launchbox-app.com/), made by `tools/gen_launchbox.py`. Their terms apply. |
| `core/assets/games.bin`, `updates.bin` | Names, sizes and file names of what the Internet Archive's Xbox 360 collections hold, and which title ids they are for. |
| `core/assets/store.bin`, `tools/title_ids.tsv` | Ratings, dates and makers from Microsoft's catalogue, and title ids matched by name against XboxUnity's. |
| `core/assets/trainers.bin` | What each trainer in the [pack](core/assets/trainers.url) says of itself. The trainers are never in this repository. |
| `core/assets/fonts.bin`, `icons.bin` | Open Sans (Apache-2.0, Steve Matteson) baked into pictures by `tools/gen_assets.py`, and Flux's own icons. |
| `docs/images/` | Pictures of Flux with real games in it. Their box art, backgrounds and descriptions are their publishers', and the NXE one shows the card pictures from `icons/`. |

Flux holds no game, cover, title update or trainer. It downloads them, as you
ask, from the places named in the manual.

## Built on

- [xenon-forge](https://github.com/landaire/xenon-forge) by Lander Brandt, in
  [this fork](https://github.com/georgewoodall82/xenon-forge): MIT or Apache-2.0.
- `xbox360-god` there began as [iso2god-rs](https://github.com/iliazeus/iso2god-rs)
  by Ilia Pozdnyakov (MIT).
- The Marketplace's layout follows [omni360](https://github.com/JustGillin/omni360)'s.
  None of its code or pictures are used.

Flux is not affiliated with or endorsed by Microsoft. Xbox and Xbox 360 are
Microsoft's trademarks.
