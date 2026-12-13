# PLAN — Black & White recompile

## Done

- 2026-12-13: Modernisation, step 3: texture filter. Menu row "Texture filter" (F10) and the
  launcher's Display tab: Original, Trilinear, Anisotropic 2x-16x (REG_DWORD `TextureFilter`,
  default 16). Every game texture gets mipmaps at upload; where the game filters linearly,
  GL samples LINEAR_MIPMAP_LINEAR with the chosen anisotropy. Tested into the world at
  1920x1440: distant water and beach calm, no broken textures.

- 2026-12-13: Launcher tab Display: Fullscreen, Resolution, Colour depth, Anti-aliasing, the
  game's F10 settings, written straight into `registry.txt`. Resolution without a restart:
  started (`BW_HOT_SCREEN=1`), crashes in the texture code after the switch (CLAUDE.md).

- 2026-12-13: Modernisation, step 2: 32-bit colour. Menu row "Colour depth" (16/32, default
  32, REG_DWORD `ColourDepth`) gives the game its ScreenD (read at start with ScreenW/H, its
  default 16); DirectDraw offers 16- and 32-bit modes, the screen at 32 bits is X8R8G8B8
  (primary, back buffers, surfaces without a format). Tested into the world at 1280x960x32.

- 2026-12-13: Modernisation, step 1: the port's settings menu (F10, from recomp_kit) with
  Fullscreen, Resolution, Anti-aliasing; the game stands still while it is open. The
  resolution is the game's own screen (BWSetup ScreenW/ScreenH), wide sizes natively wide.
  Open: a change of resolution without restart (crash after SetMode); the detail level
  (detailidx) as a setting.

- 2026-12-13: Launcher (`launcher/`, egui): CD image + patch 1.20 + patch 1.42 chosen or
  found, links to the patches, installation (tested: from the launcher's own folder, RTPatch
  in its child process, runblack.exe of 1.42), backups of registry.txt + Profiles, Play. Own
  look (theme.rs: good/evil light, stone and gold, Cinzel). Open: an icon of its own.

- 2026-12-13: From recomp_kit: MMX lifted (`lift/mmx.rs`, CPUID reports MMX) and waveOut
  into the mixer (`waveout.rs`). Own: 16-bit imul/mul/shld/shrd (QMixer), DirectSound by
  CoCreateInstance, IDirectSound3DListener / IDirectSound3DBuffer. Only the EXE's unreachable
  SSE paths and dead bytes remain unsupported.

- 2026-12-13: Patch 1.42 read straight from its NSIS installer (`nsis.rs`,
  `setup::patch_nsis`); the install example needs only the disc image and the two patch EXEs.
  Same 982 files as before (MD5).

- 2026-11-04: Disc analysis: InstallShield 6 cabs, SafeDisc 2 on both retail EXEs; patch 1.42
  gives an unprotected `runblack.exe`.
- 2026-11-04: Game folder without the installer: `iso.rs`, `iscab.rs`, `setup.rs`,
  `examples/install.rs`. Output `game_files/BlackWhite` (980 files, 491 MB), MD5 of every cab
  file checked.

- 2026-11-04: Recompiler core from rustschweine; `game.rs` loads runblack.exe + 9 DLLs.
  35,025 functions found, all compiled, 97 with unsupported instructions (CLAUDE.md, "The
  code"). `SELFMOD` analysed: only `sub_fc1285` is reachable (stores pitches); the rest,
  with its opcode rewriting, is dead code here.
- 2026-11-04: CPUID without MMX (binkw32, QMixer take plain paths; the EXE's SSE paths need
  family 6); x87 environment instructions. 92 functions left with unsupported instructions,
  none reachable.

- 2026-11-05: Mouse and keyboard reach the game (name login: typing, symbol picker); the
  name login shows after ~5 s instead of 48 s (skipped intro videos are missing for
  GetFileAttributesA too).
- 2026-11-05: Patch 1.20 applied without its installer (`setup::patch_120`, `mscab.rs`,
  `rtpatch.rs`); the game reaches the name login.
- 2026-11-04: Platform layer from rustschweine with general DLL loading; the game runs up
  to its first BeginScene and the audio start (CLAUDE.md, "Platform layer").

## Current state (2026-11-05): name login takes input

`examples/install` makes the whole game folder: disc -> patch 1.20 (`setup::patch_120`, its
own patchw32.dll recompiled) -> patch 1.42 (from its installer, `nsis.rs`). The game loads in ~5 s (code cache) and shows the name login, which takes
mouse and keyboard. The
registry values changed for the failed 1.20-installer attempt are restored (HKCU GameVersion
142, GameDir removed); an HKLM GameDir key the user added as admin may remain.

## Next

1. Keep running the game from the name login on.
2. Audio plays (confirmed by ear 2026-12-13); check later in the game world that sounds sit
   right in 3D (`dsound.rs`: rolloff and left/right only, no Doppler, no EAX).
3. Settings the patch 1.42 Setup.exe writes (resolution, windowed mode).

## Later

- Creature Isle: `CreatureIsle.exe` is SafeDisc 2.51; needs an unprotected EXE or our own
  decryption. Installs to `<TARGETDIR>\CreatureIsle`.
