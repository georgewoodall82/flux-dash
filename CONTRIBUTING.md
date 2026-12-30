# Contributing

Bug reports and ideas are welcome: use the [issue forms](../../issues/new/choose).
Pull requests are too. For anything big, open an issue first so we can agree
what it should do.

## Before you send a change

- Read [AGENTS.md](AGENTS.md). It holds what is easy to get wrong: what the
  console will and will not do, and why things are as they are.
- `cargo test -p flux-core` and `xenon-forge/bin/buck2 build -m release //console:flux`
  must both pass: a passing test does not show that the console build compiles.
  See [docs/BUILDING.md](docs/BUILDING.md).
- Anything the console must do goes through the `Platform` trait, which the
  console and the preview both implement.
- Change behaviour, change [docs/manual.md](docs/manual.md) with it.
- Match the code around yours. rustfmt is not used here; lines run long.
- Short, plain commit messages.

## Never send

- Games, covers, title updates, trainers, system files or anything of
  Microsoft's. Not as code, not in the history, not in an issue.
- Your `flux.ini` without taking out `ftp_password` and `update_token`.
- A change that makes Flux call a service nobody asked it to, or send anything
  about the user.

## Testing on a console

Xenia cannot show most of what matters here. Say in the pull request what you
tried on real hardware, and what you did not.
