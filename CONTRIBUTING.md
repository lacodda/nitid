# Contributing to nitid

## Building


```
cargo build --release
cargo run --release
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

Requires Rust 1.95 or newer — the version `egui-wgpu` needs, and the first that
builds against wgpu 30.

One tool beyond cargo is required: **NASM**, which `rav1d` needs to assemble
the AV1 decoder's kernels — without it the build fails rather than falling back
to something slower. `winget install NASM.NASM`, `scoop install nasm`, or your
platform's package manager.

## The gate

`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` is
what CI runs on Windows. CI runs the same lint on Linux too, where every
`cfg(windows)` is false and code reached only from behind one is dead:

```
bash tools/check-linux.sh
```

lints for the Linux target from Windows - it needs
`rustup target add x86_64-unknown-linux-gnu` and
`rustup component add llvm-tools`, and says so if either is missing. With both
green, a green terminal here means a green pull request.

On Windows the tests also draw the window and compare it with the pictures in
[`tests/looks`](https://github.com/lacodda/nitid/tree/main/tests/looks). A
change to the interface that was meant changes them:

```
NITID_BLESS=1 cargo test --lib looks
```

draws them again. Look at them before the commit - that is what they are for.

## Releasing

`furca release run` does all of it from [`release.toml`](https://github.com/lacodda/nitid/blob/main/release.toml):
the bump, the changelog's section, the commit, the wait for CI, the tag. The tag
starts `release.yml`, which drafts the release, installs it on two clean
machines - from nothing, and over the release before by that release's own
updater - and only then publishes it. See
[ADR 0048](https://github.com/lacodda/nitid/blob/main/docs/adr/0048-a-release-is-rehearsed-by-its-workflow-and-then-published.md).

## Architecture decisions

Anything that would be asked about again later is written down in
[`docs/adr/`](https://github.com/lacodda/nitid/tree/main/docs/adr) as a short
Context / Decision / Consequences note, in the same commit as the change.

## Commits

Conventional Commits, English, no trailers. Breaking changes are declared in the
commit footer - see
[ADR 0006](https://github.com/lacodda/nitid/blob/main/docs/adr/0006-breaking-changes-come-from-commit-footers.md).
