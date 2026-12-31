# [yog](https://en.wikipedia.org/wiki/Cthulhu_Mythos_deities#Yog-Sothoth) 🍝 👀

[![CI](https://github.com/fusillicode/dotfiles/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/fusillicode/dotfiles/actions/workflows/ci.yml)
[![Doc](https://github.com/fusillicode/dotfiles/actions/workflows/doc.yml/badge.svg)](https://fusillicode.github.io/dotfiles)
[![Coverage](https://codecov.io/gh/fusillicode/dotfiles/branch/main/graph/badge.svg)](https://codecov.io/gh/fusillicode/dotfiles/tree/main)

> It was an All-in-One and One-in-All of limitless being and self--not merely a thing of one Space-Time continuum, but
> allied to the ultimate animating essence of existence's whole unbounded sweep--the last, utter sweep which has no
> confines and which outreaches fancy and mathematics alike. (cit. Wikipedia)

Bunch of _personal_ command-line utilities built-in [Rust](https://www.rust-lang.org/) because I want to be happy.

> [!IMPORTANT]
> Requirements:

- `cargo-audit`
- `cargo-auditable`
- `cargo-llvm-cov`
- `cargo-machete`
- `cargo-nextest`
- `cargo-sort`
- `cargo-sort-derives`
- `curl`
- `gh`
- `git`
- `hx`
- `nvim`
- `tar`
- `vault`
- `wezterm`
- `zcat`

Managed Cargo and Git developer tools are installed only through the declared `idt` inventory:

```console
idt ~/.dev-tools ~/.local/bin cargo
```

> [!NOTE]
> To install a new release of bins and libs:

```console
cargo run --bin evoke
```

> [!NOTE]
> To run all CI workflow checks:

```console
cargo run --bin evoke -- ci
```

> [!TIP]
> To install a new release of bins and libs compiled in debug mode:

```console
cargo run --bin evoke -- --debug
```

## Dylint for `frs rsl`

Both installs put `cargo-dylint` and the release lint library in `frs-rsl/` beside `frs`.
Rerun `evoke` after changing the lint or the pinned nightly. The target project needs
the same nightly and a current lockfile. Only use `item-qualification` in trusted
projects. Even report mode runs Cargo build scripts and procedural macros.

To run the live tests after installation, run this from `yog` with its pinned toolchain.
The overrides apply only to the test command.

```sh
bundle="$(dirname "$(command -v frs)")/frs-rsl"
toolchain=$(rustup show active-toolchain | cut -d' ' -f1)
lib=$(rustc --crate-name rsl_lints --crate-type cdylib --print=file-names - </dev/null)
PATH="$bundle/bin:$PATH" FRS_RSL_DYLINT_LIB="$bundle/${lib%.*}@$toolchain.${lib##*.}" \
  cargo test --locked -p frs --test rsl_dylint -- --include-ignored
```
