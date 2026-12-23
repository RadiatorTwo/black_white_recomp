**Black & White** (Lionhead, 2001) and its add-on **Creature Isle** as a native program for 64-bit Windows and Linux. Nothing of the game is included: you need your own CD.

## New in 0.2.0

- **Throwing at a high frame rate:** above 100 frames a second a thrown stone got only a part of the hand's speed and fell short, at 480 it flew about a quarter as far as at 60. It now flies about as far at any frame rate, in both games.
- **Smoke at a high frame rate:** above about 255 frames a second no house smoked. Snow on houses, trees and fields could not change above 62; that is corrected too, but has not been seen in the game yet.
- **Smooth leaves:** anti-aliasing now also smooths the edges of leaves and fences. On by default when anti-aliasing is on; the switch is in the F10 menu and in the launcher.
- **Creature's shadow:** seen from far above in a small window, the creature drew dark bands and a square around itself.
- **VSync in fullscreen:** pictures come at more even intervals.
- **Launcher:** the game no longer holds on to the launcher's open handles, among them the graphics driver's. In a sister project this was suspected of causing a blue screen when the game ended.
- **F11** saves the camera's place in `camera.txt` in the game's folder, to show in a report where something looks wrong.

**Update:** unpack the new package over the old folder. The installed game, profiles and settings stay. The first start translates the game again.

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
