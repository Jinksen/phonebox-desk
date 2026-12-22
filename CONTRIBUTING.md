# Contributing

PhoneBox Desk is an individual build: a personal GNOME companion for one USB PhoneBox
desk. Issues and pull requests are welcome. There is no support commitment and no promise
that a change will be merged.

## Before you change anything

Read [README.md](README.md) and, if you are changing code, [AGENTS.md](AGENTS.md). The
safety rules in both files are not optional:

- talk to the agent only on `127.0.0.1:8765`;
- send phone commands only through `adb -d`;
- do not add a listening socket, a proxy, or a network adb path;
- do not read or print `~/.config/PhoneBox/config.json`.

## Checks

```sh
cargo fmt --check
cargo clippy -- -D warnings
cargo test
python3 -m py_compile companion/bin/*
bash -n companion/*.sh install.sh uninstall.sh
```

Tests must stay offline. Do not run `phonebox-power-sync shutdown` without `--dry-run`,
and do not run `boot`, just to try a change.

GitHub Actions repeats these checks on Fedora 45 for every pull request. A pull request
should be green there before it is merged.

## Pull requests

Keep a change focused. Update the README in the same change when behavior, shortcuts,
endpoints, or external commands change. Write commit subjects in imperative English.
