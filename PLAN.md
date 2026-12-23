# PLAN — Black & White recompile

## Done

- 2026-12-23: Throwing at a high frame rate (`throw.rs`, both games; CLAUDE.md, "Speed"): a thrown
  stone got only a part of the hand's speed above 100 fps (480 fps: 56 m instead of 201 m). Measured
  with a scripted mouse in both games; not yet tried by hand on the 480 Hz display.
- 2026-12-23: Smoke at a high frame rate: above 255 fps no house smoked (the puffs' age grew by
  `ms * 0.255` cut to a whole number: 0). Also a mist, particles and the snow on objects and fields
  (that one stood still above 62 fps). `timestep.rs`. Main game, village, ~640 fps: 4 steps in 3 s
  before, 765 now, as meant; the houses smoke in the same seconds as at 120 fps. Creature Isle: runs,
  its smoke not looked at; the snow in neither (no snow in the saved game).
  F11 saves the camera's place, `BW_INPUT`'s `camera` goes there (`camera.rs`), for tests.
- 2026-12-23: Anti-aliasing also for what the alpha test cuts out (leaves, fences): multisampling
  smoothed only the triangles' edges. The shader draws as many of a pixel's samples as lie inside
  the cut (`cut` in `d3d.rs`), with Anti-aliasing's 2x/4x/8x; blending and the
  game's reference stay. Setting "Smooth leaves" (default on) in the F10 menu and the launcher. Main game, same scene, hard and new at 8x, new at off/2x/4x; Creature Isle
  at 8x (new only). Speed at 2560x1440, 8x, two runs each by turns: ~712 -> ~706 fps (the main
  thread limits there; the GPU's own load not measured). Open: by eye in motion; not tried on AMD,
  Intel or Linux.

- 2026-12-23: The launcher starts the game without its own handles (from rust_pod_gold 99c4e0c,
  `src/spawn.rs`): std's Command hands down every inheritable one, also the OpenGL driver's, and the
  game kept them until its end. POD's issue #14 (a blue screen when the game ended, only when the
  launcher had started it) is not confirmed as fixed by it, and was never reported here.

- 2026-12-23: From far above in a small window the creature drew four bands and a square of shadow
  around it (seen by the user at 800x600): its 32x32 shadow texture was sampled from our mipmaps,
  where the shadow reaches the empty border, which clamping carries on over the block. The shadow's
  pass reads no mipmaps now (`d3d::draw_land`, `LINEAR_NO_MIPS`). Main game, the same scene before
  and after, GPU and CPU shadows; Creature Isle (same code) not looked at.

- 2026-12-23: The pace with VSync filling the display (a picture each refresh, one kept ready) no
  longer left to the driver (from rust_pod_gold 216d702, POD's issue #22; its other changes are for
  pictures between logic frames, which this game does not have). Ours besides: after the F10 menu
  the driver's queue is let run empty first. Main game, world, 2560x1440 on the 120 Hz second
  display: pictures 7.1-9.6 ms apart -> mostly 8.0-8.7 (120 fps both; before the first pause some spans
  of 2 s still 7.2-9.4, not looked into), from the pace to the swap 6.8 -> 0.2 ms, also after
  two pauses. Not tried: real fullscreen on the 480 Hz main display, Creature Isle.

- 2026-12-23: First release v0.1.0 prepared: README, build workflow for Windows and Linux,
  release notes, the C runtime inside the programs, the test screenshots (`shot/`) no longer in
  the repository. Open: the tag, a run of the packages as built by GitHub, Linux never played.

- 2026-12-23: Moving over the land with a fast mouse (1000-8000 reports a second): the window
  system was asked for every message, so the game's message loop ran on while the mouse moved (up
  to 92 asks in one picture). Now it is asked once a picture, mouse moves are joined, no raw input
  (`user32::State::look`, both games). Confirmed by the user with the real mouse.

- 2026-12-23: The lifter rebuilt (CLAUDE.md, "The lifter"): floating point stays in processor
  registers as floats, compare and jump are one, calls store only what is read later. 800x600, no
  VSync, unlimited, each game alone, same saved game, two runs each by turns: main game 366 -> 710 fps (main
  thread 2.67 -> 1.21 ms a picture), Creature Isle 303 -> 728 fps (3.26 -> 1.34 ms; single runs of
  both gave 650-856 fps, 1.09-1.44 ms). The code
  cache 261 -> 103 MB. Checked: all tests, 1500 random x87 programs against the old lifter (same
  memory), patch 1.20's result file by file, pictures and sound level of both games, the start-up
  videos. Open: by ear; playing longer.
- 2026-12-22: The torches at night no longer flicker (the game shook their light at random every
  30 ms, and its edge was hard; `land::steady_torches`, both games). Main game, the village at
  night, still camera: a spot of the ground stepped 18 times a second, now 0. Creature Isle: same
  code changed, not seen at night.
- 2026-12-22: OpenGL on a thread of its own (`platform/gl_thread.rs`), indirect calls without a
  call to `rt_lookup` (`rt::DIRECT`), `swprintf` in Rust (`crt.rs`). Same saved games, both programs
  at once, 800x600, no VSync, unlimited: main game 258 -> 405 fps (main thread 3.61 -> 2.43 ms a
  picture), Creature Isle 234 -> 308 fps (4.02 -> 3.21 ms). Pace as before: limit 60 with VSync on the
  240 Hz display every picture 4 refreshes apart; Creature Isle with VSync ~170 -> ~215. Checked:
  pictures of both games, the menu, changes of resolution. Open: fullscreen by eye. CLAUDE.md
  "Speed".

- 2026-12-22: Worst frame times. Creature Isle, while a temple grows (3 s on entering the world):
  pictures of 65-77 ms five times a second -> ~22 ms (paths are no longer looked up folder by
  folder on Windows). Main game: sounds started again stopped the main thread for 20 ms
  (pictures of 25-39 ms) -> 5 ms (`lionhead::shorten_fades`). The profiler lists what each long
  picture did (`BW_HITCH` with `BW_SAMPLE`). Open: by ear, that such sounds do not click.

- 2026-12-22: Saving and loading without the long hitch: a save in the world 723 -> 138 ms (a
  second pair 1041 -> 154), the main menu after 2.7 s instead of 5.7 s. The game's files have a
  buffer (`platform/file.rs`), critical sections cost no lock of ours (`platform/cs.rs`).
  Pictures a second in the world as before. Both games: loaded, saved, loaded again. New:
  `BW_HITCH=<ms>`. CLAUDE.md "Speed".

- 2026-12-22: The landscape on the GPU in Creature Isle too (`land::place`: the add-on's
  addresses): the main thread's work a picture 10.0 -> 4.7 ms at the temple, 68 -> 140 fps seen
  from high above; same pictures. Fixed: Creature Isle crashed on entering the world since the new
  recompiler core (5e20cfa): the flag analysis took `repe cmps`/`repne scas` for always setting
  the flags, with ecx 0 they keep the ones before (`tests/flags_live.rs`). The profiler shows the
  main thread's milliseconds a picture, crash reports name the instruction (with BW_SAMPLE).

- 2026-12-21: Speed, step 2: the landscape is drawn by the GPU (`platform/land.rs`): village
  ~130 -> ~175 fps, coast ~173 -> ~268 (800x600, no VSync, unlimited, both ways by turns in one
  run). CLAUDE.md "Speed".

- 2026-12-21: The new frame pace from recomp_kit: refreshes from the display itself, a numbered
  one for each picture, one picture kept ready in fullscreen from 100 Hz on; the setting Display
  pace is gone (menu, launcher). Limit 90 on 240 Hz: 80 -> 90 fps. Open: fullscreen in the world
  by eye, a G-Sync/FreeSync display.

- 2026-12-21: Speed, step 1: the world (800x600, no VSync, unlimited) ~69 -> ~136 fps. The
  recompiler core from recomp_kit (fixed memory base, inlining, flag liveness, x87 cache and
  versions, dense lookups), the turn with a time slice, quick imports keeping the turn, the
  Direct3D draw path without allocations and with a vertex ring, LTO; the profiler works (it
  never sampled before) and shows imports, ntdll, the turn per thread and guest
  instructions. Found: CPUID gave the feature bits in ebx, MMX was never seen by the game.
  CLAUDE.md "Speed".

- 2026-12-19: Creature Isle (the add-on) runs, from its opening scenes into the world, with
  saving and loading: `--creature-isle`, unofficial patch 1.24 (CLAUDE.md, "Creature Isle").
  Launcher: tab Creature Isle (install) and a button that starts it; backups also hold the
  creatures' minds. Open there: a long game, fights, the add-on's later quests.

- 2026-12-19: The CDs' folder `Audio` (the music of the world, citadel and scripts) is
  installed too; it was missing in both games. Games installed before: install again.
  Microsoft ADPCM sounds (`msacm.rs`, the high mountains), a crash before. Code discovery
  misses no function any more that an operand or a word of data names.

- 2026-12-19: After a change of resolution the villagers' feet are whole and the HUD's symbols
  sit in the new corner (`display::set_mode`).

- 2026-12-14: Resolution without a restart: the F10 menu's resolution changes the game's
  screen at once, in menus and in the world. Only the display object's set-up and the 3D
  engine's screen size are called, not the game's SetMode, whose engine shutdown left
  materials without textures (CLAUDE.md). Tested with five switches, menus and world.

- 2026-12-14: Frame display (F12, menu Show FPS, launcher; REG_DWORD `ShowFps`): frames a
  second, mean, longest and 99th percentile frame time, a 4 s graph. Frame pace: every Flip
  waits in `frame_limit::pace` by VSync, Display pace and Max FPS (F10 menu and launcher;
  default VSync at the display's rate) instead of a fixed 60 Hz. The user confirmed that the
  game runs at the right speed in the world above 60 fps.

- 2026-12-13: Mouse wheel zooms (DirectInput's mouse z axis); new profiles get the wheel and
  middle-button bindings (the "mouse has a wheel" flag is set at the mouse's Acquire). Close
  button and Alt+F4 quit the game.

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

## Current state (2026-12-14): the game is playable in the world

`examples/install` or the launcher makes the whole game folder: disc -> patch 1.20
(`setup::patch_120`, its own patchw32.dll recompiled) -> patch 1.42 (from its installer,
`nsis.rs`). The game loads in ~5 s (code cache), takes mouse (with wheel zoom) and keyboard,
and runs from the name login through the creature select into the world, with textures,
shadows and 3D sound. The port's settings (F10 and launcher) cover fullscreen, resolution
(wide natively), colour depth, anti-aliasing, texture filter, VSync, display pace, Max FPS
and the frame display. The registry values changed for the failed 1.20-installer attempt are
restored (HKCU GameVersion 142, GameDir removed); an HKLM GameDir key the user added as admin
may remain.

## Next

0. Speed, state 2026-12-22: the models (0x856d40, 0x84ba90, 0x85ab10, 0x859530)
   and the land are drawn by the GPU, and draws that differ only in texture, addressing or alpha
   test are one GL draw (CLAUDE.md, "Speed"). Main thread a picture at 800x600, each program alone,
   same saved game, before -> after the many textures, the land's multi-draw, 0x859530 and the
   shadow's fix: main game (saved game 14) ~4.4 -> ~4.0 ms, GL draws ~165 -> ~90; Creature Isle
   ~5.2 -> ~4.8 ms, ~278 -> ~110. Checked: pictures cpu/gpu by turns, picking up a tree, resolutions.
   Fixed with it, in the program since the land is on the GPU (11eb843): a creature's shadow on the
   land was drawn from corners of something else (a dark see-through band across the sky and the
   water in Creature Isle).
   Then the shadows (`shadows.rs`, `land::shade`; creatures and hand): their outlines are filled by
   GL, and they lie on the land as a pass of our own, no block is the game's loops' any more. With
   the creature in view, both programs at once, three runs each by turns: main game ~3.5 -> ~3.2 ms,
   Creature Isle ~6.0 -> ~5.7 ms (the runs differ by up to 10%; in the call tree the main game's
   filling, ~5%, and 0x878350, ~3%, are gone).
0b. Speed, next, by the call tree (`BW_SAMPLE=tree`), us a picture, main game's village (~2430 in
   all) / Creature Isle (~3210): 0x877210 ~105 / 0x896330 ~245; environment map
   0x852c40 ~160; 0x840530 ~100; 0x802680 ~100; the shadows' corners 0x850900 ~80; Creature Isle:
   which object is under the mouse, 0x883d50 ~220 (a ray against every triangle of a mesh, needed
   at once: nothing for the GPU), 0x85dc10 ~170, 0x8749a0 ~145, 0x864130 ~140. The rest is spread over
   hundreds of functions: there only better generated code helps. Done 2026-12-23, these numbers
   are from before; since then the biggest are our own DrawIndexedPrimitive (~285 in both) and, far
   behind, 0x883d50, 0x896330 (~65), 0x852c40, 0x840530 (~40). 0x877210 / 0x896330 draw no water:
   they choose each land block's visibility, haze, coast and detail level, nothing for the GPU.
   Worst frame times: what is left is spread out (15-20 ms at 800x600: the game's own turn five
   times a second, zooming out with its new textures and detail levels); the rest of a save,
   ~140 ms, is the game's own code byte by byte.
   Unused since the land has its own queue: `own_draw`, `own_program`, `ONE_TEXTURE` in `d3d.rs`;
   also the front-end recording (`RECORD_MENU`).
1. Keep playing further into the game (later lands, saving and loading, miracles, the
   creature's learning) and fix what breaks.
2. Check in the world that sounds sit right in 3D (`dsound.rs`: rolloff and left/right only,
   no Doppler, no EAX).
3. VSync in fullscreen on the 480 Hz main display (DWM timing path): not tested yet.
4. The detail level (detailidx) as a setting; an icon of the launcher's own.

