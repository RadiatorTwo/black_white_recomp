# CLAUDE.md — Black & White in Rust

Hand-over for future sessions. What is done and what is open: **PLAN.md** (keep it current).

## Goal (the user's)

A native port of Black & White (Lionhead 2001, German PC version) in Rust, built like the
user's earlier ports `C:\!Code2\future_rust_cop` and `C:\!Code2\rustschweine`: the game's own
x86 code is recompiled with Cranelift when the game starts, and the Windows/DirectX functions
it calls are implemented in Rust. The main game and the add-on (Insel der Kreaturen /
Creature Isle, below).

Only code is ever shared; players supply their own game files. **Never commit anything
derived from the EXE or DLLs** (translated code, extracted data). `game_files/`, the CD
images, the patch EXEs and `Patch*/` are git-ignored.

## The user

- Speaks German; explain in plain words, give a recommendation, not a survey.
- Confirm before anything outward-facing or destructive (pushing, deleting).
- No AI attribution lines in commits.
- What can be switched is a setting in the F10 menu and in the launcher, always both. Never a new
  environment variable; for tests a parameter of the program (`config::arg`, `--name=value`).

## The game files

In the project root (user's copies):
- `Black & White (Germany).bin/.cue`: main game, one MODE1/2352 data track, ISO 9660 + Joliet.
- `Black & White - Insel der Kreaturen (Germany).bin/.cue`: the add-on, same layout.
- `black_white_patch_v1_20.exe`: official patch 1.20, RTPatch (its EXE still SafeDisc); its
  new files are needed, applied by `setup::patch_120`.
- `black_white_patch_v1_42.exe`: unofficial patch (Handsome Matt, bwfiles.com, 2019), an NSIS
  3.04 installer of 18 files (`src/nsis.rs` reads them; the user's own install of it is in
  `Patch1.42/`, identical). Its `runblack.exe` has no SafeDisc.

- `BWCIFanPatchInstaller.exe`: unofficial patch 1.24 for the add-on (bwgame.net, NSIS): its
  `CreatureIsle.exe` (9,165,824 bytes) has no SafeDisc. 1.20 and 1.42 are the main game's only.

Both discs hold InstallShield 6 cabinets (`DATA1.HDR`, `DATA1.CAB`, `DATA2.CAB`), not loose
files. The retail `runblack.exe` (SafeDisc 2.10.030) and `CreatureIsle.exe` (SafeDisc 2.51.020)
have encrypted `.text`/`.data`, so they cannot be recompiled; SafeDisc also does not run on
modern Windows.

The recompile target: `game_files/BlackWhite/runblack.exe` from patch 1.42 (8,663,040 bytes,
base 0x400000, entry 0x3CA49F; sections `.text .rdata .data .data1 SELFMOD .rsrc`; the
`SELFMOD` section suggests self-modifying code). Imports WSOCK32, KERNEL32, USER32, GDI32,
comdlg32, ADVAPI32, SHELL32, DDRAW, DINPUT, WINMM, DSETUP, IMM32, ole32, COMCTL32 and the
game's DLLs IFC22, LHLogR, LHaudiodllR, LHMultiplayerR, LHDialogLib, wearasr, binkw32; loads
`Plug Ins/LanguageR.dll` and `Plug Ins/ScriptLibraryR.dll`.

## How it works

- `src/iso.rs`: CD images (from future_rust_cop), plus `read_range` for parts of a file.
- `src/iscab.rs`: InstallShield 6 header (file table, file groups) and file data (chunks of
  `[u16 length][raw deflate]`), MD5-checked. Offsets are documented in the code.
- `src/setup.rs`: `install` puts every file of the groups below `<TARGETDIR>` where the
  setup would (files beside the cabs come from the disc); `patch_120` applies the official
  patch 1.20 without its installer (below); `patch_nsis` puts the files of the patch 1.42
  installer over it (`src/nsis.rs`: NSIS 3, ANSI, zlib; the files after a SetOutPath to the
  install folder, not to `$PLUGINSDIR`), `overlay` a folder of them.
- Patch 1.20 (needed: patch 1.42 expects it, e.g. `Scripts\InfoScriptMultiplayer2.txt`):
  `black_white_patch_v1_20.exe` is an InstallShield "Package for the Web": an EXE with an
  MS cabinet (`src/mscab.rs`, MSZIP) holding `Disk1` of an InstallShield 6 setup (`iscab`).
  Its groups below `<TARGETDIR>` are copied (InfoScriptPatch2.txt, LHLogR.dll); its
  `BWPatch-V100-V102.rtp` is applied by its own `patchw32.dll`, recompiled and run by
  `src/rtpatch.rs` (`platform::run_library`; a host `_chkstk`, `crt::chkstk`, because that
  one returns with `jmp eax`) in a child process of the same program (`CHILD_ARG`): RTPatch
  ends by raising an exception for its own SEH handler, which our runtime cannot catch.
  Success is read from RTPatch's messages (`user32::PRINT_FORMATTED`). The real installer
  failed (BW_NOT_INSTALLED although GameDir/GameVersion were in HKCU) and is not needed.
- `cargo run --release --example install -- [image] [patch 1.20 exe] [patch 1.42] [out]`
  (defaults: main disc, `black_white_patch_v1_20.exe`, `black_white_patch_v1_42.exe` (or a
  folder of its files), `game_files/BlackWhite`; `-` skips a patch): 986 files from the disc, 23 RTPatch patches, 18 files of 1.42, ~5 s.
- `launcher/` (2026-12-13; its own workspace, egui 0.38 + rfd, after recomp_kit's launcher but
  standalone: this project has no `win32` crate): the player chooses the CD image (.cue, whose
  FILE is read, or .bin/.iso) and the two patches (1.42 also as a folder); found by name next to
  it, above it and in the current folder; links to the patches on bwgame.net. Installs into
  `game_files/BlackWhite` next to it (or the current folder's, as the kit's `root`), the same
  steps as `examples/install`; installed = runblack.exe of 8,663,040 bytes. Its `main` calls
  `rtpatch::child_if_asked` first (RTPatch runs in a child of the launcher). Play starts
  `black_white_recomp[.exe]` next to it or in a `target/release` above it, with the game folder
  (`src/spawn.rs`, never std's Command: that hands the OpenGL driver's handles down to the game).
  Backups (`backups/`): `registry.txt` and `Profiles/` (saved games, creatures). Look in
  `theme.rs` (Cinzel, OFL, `assets/`); English texts. `launcher.cfg` next to it.
  `cargo build --release --manifest-path launcher/Cargo.toml`, `cargo test` there.
- Releases (2026-12-23, `.github/workflows/build.yml`, after the other ports'): a tag `v*` tests and
  builds Windows and Linux and makes a **draft** release with `dist/release-notes.md` (write it anew
  for each version; the version stands in both Cargo.toml); published by hand. "Run workflow" builds
  the packages without a release. Never ship a local build: it holds paths with the user's name.
  `.cargo/config.toml` puts the C runtime into the programs (else VCRUNTIME140.dll is needed).
- `src/game.rs`: loads `runblack.exe` and the DLLs (`DLLS`: each at its own base, moved by
  its relocations) as one image; seeds are the entries and the DLLs' exports. `SELFMOD` is
  marked as code (see below).
- Core: `image.rs`, `discover.rs` from rustschweine (2026-11-04, with B&W's discovery fixes
  below); `lift.rs`, `lift/x87.rs`, `lift/mmx.rs`, `rt.rs`, `jit.rs`, `smc.rs`, `config.rs` from
  recomp_kit (2026-12-21, its speed work: guest memory at `rt::FIXED_BASE` (base a constant,
  `platform::reserve_memory` before compiling, in the cache key), hook index in the stub,
  dense `rt_lookup`, small functions inlined, flags only where read, rep movs/stos as loops,
  x87 registers cached; see recomp_kit's GUIDE 8a and LESSONS). Since 2026-12-23 the lifter itself
  is ours, no longer the kit's (`lift.rs`, `lift/flow.rs`, `lift/x87.rs`; "The lifter" below).
  B&W's own in
  them: 16-bit `mul`/`imul r16` and `shld`/`shrd r16` (QMixer, `tests/word.rs`); leaf
  functions without loops up to 40 instructions are inlined too (`INLINE_LEAF_MAX`, the C
  runtime's `_ftol` 0x7a1400; an unsupported instruction in it stays the callee's
  `rt_unimpl` call). `config::env("X")` reads `BW_X` (or `--x`): `BW_COUNT=<file>` (calls per
  function and second), `BW_NO_MMX`, `BW_FLAGS_ALL`, `BW_NO_INLINE`, `BW_NO_LEAF_INLINE`,
  `BW_DUMP=<hex>` (a function's machine code with guest addresses; no code cache),
  `BW_DUMP_CLIF`. A switch read at lifting time is not in the cache key: delete
  `compiled.bin` between A/B runs. `jit::Stats::incomplete` lists the functions with
  unsupported instructions. Tests from the kit: `inline`, `string`, `flags_live`,
  `x87_cache`, `x87_fall`, `x87_loops`, `eflags`, `cpuid`, `write_watch`, `rdtsc`, `alias`.
- `src/platform/` (from rustschweine, 2026-11-04) and `src/main.rs`: see below.
- Start window (2026-12-13, `src/splash.rs`, from recomp_kit's win32 crate, Windows only): a
  release build has no console (`windows_subsystem`); a small Win32 window shows what happens
  with a bar (finding, lifting and compiling with counts from `jit::on_progress`, every 256
  functions; weights in `main.rs` `compile_progress`) until the game's window opens (`window.rs` `create` closes it), or
  why it cannot start (missing game folder, a panic before then) with a Close button. Messages
  go to the console it was started from, else to `black_white.log` next to the program.
  `BW_BATCH=1`: no start window. `BW_BACKGROUND=1` (test runs, from recomp_kit's
  `--background`): no start window, the game's window on a monitor other than the main one,
  centred, not activated and never fullscreen (a window of that monitor's size instead;
  Alt+Enter and the menu's Fullscreen do nothing), so the user can keep working.

## The code (2026-11-04)

`cargo run --release --example functions -- game_files/BlackWhite [--missing] [--gaps]`:
34,048 functions, 36,123 entries, all compiled; 21 (all in the EXE) contain instructions the
lifter lacks, none on a path that runs:
- MMX is lifted (`lift/mmx.rs` from recomp_kit 2026-12-13, all of MMX plus SSE's integer
  instructions on MMX registers, `tests/mmx.rs` against the host CPU) and `rt_cpuid` reports
  a Pentium MMX (family 5, edx bit 23): binkw32 and QMixer take their MMX paths. Until
  2026-12-20 `rt_cpuid` wrote the registers in the wrong order (`Cpu::r` is eax, ecx, edx,
  ebx): the feature bits went to ebx, so no code ever saw MMX (fixed with the kit's core,
  `tests/cpuid.rs`). The EXE uses no MMX itself (its `test ..., 800000h` are object flags).
  QMixer's plain mixing also has 16-bit `imul r16` / `mul r16` and `shld`/`shrd r16`
  (lifted, `tests/word.rs`).
- The EXE (0x7a1400-0x7aca00 and 0x8a25d0-0x8a30a0): SSE, plus `fcmovnb` and
  `ldmxcsr`/`stmxcsr` there. The Intel maths library's dispatcher (0x8a2610, result in
  [0xfac840]) picks them only for family 6/15 with SSE; family 5 gets the Pentium path.
- `mov [eax], es` / `fs` / 16-bit addressing (0x424734, 0x465fe8, 0x4a4a4a, 0x7d1a47,
  0x102495e0): data decoded as code, never run.
If one of them runs after all, the generated code reports the unsupported instruction.
`fnstenv`/`fldenv`/`fnsave`/`frstor` (the C runtime's maths error paths, 0x7c7c12,
0x7d3bf3, and the same in binkw32 and LHaudiodllR) go to `rt_x87` (`tests/x87env.rs`).

`SELFMOD` (0xfc1000, 0xbed bytes, a read/write section) is hand-written assembler: 11
functions (prologues at 0xfc1144, 0xfc120c, 0xfc1225, 0xfc1285, 0xfc12f4, 0xfc145d, 0xfc17a8,
0xfc1a16, 0xfc1a47, 0xfc1a74, 0xfc1b37): pixel converters, span and line drawing. They rewrite
themselves: 0xfc1225 and 0xfc1285 store pitches and strides into immediates and
displacements (`smc.rs` reads those from guest memory), and the line drawer 0xfc1b37 writes
opcode bytes: `mov byte [0xfc1ba5], 47h/4Fh` (and 0xfc1be1) turns a placeholder byte (0x00 in
the file) into `inc edi` / `dec edi` (the only opcode writes: a scan of the raw bytes of
SELFMOD and .text).
Only `sub_fc1285` is reachable: .text calls it at 0x7dda5b and 0x7de610 (it only stores the
pitch into the others' code). No other function is referenced anywhere: no relative call or
jump, no 32-bit address in any section (the EXE's export table, 13 ordinals named
`Black.exe`, has every address 0: emptied, probably by the SafeDisc removal). So the rest is
dead code here, and the rewritten-instruction variants of future_rust_cop are not needed. If
one of them ever runs, it shows as a call to an unknown address (0xfc1b37 is no entry).
Discovery still decodes some of the dead code from its "code address in data" rule, hence the
warnings for fields 0xfc1776 and 0xfc1bcf (harmless).

## The lifter (2026-12-23)

`lift::flow::Analysis` looks at the whole program first, then each function is lifted:
- Both games run ~99.8% of their time under control word 0x07f (24 bits, to nearest). So each
  function has two copies of its code: the near one computes with real f32 values, the general one
  with doubles under any control word (53/64 bits to nearest inline, else `rt_fpu_round`). The near
  one tests the control word only where it matters and goes to the same instruction of the general
  one (`deopt`; nothing may be changed before it), which returns at loop heads. One deliberate
  difference: a sum beyond FLT_MAX is infinite at once.
- An x87 register has a fixed place relative to TOP at the entry (`Known`: depth, which are floats,
  control word tested). Where paths meet with different states, a block between them converts
  (`edge`, `way`, `conform`): `flow` being wrong costs speed, not correctness.
- What must be right is the liveness (`live`): flags, x87 condition codes and registers over calls
  and returns; only what is read later is stored. Assumed: no flags pass a call through a pointer,
  and ecx is no return value unless a direct caller reads it. `examples/flow <game folder>` lists
  every place that seems to break this (both games 2026-12-23: only data decoded as code and shifts).
- A compare and its jump are one (`Last`, `truth`: also `fcomp; fnstsw ax; test ah`); `_ftol` is made
  in place (`flow::is_ftol`).
- `BW_NO_NEAR24=1`: starts in the general code. `X87_CACHE` off is the reference for the tests
  (`tests/x87_float.rs`: random programs; `ftol.rs`, `conditions.rs`). `smc.variants` (rewritten
  opcodes) is not supported any more. A change in the lifter: run the tests, `examples/install` into
  a folder of its own (the patch 1.20 runs through it too; compare the files), then both games.

## Creature Isle (2026-12-19)

`black_white_recomp --creature-isle [game folder]` (or the folder `CreatureIsle` itself). A
program of its own, the same source compiled again, with its own copies of the DLLs (binkw32 is
the main game's), installed by `setup::install_isle` (`examples/install -- --creature-isle`)
into `CreatureIsle` below the main game's folder, which it needs.
- `game::Title` tells which one runs (`platform::title`); `platform::exe_dir` is the program's
  folder and current folder, `game_dir` stays the main game's root (registry.txt is shared; the
  add-on's profiles are its own, `ProfilesCI`, copied from the main game's).
- Addresses inside the EXE that we use: `platform/fixed.rs`, one table a program. The add-on's
  were found by code shape (bytes compared, addresses left out; each match unique). A new fixed
  address always needs both.
- It finds the main game's files by code put before CreateFileA and GetFileAttributesA in the
  import tables of the EXE, LHaudiodllR and ScriptLibraryR (0x8cd0d0, 0x1011f5b0, 0x10622220):
  a name missing in its own folder is tried as `..\name`. That code returns with `jmp edx`, so
  `platform::hooks` leaves it out and `kernel32::in_main_game` does the same.
- It starts only with the main game's uninstall entry (value LogFile, `advapi32.rs`),
  `..\runblack.exe` and `..\Data\AllMeshes.g3d`; its setup makes the empty folder
  `Scripts\CreatureMind`, without which it crashes when it saves the creature.
- Its EXE (SafeDisc removed by dumping) has every section marked as data (`image.rs` takes the
  entry's section as code) and imports WSOCK32 and DSETUP by name (`winsock::NAMES`).

## Platform layer (`src/platform/`)

Taken from rustschweine (not future_rust_cop: Black & White uses DirectDraw 7 + Direct3D 7
like Hogs of War, whose `d3d.rs` draws a Direct3D 7 HAL device with OpenGL; Future Cop has
Glide and a software renderer). Hogs-only modules are gone (ground, objects, dplay) or
stubs for now (`fps.rs`: original pacing, `wide.rs`: no widescreen, `dialog/extend.rs`:
no own settings). Env variables are `BW_*` (`BW_TRACE_API=1`, `BW_TRACE_REG=1`, ...).

- Modules (`mod.rs`): every DLL of `game::DLLS` is a `Module`; imports between the EXE and
  the DLLs are bound to the DLLs' exports (by name or `#ordinal`), the rest to our functions
  (`find_import`). The DllMains of the DLLs the EXE imports run before its entry, each after
  the DLLs it imports; LoadLibraryA runs the others' (`kernel32.rs`). Not recompiled:
  LHDialogLib.dll (debug MFC; `lionhead.rs` does its two `LHEditBox` functions, which only
  report themselves) and the system DLLs in the game folder.
- Paths: the game sees itself installed in `C:\Black & White` (`INSTALL_DIR`); every path
  maps into the game folder (`host_path`). Registry (`advapi32.rs`): GameDir in
  `HKLM\Software\Lionhead Studios Ltd\Black & White` as the installer writes it (SETUP.INX);
  the game and LHLogR keep the rest under HKCU (`registry.txt` in the game folder).
- Guest memory: the DLLs at 0x10000000-0x10800000 (binkw32 moved there: it wants 0x30000000,
  inside the guest heap 0x20000000-0x70000000), QMixer at 0x18000000.
- Added for Black & White: KERNEL32 (`MORE_IMPORTS`: version, find files, folders, time,
  memory status, ini files, file mappings as copies, ...), USER32 (`MORE_IMPORTS`: strings,
  key names, display settings, capture, ...), `winsock.rs` (no network: sockets fail),
  `small.rs` (IMM32, COMCTL32, SHELL32, VERSION), DSETUP's DirectXSetupGetVersion (7.0a),
  DirectDraw caps with DDCAPS_3D (the game insists), GetObjectA of DIB sections (their bits
  in guest memory), `xlat` in the lifter (the C runtime's maths dispatcher).
- Discovery: jump tables count as data (a candidate inside the table before 0x54a180 hid that
  function).
- Discovery fix: the code addresses in the operands of what a candidate decoded are taken
  before the next candidate (a word of data pointing into a function came first otherwise:
  the atexit callback 0x6806d0).
- Discovery fix (2026-12-13): words in data sections and operands of decoded code are taken
  until they give nothing new, loose words in the code sections only then (the word
  0x6f9fe8 in .text claimed bytes of 0x6f9f50, a script function only an operand of
  0x7000a7 names: "call to unknown address" on entering the world). 34,081 functions now
  (317 fewer: wrong candidates of that kind).
- Discovery fix (2026-12-13, later): words of one module pointing into another (binkw32's
  data holds the number 0x6f997c, ScriptLibraryR's data the real 0x7000a7) come after the
  module's own words and operands, and only where a straight decode from the last known
  instruction before them lands on them (`in_step`). 0x6f997c, two bytes into an instruction,
  hid 0x6f97b0 (crash after "Skip straight to the Creature select"). 34,048 functions.
  `examples/functions --list` prints every function's start and end, to compare versions.

Test path (2026-12-21, the Test profile has a saved game): `BW_WINDOW=800x600
BW_INPUT="12000:text@Test 14000:Enter 30000:Enter 34000:Enter 40000:Enter 58000:move@400,180
60000:click@400,180"` (name, intro skipped, the main menu's first button "Spiel fortsetzen";
in the world by ~75 s). Click positions are the game's screen pixels: with BW_WINDOW the
screen is that size. Without the save (a new profile), the old path: `58000:move@261,280
60000:click@261,280 62000:move@250,414 63000:click@250,414` ("Skip straight to the Creature
select", OK). Scripted keys also send the WM_CHAR a real key brings:
the name entry takes Enter only as WM_CHAR 13. Saving the snapshot needs GetDateFormatW.
"Start the game normally" (OK only) plays the intro scene of the world.

- Discovery fixes (2026-12-19, found with the add-on): (1) words where no function can start
  (`at_start`: aligned to 16, after padding or a ret) come last: the string "exp" is 0x707865.
  (2) `lea ecx,[ecx+0]` (8D 49 00), padding beside jump tables, reads as the entry 0x498Dxx.
  (3) An aligned address after padding that an operand or data names is always an entry, even in
  bytes other code claims (`surely_start`): one too many does no harm, a missing one ends the
  game. The main game missed 8 such functions too (0x6eff50, a script function). 34,037
  functions, the add-on 34,223.

Textures (2026-12-13): the game makes its compressed textures as FOURCC surfaces (DXT1, DXT3;
0x87f6d0), copies the blocks into them (as many bytes as Lock's linear size says) and blits
them into ARGB4444 or 565 textures: `ddraw.rs` keeps DXT surfaces as blocks (Lock reports
DDSD_LINEARSIZE) and decompresses on such a blit (`dxt.rs`, `pack`). Without that all models
(stones, trees) were black. State blocks (Begin/End/Apply/Capture/Create/DeleteStateBlock) are
recorded in `d3d.rs` (the game makes some per render mode). QueryInterface for
IDirect3DTexture2 is refused: the game only releases it (0x85e04f). Tools: `BW_DD_WATCH=<surface>`
logs what is done to a surface with the caller; `BW_D3D_LOG=all BW_D3D_LOG_AT=<ms>` logs the
draws, clears and DirectDraw blits of 300 ms (`BW_D3D_LOG_MS`; with screen box, stage and
fog states). A stage without a texture passes the diffuse colour on (as Wine does): the
cut-scene fade quad (black, alpha 0, alpha op SELECTARG1 texture, no texture) made the
picture black after "Skip straight to the Creature select" while it counted as white.
D3DTSS_ADDRESS (12) sets ADDRESSU and ADDRESSV: the creatures' shadows (32x32 textures made
every frame, UVs beyond 0..1) set CLAMP with it and were tiled over the ground before; `BW_D3D_DUMP=<folder>` writes every
texture upload as PNG (alpha 0 magenta).

How far it runs (2026-11-05): the start-up videos play (Bink), the game loads in ~5 s and
shows the name login ("Bitte gib deinen Namen ..."), which takes mouse and keyboard. Input:
window messages, GetAsyncKeyState and GetCursorPos (client area = screen). The mouse wheel
only through DirectInput: the game's window procedure ignores WM_MOUSEWHEEL (0x20a goes to its
default case, table 0x7dc894); in play, 0x7e4810 reads the system mouse's DIMOUSESTATE and
adds lZ to the zoom counter 0xe85300 (callers 0x44f9e8, 0x4528a3, 0x54d858, 0x5f8efd,
0x5f95dc; not in the menus or the creature select). `dinput.rs` reports the wheel's turns
there (120 a notch, `user32::take_wheel`; turns unread for 0.5 s are dropped). `BW_INPUT`
takes `wheel@<notches>`. The game empties its message queue once a picture (0x7db940, from the Flip
0x7de090: PeekMessageA until it finds nothing) and posts two messages to itself (0x8007) each time;
the window system is asked once in such a round (`State::look`), waiting mouse moves are joined, and
there is no raw input (2026-12-23). Asked for every message, a mouse with 1000-8000 reports a second
kept the round going (up to 92 asks and 20 ms in one picture: moving over the land stuttered; the old
advice for the original was a mouse at 125 Hz). `BW_INPUT` does not show this: posted WM_MOUSEMOVE
does. The camera shaking for 0.4 s while pulling the land is the game's own (0x821050, from 0x45a960:
the edge of the area the story allows). Key bindings live per profile in HKCU `...\LHMultiplayer\Profiles\<name>`
(`Key <n> Primary`, `Primary Mod`, `Mouse Button`; loaded by 0x4713d0 through LHMultiplayerR's
LHNetGetCurrentProfileUlong, LHLogR's RegEnumValueA). A profile without them gets the defaults
of 0x46f890, whose wheel and middle-button bindings depend on the "mouse has a wheel" flag
0xe85248 that only 0x7e4810 sets: `dinput.rs` sets it at the mouse's Acquire (new profiles had
no wheel zoom before; the game's own "reset" gave it once the wheel had turned). The main window (`user32` `main`, input target) is the
first top-level window without WS_DISABLED: QMixer creates a hidden, disabled one first.
The window's close button and Alt+F4 send WM_SYSCOMMAND SC_CLOSE (the game's window procedure
0x7dbf30 ignores WM_CLOSE); the game only sets a flag (0xe8504c) the world's loop reads, so
the program ends itself (registry saved) if the game still runs 2 s later (2026-12-13). The
start-up videos (logo, pre-intro) are skipped unless `BW_INTRO=1` (`kernel32::skipped_video`;
not `intro.bik`: entering the world plays it, and with it missing the game calls Bink with a
NULL handle and crashes in binkw32 0x10705c90): CreateFileA and
GetFileAttributesA both report them missing (with only CreateFileA failing, the game's
`_access` test passes, BinkOpen fails and 0x642850 waits 25 s).

Sound (2026-12-13): LHaudiodllR makes its DirectSound with CoCreateInstance(CLSID_DirectSound)
(`misc.rs`), then asks the primary buffer for IDirectSound3DListener and its sounds for
IDirectSound3DBuffer: both in `dsound.rs` (distance rolloff and left/right from the listener's
frame; velocity, Doppler and cones kept but not heard; DS3D_DEFERRED applied at once). EAX's
IKsPropertySet is refused (quietly). LHaudiodllR reads its sounds with mmio from memory
(mmioOpenA without a name, MMIOINFO `MEM `: `winmm.rs` copies the buffer). Confirmed by ear
2026-12-13. waveOut is one device playing into the mixer's stream
(`waveout.rs`, from recomp_kit, PCM only); binkw32 plays through DirectSound in practice.
A memory file's mmio buffer is the guest's memory itself (as in Windows):
QMixer reads a sound's samples straight through MMIOINFO.pchNext for the whole data chunk;
with a 64 KB copy everything after it was heap bytes (loud hiss in the world, 2026-12-13).
The sounds are PCM WAVs inside the `.sad` banks; InGame.sad's music is MPEG Layer II (tag
0x50), decoded by LHaudiodllR itself (0x10110910), not by ACM; 59 sounds of the high mountains
(`SFX\Atmos\high.sad`) are Microsoft ADPCM, decoded by `msacm.rs`. The music (`Audio\Music`)
lies loose on the CD, where the setup leaves it: `setup::cd_audio` installs it. Sound tools: `BW_DS_LOG=1`
(buffers, locks with cursors, memory files, clipping every 5 s), `BW_DS_RAW=<file>` (the mix
as 32-bit float stereo at the device rate), `BW_MMIO_DUMP=<folder>` (memory files as .wav),
`BW_NO_MMX=1` (CPUID without MMX). waveIn has no device (wearasr, the speech input, finds no microphone). `BW_TRACE_FILES=1` logs every file opened and every one looked for in vain. `BW_COUNT=<file>` showed
which game functions ran (useful to check a parser's callbacks). `IDirectDrawSurface7::QueryInterface(IID_IDirect3DTexture2)` is asked for
every texture and refused (warnings), apparently without harm.

Settings menu and resolution (2026-12-13): F10 opens the port's menu (`options.rs`, after
recomp_kit's: page Display with Fullscreen, Resolution, Anti-aliasing; keyboard and mouse).
Black & White stays a mouse and keyboard game: no gamepad control, not in the menu either
(the user's decision). While it is open `window::pump` waits in it and the game's clocks stand still
(`kernel32::pause`, `guest_elapsed`: GetTickCount, timeGetTime, QPC, RDTSC; scripted input and
shots keep real time). The resolution is the game's own screen: the game reads
`HKCU\...\Black & White\BWSetup` ScreenW/ScreenH at start (0x642f49, default 800x600; patch
1.42's Setup.exe writes them); `advapi32::open` fills them from `display::game_size` (the
chosen size, else the window's at start, fullscreen the display's). 1.42 draws 3D, HUD and
menus at any size, 16:9 included (natively wide, nothing stretched): a change takes effect at
once, the window's and the game's (below, "Resolution without a restart"). Colour depth (menu, `display::colour_depth`,
default 32) is the game's ScreenD in the same key (its own default 16): DirectDraw offers 16-
and 32-bit modes, the screen at 32 bits is X8R8G8B8 (`ddraw::screen_format`). Never read the
registry while `advapi32::reg()` is locked (`open` reads the settings first): it deadlocks.
LHLogR finds a value by RegEnumValueA (0x10008f86): when the data does not fit it asks again
with a bigger buffer and the same name size, so on ERROR_MORE_DATA the name size must stay as
given (2026-12-20: set to the name's length, the retry failed at BWSetup's string PingServer
and the game never saw ScreenW/ScreenH/ScreenD: always 800x600x16, 4:3 scaled).
Texture filter (menu and launcher, `display::texture_filter`, REG_DWORD `TextureFilter`: 0
Original, 1 Trilinear, 2-16 anisotropic, default 16; `BW_TEXFILTER=<n>`): `d3d.rs` makes
mipmaps for every game texture at upload (always, so a change never meets a texture without
them) and samples LINEAR_MIPMAP_LINEAR plus TEXTURE_MAX_ANISOTROPY (clamped to GL's maximum)
where the game's MINFILTER is linear; point sampling (blits, the game's choice) stays. Not for the
creatures' shadows (`LINEAR_NO_MIPS`): clamped, their empty border must stay empty (2026-12-23). The
game gets no mip chains from `ddraw.rs` (no attached mipmap surfaces), so these are ours.
Anti-aliasing and the alpha test (2026-12-23, `cut` in `d3d.rs`'s `FS`, so for the device's draws,
models and land): the trees are blended, alpha tested (reference 0xc4-0xce of 255, lower while they
fade) and write depth, so their outline is the test's hard cut. With multisampling the shader sets
gl_SampleMask by how far the alpha is from the reference, in units of its change per pixel; not for
2D graphics (`bounds`). It needs GL_ARB_sample_shading, else the test stays hard. Setting
"Smooth leaves" (F10 menu and launcher, REG_DWORD `SmoothLeaves`, default on; `--smooth-leaves=0`
overrides it: the hard test, to compare). BW_D3D_LOG shows the test (on, function, reference).
Frame display (2026-12-14, `stats.rs` from recomp_kit): frames a second, mean, longest and
99th percentile frame time and a 4 s graph in the window's top left corner, counted at the
game's Flips (`ddraw::s_flip`), drawn by `Gl::draw_stats` after the BW_SHOT read-back (not in
shots). F12 (unbound in the game's defaults; DIK_F9 is its highest default F key), the menu's
Show FPS and the launcher's checkbox; REG_DWORD `ShowFps`, `BW_STATS=0/1` overrides.
Frame pace (2026-12-21, `frame_limit.rs` and `vblank.rs` from recomp_kit 533224e): every Flip
waits in `frame_limit::pace` (`BW_MENU_FPS=<n>`: a fixed refresh instead), WaitForVerticalBlank
does not wait. Settings `VSync` (swap interval 1) and `MaxFps` (Display, 30..360, Unlimited;
default Display), in the F10 menu and the launcher; `BW_VSYNC`, `BW_MAX_FPS` override them. With
VSync a thread takes the refreshes from the window's own display (`vblank::grid`,
D3DKMTWaitForVerticalBlankEvent) and each picture has a numbered one (`Turns`), swapped halfway
before it; a limit that is no whole fraction of the rate keeps its average. A picture each
refresh in fullscreen, from 100 Hz on: one picture is kept ready (`gl::set_queue`) and the swap
comes right after its turn's refresh. The pace always waits itself, never the driver (2026-12-23,
from rust_pod_gold 216d702). The F10 menu's pictures have no turn: after them the first turn comes
two refreshes later (`UNPACED`), else the driver keeps one too many and paces again. No grid (variable refresh, not Windows): the swap or the clock. Never pace by
the swaps' ends or the compositor (the kit's LESSONS, Vsync; the setting `DisplayPace` that did is
gone). Ours, not the kit's: no present thread here, so the measured time from the pace to the swap
(`before_swap`) is left before the turn; `next_shown` is left out (no pictures between).
`BW_PACE_LOG=1` logs every 2 s how many refreshes the pictures are apart, the shortest and longest
time between two, and the wait in the pace (0 ms with vsync at the display's rate: the driver paces). Measured on the 240 Hz
second display at 800x600, menu: limit 60 all 4 refreshes apart, limit 90 exactly 90 (80 before);
world at 60: 60.0, ~92% 4 apart (with BW_SHOT writing pictures). One kept ready:
the world at 2560x1440 filling the 120 Hz second display, mostly 8.0-8.7 ms apart (2026-12-23; there
"Spiel fortsetzen" is at 1280,600, and `RenderSize` must be 0: a chosen size makes a smaller window
with BW_BACKGROUND). The log names the display: `display: 240.00 Hz`.
The launcher's Display tab sets the same nine values straight in `registry.txt`
(`launcher/src/display.rs`, read and written each time).
Resolution without a restart (2026-12-14): the menu's resolution sets the game's screen at
once, in the menus and in the world (`display::set_mode`, called by `apply_screen` after a
Flip: the game polls no messages on its own thread). The game's display object 0xe85050 has
SetMode(w, h, depth) 0x7ddc40 (thiscall; called at start 0x64306a, and by case 1 of the config
script's command dispatcher 0x7e8e20, with FullScreen 0x7dd0d0 before it), but that one shuts
the whole 3D engine down (0x87fc60 -> 0x82b570, "#CLOSE#": every texture released, though
objects and materials still use them) and starts it again (0x87fc50 -> 0x82b3c0, "#OPEN#"):
meant for the start with nothing loaded. In a game the materials then had empty textures
(read at 0x14 in 0x837df0); and LH3DTexture's Close (0x837930) never clears its open flag
0xedd458, so its Open (0x8378c0) said "already open" and did not make its staging surfaces
(0xedd474..0xedd484) again (read at 0 in 0x837df0). We call only its set-up 0x7ddcb0 (surfaces
and device again; it releases and reopens its own VRAM pool and D3D itself) and the engine's
screen size 0x819030 (ecx width, edx height: 0xe839e4.., aspect, projection; without it the
3D stayed at the old size in the corner). Then, set by the game only at its start: the 2D
screen size and clip rectangle, the buffers per screen row (0x8792e0; broken villagers' feet
without), and the HUD's list as last made (0xd4e940) is spoilt so its symbols are made again. Tested: 1024x768, 800x600 in the main menu, then
1920x1080, 1024x768, 1600x900 in the world, no crash, pictures full size. Colour depth still
takes effect at the next start. The menu's Auto (Left past the smallest size) gets its size
from the window it holds (`display::request_screen(auto)`): asking the window again inside its
event handling panicked ("RefCell already borrowed", `start_size` even pumps). `BW_INPUT`'s `screen@w,h` does the same as the menu (window
and screen, not saved); `BW_WINDOW=<w>x<h>` also stands for the chosen size (the game's
screen) in tests. `Gl::hold` shows a copy of Direct3D's picture
(the game draws the next one into the same texture at once: the menu showed it black).

Speed (2026-12-21; the world at 800x600, VSync off, Max FPS unlimited: ~69 -> ~136 fps):
- Measure with `BW_SAMPLE=1` (or `deep`: imports and our code by our function from the PDB,
  ntdll by export name; `insn`: the hottest guest instructions; `tree`: the guest functions' calls
  as a tree, each with all it calls, to see which part of the game costs; `deep,tree` both): every 2 s
  pictures a second, Direct3D draws and GL batches a picture, the turn's time per guest
  thread (by start address), the top 25. The CONTEXT for GetThreadContext must be 16-byte
  aligned (it never sampled before: error 998). The world's rate depends much on what the
  camera shows (the landscape function 0x874aa0 13-25%): runs differ by 10% and more; A/B
  only with alternating runs, and small gains are not visible in fps.
- The turn (`platform/mod.rs`, from the kit without priorities): the holder keeps it for a
  slice (0.5 ms, TSC) at loop heads with POLL cleared; waiters wait with a timeout of half a
  slice; one that gave it up for its slice comes after the others. The fair ticket lock
  before made the game thread wait for the OS to wake a sound thread that ran <1%: ~13% of
  its time in RtlWaitOnAddress (~98 -> ~119 fps).
- Quick imports keep the turn (`is_quick`: Direct3D device calls, surface calls but Flip and
  Blt, clocks, TLS, Interlocked*, LeaveCriticalSection, ...; never one that waits for another
  guest thread), and each thread has its own copy of the thunk table (`known_thunk`).
- Direct3D draws (`d3d.rs`): the vertex buffer is a ring written with glBufferSubData (a new
  buffer each batch before), the batch's vertices and a draw's indices and vertices in kept
  buffers (no allocation a draw), textures looked up by a Fibonacci hash. ~310 draws make
  ~220 GL batches a picture in the world, almost all ended by a texture change (bindless
  textures or arrays would join them). The front end's recording for pictures between
  (`menu_step`, `RECORD_MENU`) is off: B&W never draws them, it cost every picture.
- `lto = "thin"` in the release profile.
- The landscape on the GPU (`platform/land.rs`, both games: the addresses in it are the main
  game's, `place` moves them for the add-on, whose code is the same; the user's decision: geometry
  goes to shaders, no rewrites in Rust). 0x874aa0 draws a block of 17x17 cells of 8 bytes (blue,
  green, red, light; height, -, flags u16: 0x80 split, 0x200 hole). `land::patch` changes the EXE
  in memory before discovery: it goes through the dead SSE version's place (0x7a1800) to our hook
  0x7a1860 and past its loops (transform, haze, clipping 0x875c60/0x81a760/0x81dd90); the game's
  code still sets materials and states. Its DrawIndexedPrimitive calls then come with 0 vertices
  and are told apart by return address (6 passes: `Pass`). Cells in one GL buffer (compared each
  picture, uploaded when changed), triangle lists kept per block, detail level, edges and mirror.
  A creature's or the hand's shadow on a block is a pass of our own (`Pass::Shadow`, hook `shade`):
  0x878350 draws it right after the block with the corners the game's loops left (0xe437e0, flags
  0xe3b5e0), which are not there. Whatever is led past its loops: look for code that reads their
  results afterwards. A pass over the land must have exactly the land's depths: turning
  GL_CLIP_DISTANCE0 on for it changed them (the shadow flickered in many pictures, not in all:
  look at dense pictures, `BW_SHOT_MS=150`); gl_CullDistance needs no switch and drops whole
  triangles, as the game does.
  `BW_LAND=cpu`: the game's own loops; `BW_LAND=alt` with `BW_SAMPLE`: by turns every 2 s in one
  run (the way to compare speed and, with `BW_SHOT=..{t}.png`, pictures). Same scene: village
  ~130 -> ~175 fps, coast ~173 -> ~268; same pictures but for the outermost border (there the
  game's clipping rounds).
- Effects that stood still at a high frame rate (2026-12-23, `timestep.rs`, both games): the game
  adds a part of the picture's milliseconds (0xea9ec0) to a whole number and cuts off the fraction:
  the houses' smoke (`ms * 0.255`, 0 above 255 fps), a mist, particles, and the snow on objects and
  fields (`ms / 16`, 0 above 62 fps). A part of 1, another one each picture, is added before. The
  other ~40 uses of `_ftol` near that time were looked through: they add up floats. Houses do not
  smoke all the time, the same seconds at any rate; measure the puffs' ages in the guest's memory
  (object of 0x7f8b60: ten ages at +20h, 255 a second), not pictures.
- Throwing at a high frame rate (2026-12-23, `throw.rs`, both games): while the button is held to
  throw (interface state 0x17), the hand hangs on a spring (0x5b43fc, steps of 10 ms), whose speed the
  thrown thing gets (0x5d4db0; the hand's +48C8h). The loop made at least one step a picture, so above
  100 fps the spring's time ran ahead and throws got weaker. `follow` stands in its place, with steps of
  the time that has passed. The same scripted throw of a stone: 58 units a second and 201 m at 60 fps, 17 and
  56 m at 480 before; now 56-60 and 184-210 m at 60, 144, 240 and 480. A throw in `BW_INPUT`:
  `rclick@x,y*200` picks up, `rclick@x,y*400` with `move@` items every 2 ms until after its end throws.
- The camera for tests (2026-12-23, `camera.rs`, both games): F11 adds its place and the point it
  looks at to `camera.txt` in the main game's folder; `BW_INPUT="90000:camera"` goes to the last one,
  `camera@2` to the second, `camera@x,y,z,x,y,z` anywhere. Take saved places: one inside a mountain
  hung the game.
- The torches burn steadily (2026-12-22, `land::steady_torches`, both games): the game itself shakes
  every torch at random every 30 ms (0x823460; list 0xeb99b8: its light on the ground by up to half
  a unit, its glow's size), 33 flickers a second at night, which the user took for a fault (the
  hand's light, the same function 0x8229b0, does not shake): the random ranges are 0 now. And its
  threshold against the night took an already brightened colour (0xeddd09 instead of 0xfa26a5): a
  hard edge around each light. The block 0xe9b6e0 is only the template for the land beyond the map;
  the colour table 0xedd90c is halved while the reflection is drawn (0x7ff4f0). To see flicker:
  every picture of a small area at full speed (a read-back of the whole picture slows the game to
  60 a second), the saved game of the user's own view.
- The models on the GPU (`platform/models.rs`, both games): the functions 0x856d40, 0x84ba90,
  0x85ab10 and 0x859530 (corners with offsets: houses on uneven land) are led past their loops;
  corners and each mesh's data (matrix, light, texture slot, alpha) are fetched by the shader.
  Left on the CPU: 0x852c40, fading objects, meshes near the hand (0x8589b0 reads the corners).
  `BW_MODELS=cpu|alt` as `BW_LAND`.
- The shadows on the GPU (2026-12-22, `platform/shadows.rs`, both games): only the creatures and
  the hand have such a shadow (0x806f60, one or two 32x32 textures a picture). The corners and
  their extent stay the game's (0x850900, it places the shadow by them); filling the 128x64 mask
  (0x87fad0) and making the texels from it (0x880fc0) are GL's. The pixels only get a mark in the
  first row, which the game never writes: it goes with them through the game's copies, and
  `Render::texture` draws where it finds it. Compared texel by texel with the game's: 0.4%
  differ, by 2 of 15 at most. Objects that draw themselves into the picture stay the game's.
  `BW_SHADOWS=cpu|alt` as `BW_LAND`. In tests C goes to the creature (once: twice comes back),
  `wheel@5` close to the ground shows the hand's.
- One GL draw for many textures (`d3d.rs` `Render::slot`, `many_program`, `Pipe::merged`): 12
  texture units with sampler objects, the slot and the alpha test are each triangle's own; states
  that do nothing (blend factors without blending) do not part draws. Device draws, models and
  land each have a queue, only one of them waits. The land's blocks are one
  glMultiDrawElementsBaseVertex, the base telling the shader the block's row of data.
- OpenGL on a thread of its own (2026-12-22, `platform/gl_thread.rs`): the main thread only writes
  the calls down (`Context`, glow's names for what we use, the data copied), the GL thread does them.
  A new GL call goes into its lists (`plain`, `uniform`, `list`, `asks`). What asks GL for something
  waits for everything before it: in a picture of the world nothing may ask ("questions" in the
  report must be 0; a value that never changes is asked once). With vsync or a limit the main thread
  waits before the swap's turn and until it is done, so `frame_limit` paces as before; without, it
  is at most a picture ahead. `platform::quit` stops the thread first. `BW_GL_THREAD=0`: on the
  main thread (the default where it is not Windows, not tried there).
- Indirect calls (`Lifter::lookup`) read the target from `rt::DIRECT` (address / 16) in the
  generated code; `rt_lookup` is only for the DLLs, imports and addresses not a multiple of 16.
- `swprintf` (`crt.rs`, both games) is ours: the texts over the villagers are made anew every
  picture. Only %s %c %d %i %u %.0f %%, the rest goes to the original. `BW_SWPRINTF=check` runs both
  and prints what differs (118,000 calls: nothing), `=cpu` the original.
- Something outside may limit the pictures (RivaTuner's RTSSHooks64.dll on this machine: 120 a
  second, the wait shows in Flip): compare by the report's "ms of the game's main thread a
  picture", which leaves the waits in Flip out.
- Files and critical sections (2026-12-22, `platform/file.rs`, `platform/cs.rs`): the game reads
  and writes in pieces of 2-5 bytes (InfoScript2.txt: 884,380 reads; 20.sav: 98,014 writes), and
  ScriptLibraryR's C runtime takes a critical section for every byte (3.25 million a
  Script_<n>.sav). Files have a 64 KB buffer: what is still to be written goes out before any look
  at a file by name (`host_path` calls `file::flush_all`: open files of the game only through it)
  and before the program ends (leave it with `platform::quit`, never `std::process::exit`); a file
  open twice, once for writing, has no buffer. Critical sections live in the guest's
  CRITICAL_SECTION, protected by the turn alone; one that is taken gives up the turn and waits.
  `BW_TRACE_FILES=1` logs each file's calls, bytes and time when it is closed, `BW_HITCH=<ms>`
  every picture that took longer; with `BW_SAMPLE=deep,tree` also what each of them did. Count its
  samples (~0.65 a ms), not its ms: few samples in a long picture mean that the machine was busy
  (another program, the other game running beside it), not the game.
- LHaudiodllR fades a sound started again while it plays and lets the main thread sleep for it,
  20 ms in the original: `lionhead::shorten_fades` makes both 5 (three places, found by their
  code, both versions of the DLL).
- Flag analysis (`lift::flow`): an instruction that may leave the flags alone must also count
  as reading them: shifts by 0, `repe cmps`/`repne scas` with ecx 0 (Creature Isle crashed in the
  world at 0x68b1bb). To find such a fault: `BW_FLAGS_ALL=1`, `BW_NO_INLINE=1` (delete
  `compiled.bin` each time); a crash with BW_SAMPLE set names the instruction.
- Closing the game saves the profile's automatic saved game (slot 20), camera included: test
  runs belong in a copy of the game folder, put back before each run; for Creature Isle also
  `CreatureIsle/Profiles` and `CreatureIsle/Scripts/CreatureMind` (else the scenes drift apart and
  A/B numbers are wrong). `BW_INPUT`: `rclick@x,y*<ms>` holds the button (picking things up).

Tests faster than `cargo test --release` (LTO for each test program, ~8 min): the same with
`CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_DEBUG=0` and a `--target-dir` of its own.

Tools: `examples/dis.rs <folder> <addr|all>` (an address inside a function shows that
function), `examples/linear.rs <folder> <addr> [bytes]` (straight-line disassembly),
`examples/imports.rs <exe or dll>`, `examples/exports.rs <exe or dll>`. `cargo test --release` needs no game files.
