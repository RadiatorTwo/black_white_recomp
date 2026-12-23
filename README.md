# Black & White in Rust

Black & White (Lionhead, 2001) and its add-on Creature Isle recompiled to native code: your
own copy of the game's EXE is translated to the machine code of your computer when the program
starts, and Windows and DirectX are replaced by Rust code (OpenGL, winit, cpal). Runs on 64-bit
Windows and Linux. You need your own copy of the game; nothing of it is included here.

## Playing

You need:

- an image of your Black & White CD (`.cue` with its `.bin`, or `.bin` / `.iso`)
- the official [patch 1.20](https://www.bwgame.net/downloads/v1-2-patch.130/)
- the unofficial
  [patch 1.42](https://www.bwgame.net/downloads/black-white-unofficial-patch-v1-42.1418/), whose
  program has no SafeDisc copy protection (which does not run on today's Windows)
- a graphics card with OpenGL 3.3

Only the German CDs have been tested so far.

1. Download the [release](https://github.com/RadiatorTwo/black_white_recomp/releases) (`.zip`
   for Windows, `.tar.gz` for Linux) and unpack it into a folder you can write to.
2. Start `bw-launcher`, choose the image and the two patches (put next to the launcher, they are
   found by themselves) and press Play.

The launcher installs the game into `game_files` once; the image and the patches stay as they
are and are not needed after that. The first start translates the game and takes up to half a
minute, later ones a few seconds.

**Creature Isle** has its own tab in the launcher. It needs the main game installed, an image of
its CD and the unofficial
[patch 1.24](https://www.bwgame.net/downloads/black-white-creature-isle-unofficial-patch-v1-24.1459/).

F10 opens the settings in the game (fullscreen, resolution, anti-aliasing, texture filter,
VSync, frame rate limit), F12 shows the frame rate. Everything else is the game's own: mouse and
keyboard.

To update, copy the new version over the old one. Profiles and saved games are in
`game_files/BlackWhite`; the launcher's tab Saves makes backups of them.

## Better than the original

- Any resolution and widescreen, changed while playing; anti-aliasing and texture filtering
- As many pictures a second as your display shows; land, models and shadows are drawn by the
  graphics card
- No stutter with fast mice (the original wanted the mouse at 125 Hz)
- Torches that burn steadily at night

## What does not work

Multiplayer and other network features, speech input, EAX sound effects. The games have not been
played through yet. The Linux build passes its tests, but the game has not been played on it.

If something breaks, open an issue with `black_white.log` (next to the program).

## Building

```text
cargo build --release
cargo build --release --manifest-path launcher/Cargo.toml
```

The launcher starts the `black_white_recomp` next to it or in `target/release` above it. Linux
needs `pkg-config` and `libasound2-dev`.

## License

MIT (the code here). The launcher's font is Cinzel by Natanael Gama, under the SIL Open Font
License 1.1 (`launcher/assets/OFL.txt`). The game and its files belong to their owners and are
not part of this project.
