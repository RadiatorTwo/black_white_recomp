The first release: **Black & White** (Lionhead, 2001) and its add-on **Creature Isle** as a native program for 64-bit Windows and Linux. Your own copy of the game's program is translated to the machine code of your computer when it starts; Windows and DirectX are replaced by Rust code (OpenGL, winit, cpal). Nothing of the game is included: you need your own CD.

## Getting started

1. Unpack the package for your system into a folder you can write to (not `Program Files`).
2. Make an image of your CD (`.cue` with its `.bin`, or `.bin` / `.iso`).
3. Download the two patches the game needs. The launcher has the links: the official 1.20 and the unofficial 1.42, whose program runs without the CD's copy protection.
4. Start `bw-launcher`, choose the three files and press **Play**. Files next to the launcher are found by themselves.

Creature Isle has its own tab: the image of its CD and the unofficial patch 1.24. It needs the main game installed.

The first start translates the game and takes up to half a minute; later starts take a few seconds.

## Better than the original

- **Any resolution and widescreen**, changed while playing, with anti-aliasing and anisotropic texture filtering.
- **Smooth:** as many pictures a second as your display shows. Land, models and shadows are drawn by the graphics card.
- **Fast mice work:** the original stuttered while moving over the land unless the mouse was set to 125 Hz.
- **Steady torches at night** instead of flickering ones.
- **Launcher** with installation, display settings and backups of profiles, saved games and creatures.

**F10** opens the settings in the game, **F12** shows the frame rate.

## Known limits

- Only the **German CDs** of both games have been tested. Other languages may or may not install.
- The games have not been played through yet. Please report what breaks, with `black_white.log` from the program's folder.
- The Linux build passes its automatic tests, but the game has not been played on it.
- No multiplayer and no other network features, no speech input, no EAX sound effects.
- Mouse and keyboard only.
