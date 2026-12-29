# Contributing

Bug reports, fixes and ideas are welcome. For anything big, please open an issue first so nobody works in vain.

## Setting up

[Building](README.md#building) in the README covers the tools. You don't need an iPhone for everything:

```sh
cargo run -- --demo clip.hevc                       # play a raw HEVC file in the window
cargo run --example render -- out-folder clip.hevc  # draw every state of the window to PNG files
cargo run -- doctor                                 # try a real phone and print each step
```

Make a clip of the right shape with FFmpeg:

```sh
ffmpeg -f lavfi -i testsrc2=size=1180x2556:rate=60 -t 5 -c:v libx265 -pix_fmt yuv420p -f hevc clip.hevc
```

Before sending a change:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

## Finding your way around

| Where | What |
| --- | --- |
| `src/session.rs` | Keeps a phone connected and mirrored on its own thread. The window only talks to this. |
| `src/device/` | Everything the phone understands: `usb` and `wifi` connect, `image` installs the developer image, `stream` receives, `input` touches and types, `controls` turns the phone and changes its appearance |
| `src/media/` | From network packets to pictures and sound: `rtp`, `hevc`, `video`, `audio` |
| `src/ui/` | The window: `layout` does the geometry, `render` and `phone.wgsl` draw, `panel` is the toolbar, `settings` the settings |
| `packaging/` | Installers and packages |

Video goes from the network to the decoder to the screen without waiting for anything else. Please keep it that way: no
locks held across slow work, and no queue that can grow.

## Releasing

Every push to `main` updates the "Latest build" release by itself. For a numbered version:

1. Set the version in `Cargo.toml` and `packaging/arch/PKGBUILD`, and date it in `CHANGELOG.md`.
2. Tag that commit, for example `v0.1.0`, and push the tag.
3. The build workflow makes a draft release with all packages. Try them, then publish it.
