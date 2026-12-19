# kerdr

A fork of [herdr](https://github.com/herdrdev/herdr), the terminal workspace
manager for AI coding agents, with changes that go further than a plugin can.

[![Copier](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/copier-org/copier/master/img/badge/badge-grayscale-inverted-border-orange.json)](https://github.com/karshosphere/template-rs)

kerdr keeps everything herdr does: terminals run in a background server and
survive a detach, every pane is marked working, blocked or idle, and agents
drive it through the CLI and socket API. It reads the same configuration,
plugins and session state as herdr, so the
[herdr docs](https://herdr.dev/docs/) apply unless something below says
otherwise.

## How it differs from herdr

* The command is `kerdr`. It shares configuration, sessions and plugins with
  herdr, so `~/.config/herdr/` and the `HERDR_*` variables still apply. Log
  filters name the new crate: `HERDR_LOG=kerdr=debug`.
* `kerdr update` is turned off, as herdr's update channel would install
  upstream herdr in its place. Build from source, or take a release from this
  repository.
* `kerdr --remote` and `kerdr machine add` look for `kerdr` on the remote
  host and never download herdr there. If the host matches this machine, the
  local binary is copied across; otherwise install kerdr on it first, or point
  `HERDR_REMOTE_BINARY` at a kerdr binary built for it.
* Windows is not built or released, and Windows remote hosts are refused.
* Shell panes keep the prompt on the top line, with each command's output
  below it, newest first, under a line with the time it finished, green if
  it worked and red if it failed, and the command.
  `terminal.pinned_prompt = false` turns it off.



## Setup

### Requirements

* Rust, the version pinned in `rust-toolchain.toml`
* Zig 0.16.0, which builds the vendored libghostty-vt
* A C compiler, `make` and `cargo-nextest`

The dev container (`Dockerfile`) has all of these.

### Build

```bash
$ make build
```

### Run

```bash
$ ./target/debug/kerdr
```

`ctrl+b q` detaches and `kerdr` reattaches. Configuration lives in
`~/.config/herdr/`, shared with herdr.



## Testing

```bash
$ make test             # clippy with warnings as errors, then the tests
$ make format-dry-run   # list files that need formatting
$ make format           # format in place
```



## Release

`make release` builds a binary for each release target (Linux x64 and arm64,
macOS Intel and Apple silicon) into `dist/`, static on Linux. CI works out the
version from the commit messages and publishes a GitHub release on each merge
to `master`. Versions carry on from herdr 0.9.5, the release kerdr was forked
from, so plugins written for herdr keep working. The macOS targets are built
natively on a macOS runner.



## Upstream

herdr is synced into this fork regularly. Changes here are kept small and
separate so each sync stays a short rebase.



## Copier Update

```bash
$ copier update --defaults --answers-file .copier-rs-answers.yml
```

`--defaults` reuses the earlier answers and asks only new questions.



## Licence

Apache 2.0, as herdr is. See [LICENSE](LICENSE).
