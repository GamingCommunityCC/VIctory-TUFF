# VIctory TUFF

> **Reporting a problem?** Please attach the log of the run that went wrong.
> Without it we can only guess. Paste `%LOCALAPPDATA%` into the address bar of
> File Explorer: the play logs are in `%LOCALAPPDATA%\victory\logs\`, the newest
> `play-<date>-<time>-<number>.log`. Copy it right after the problem: only the
> last few are kept.
> heres the discord, send all of the logs here : https://discord.gg/2eWsNFbhH
> Also say which GPU, how much RAM, which Windows version (10 or 11) and which
> settings or launcher option you used.

## What it is

A fork of [VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)
(itself a fork of [foxhound](https://github.com/readmet3xt-lab/foxhound) and
[VIctory](https://github.com/Marvisak/VIctory)), a compatibility layer that
runs an Xbox Series title natively on Windows from files **you** supply, tuned
for **NVIDIA RTX** cards.

This fork works on one thing: **making the game run smoother**, closer to the
console's steady 30 fps, without lowering the picture.

> **This repository contains no game files, code or assets.** You need your
> own legally obtained copy of the title. It is not affiliated with or endorsed
> by the title's developer or publisher, nor by NVIDIA. See
> [docs/asset-policy.md](docs/asset-policy.md).

## Why the console is smoother than a PC

The console runs the title's own GPU code, on the GPU it was written for, with
one memory for the CPU and the GPU. On a PC the layer has to:

- **rewrite every shader** from the console's AMD code into code an NVIDIA card
  runs (about 20,000 of them);
- **translate every draw** into Direct3D 12 (about 3 µs each, and a city frame
  has 10,000 to 13,000 of them);
- **copy the title's data** from the PC's memory to the card's every frame;
- and, until this fork, **run everything on one GPU queue**, where the console
  runs the title's compute work on queues of its own, beside its drawing.

This fork goes after these one at a time, and measures each change.

## What this fork brings

**Async compute (experimental)**

- **The title's compute work on a compute queue of its own**, beside its
  drawing, as on the console (`VICTORY_ASYNC_QUEUE=1`, off by default). The
  title sends about 9 compute submissions a frame; they used to wait in line
  behind the drawing on the one direct queue.
- Its compute lists are recorded as real compute lists: textures in the states
  a compute list may name (the non-pixel read alone of the two read states),
  and what a compute list cannot do (moves out of drawing states, steps done
  on the card) sent to the direct queue just before it.
- **Two fences, one count**: every submission keeps its place in the one count
  the layer lands flights by, each queue signals its own fence with it, and
  "has the card run everything up to here" is answered from both
  (`crates/victory-gpu/src/host/engines.rs`).
- **Waits only where something is shared.** Each queue waits for the other
  only where the plan finds a reason: copies in the card's memory, steps on
  the card, a texture both name, a memory value a flight of the other queue
  writes, the present (`crates/victory-gpu/src/host/two_queues.rs`). The
  layer's own lazy uploads (textures, title buffers) keep the one queue's
  order: an upload waits for everything the other queue has in the air, and
  a submission waits for the other queue's last uploads
  (`crates/victory-gpu/src/host/engines.rs`). The compare of copies in the
  card's memory runs on the compute queue behind its submission.
- **A/B in one run**: `VICTORY_ASYNC_AB=30` switches the compute queue on and
  off every 30 s and logs each phase's frame rate, lows and time per draw, so
  one play session compares both in the same scenes.
- First measurements on an RTX 4070 SUPER: about 3 to 9 % less time a frame at
  the same draw counts. The ceiling is about 20 %: the title's compute work is
  about 8.5 ms of the card's 50 ms frame.

**Fewer lag spikes**

- **Pipelines no longer freeze the game.** A draw whose pipeline is still being
  compiled used to wait up to 500 ms a frame for it; with a cold driver cache a
  pipeline takes 0.5 to 8 s, so the game ran at 2 fps for minutes.
  `VICTORY_PIPELINE_WAIT_MS=25` waits at most 25 ms: the object comes a moment
  later instead.
- **A slow-frame report** (`VICTORY_SLOW_FRAMES`, on by default): every frame
  over 150 ms is logged with what it waited on (new memory made resident,
  memory mapped, pipelines, page faults), on the title's frame thread and
  elsewhere, beside the average frame, so a spike can be traced to its cause.

**Faster shaders**

- **Early-outs kept in the 32-lane form of wave64 shaders.** Shaders that skip
  their work when no lane is active (`s_cbranch_execz` to the end) now stay in
  the faster local-waves form instead of falling back.

**Knowing the PC**

- **Shader cache per program file.** The NVIDIA driver keeps its shader cache
  per `.exe` path: a build renamed or copied elsewhere starts cold and stutters
  for a long time. Keep one `victory.exe` and replace it in place.
- **RAM matters.** With 32 GB the game needs most of it; with other programs
  holding 8 GB or more, Windows pages the game's memory out and the frame rate
  falls to 8-10 fps (the log says "host memory pressure"). Close browsers,
  other games and recorders while playing.

## Where it stands

Tested on one PC: Windows 10, **GeForce RTX 4070 SUPER 12 GB**, 32 GB RAM; the
title's Xbox Series build v1.0.2.1, Series X profile, 2560x1440, DLSS Quality,
frame generation 2x.

| | |
|---|---|
| Light scenes | 20-30 frames a second rendered |
| The city (10,000-13,000 draws a frame) | 11-15 frames a second rendered |
| Goal | the console's 25-30 with lows above 23 |

What is known to be wrong:

- **Keep the decal heap's defrag left out.** Both NVIDIA graphics exceptions
  seen on this PC (nvlddmkm event 14, code `0x02575b7c`, then a GPU reset)
  came in sessions where `VICTORY_LEAVE_OUT` had been set without
  `02384a60fda6f2d0` (`CS_DefragHeap_ComputeRelocations`, translated for
  32-lane cards through waves that wait for each other by spinning), and none
  in the days before. It also costs up to 12 ms of the card a frame. The
  default (`02384a60fda6f2d0,731a39171b568298`) leaves it out; the layer
  warns in the log if a setting turns it back on.
- **Async compute is new.** It runs without errors in the measured runs, but it
  is off by default until more runs show it is safe and faster.
- **The city is still slow.** The cost per draw (about 3 µs) and the copies of
  the title's data are the next things to work on.
- Everything listed as wrong in
  [VIctory-NVIDIA's README](https://github.com/trustno1-coder/VIctory-NVIDIA)
  applies here too.

## Quick start: how to run it

You need Windows 10 or 11 (x64), 32 GB of RAM or more, an SSD, an NVIDIA
GeForce RTX card with a recent driver, [Rust](https://rustup.rs) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
with "Desktop development with C++", and **your own dump** of the title's Xbox
Series build v1.0.2.1 (the folder with `game_scarlett_master.exe`).

```powershell
git clone https://github.com/GamingCommunityCC/VIctory-TUFF
cd VIctory-TUFF
.\Get-NVIDIA-DLSS.cmd
cargo build --profile fast --locked -p victory
```

Copy `target\fast\victory.exe` next to `game_scarlett_master.exe` and start
it from there:

```powershell
.\victory.exe play --framegen 2 --set VICTORY_PIPELINE_WAIT_MS=25
```

With async compute (experimental):

```powershell
.\victory.exe play --framegen 2 --set VICTORY_PIPELINE_WAIT_MS=25 --set VICTORY_ASYNC_QUEUE=1
```

To compare both in one run, add `--set VICTORY_ASYNC_AB=30` and look for the
lines `compute queue on for 30 s` / `off for 30 s` in the log.

Everything else (the F1 menu, F3 stats, controls, DLSS, frame generation, the
other switches) is as in
[VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA#quick-start-how-to-run-it).

Press **Insert** in the game window to open the trainer. Use the arrow keys
and Enter or click an action. Backspace returns to the main menu. The Debug
page can toggle the FPS counter and graphics stats, log a graphics snapshot,
save the async compute preference for the next normal launch, or queue a
shader and pipeline cache rebuild. A rebuild backs up the old caches. The
gameplay pages require a script bridge.

## The switches this fork adds

| Switch | What |
|---|---|
| `VICTORY_ASYNC_QUEUE=1` | the title's compute queues on a compute queue of the card's, beside the direct queue (`=plan`: only plan it and log the plan) |
| `VICTORY_ASYNC_UPLOAD_FENCE=1` | with async compute, signal card-buffer uploads before the following title lists so compute can wait for the uploads separately (experimental) |
| `VICTORY_ASYNC_AB=<s>` | with the above: switch it on and off every so many seconds and log both sides |
| `VICTORY_PIPELINE_WAIT_MS=<ms>` | the most a frame waits for pipelines being compiled (500 by default upstream; 25 recommended) |
| `VICTORY_SLOW_FRAMES=0` | no slow-frame report |
| `VICTORY_SLOW_FRAME_MS=<ms>` | the frame time that counts as slow (150) |
| `VICTORY_WAVE_LOCAL_EARLY=0` | wave64 shaders with early-outs fall back as before |

## How it works, and the findings

- [docs/architecture.md](docs/architecture.md): the layer's parts.
- [docs/findings.md](docs/findings.md): measurements behind the choices.
- [docs/dlss.md](docs/dlss.md): DLSS and Frame Generation.
- [docs/README-foxhound.md](docs/README-foxhound.md): foxhound's own README.
- [docs/asset-policy.md](docs/asset-policy.md): what may and may not be in this
  repository.

## Credits

A tree of other people's work with a little on top; the history is kept.

- **[VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** by
  trustno1-coder and its contributors: the base of this fork.
- **[foxhound](https://github.com/readmet3xt-lab/foxhound)** by readmet3xt-lab.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the loader, the runtime services, the Direct3D 12 back end and
  the shader recompiler.
- Everyone VIctory-NVIDIA's and foxhound's READMEs name.
- NVIDIA Streamline, DLSS and Reflex are NVIDIA's; they are loaded at run time
  from a folder you supply.
- Much of this fork's code was written with
  [Claude Code](https://claude.com/claude-code).

## License

GPL-3.0-or-later, as VIctory, foxhound and VIctory-NVIDIA. See
[LICENSE](LICENSE).
