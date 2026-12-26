# Building Intendo on a Mac

## What it needs

- [rustup](https://www.rust-lang.org/tools/install). The version of Rust is in `rust-toolchain.toml` and is
  installed by itself.
- [Xcode](https://developer.apple.com/xcode/resources/) 26 or newer, opened once, with its macOS parts.
  The app itself runs on macOS 12 and later.
- `cmake`: `brew install cmake`

Point the command line tools at that Xcode:

```sh
xcode-select --install
sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer
sudo xcodebuild -license accept
```

## Build

```sh
cargo run ~/some/project     # for trying a change
./script/bundle-mac -i       # builds Intendo.app and puts it in Applications
```

Don't open this repository in an Intendo that you started with `cargo run`: its rust-analyzer would get
the environment of that build, and both would build everything again and again.

The bundle also downloads Herdr, which keeps the agents running, and checks its signature
(`script/lib/herdr-core.sh`).

Builds are large: 50 GB for the app and as much for the tests. `cargo clean` removes them, and
`target/debug` can be deleted alone.

## Test

```sh
./script/check-crates agent_hub plan_view     # format, clippy and tests of these crates
./script/check-crates --agents                # everything of ours that needs no window, a minute
./script/check-crates --app                   # everything else of ours, builds most of the app
cargo nextest run -p editor                   # one of Zed's crates
```

Use `cargo nextest` for large crates (`cargo install cargo-nextest --locked`). With `cargo test` macOS
runs out of open files. [code-style.md](./code-style.md) says how agents are tried out.

## When it fails

**`unable to find utility "metal"`**: run `xcodebuild -downloadComponent MetalToolchain`. If that fails, run
`xcodebuild -runFirstLaunch` and try again.

**`'dispatch/dispatch.h' file not found`**: the command line tools point at the wrong Xcode, see above. If it
stays, set this and build again after `cargo clean`:

```sh
export BINDGEN_EXTRA_CLANG_ARGS="--sysroot=$(xcrun --show-sdk-path)"
```
