# 8 GiB GeForce RTX 30 memory changes

Based on foxhound `297f58aee64f5141e6601909702ffeaf264565fc`.
This is an experimental source change. No RTX hardware performance result
is claimed by this document; in-game correctness and frame-time comparisons
must be run on Windows with the target card.

The initial automatic profile was reported to regress RTX 3070 gameplay
(lower FPS, stalls and visual/crash issues versus upstream). Its fallback
policy is now opt-in through `VICTORY_RTX30_8GB=1`, or `=auto` for matching
hardware only. The individual causes have not been measured. This change
does not establish improved FPS or fully revert the global fixes below.

## XSEmu DLSS comparison and display integration

The generic source importer does not supply the desktop launcher's DLSS
settings or NVIDIA SDK path. A comparison with a curated runner therefore
needs matching render settings as well as engine code. This integration
addresses the source runner's display setup; it does not establish a
controlled performance comparison with Darner.

Streamline's manual integration also needs its common plugin to observe
presents for bookkeeping and deferred resource retirement. NVIDIA recommends
upgrading the presentation interface immediately after creation; see the
[manual-hooking guide](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideManualHooking.md).

The `xsemu-dlss-v1` update adds a display-default path only for `run` on
Series S in XSEmu's `runners/custom-*/bin` layout. It checks a complete
installed SDK in the runner's own `nvidia-sdk/Streamline/bin/x64`, then
the sibling `darner` runner. A configured `VICTORY_STREAMLINE_DIR` is
authoritative and is never replaced by another installation. All four
required DLSS/common/interposer files must be present for automatic selection.
The existing Streamline signature and feature checks remain in place.

With no explicit DLSS choice, that path requests DLSS Performance. Explicit
DLSS off, the title's FidelityFX choice, mode and present-hook overrides
are preserved. The SDK is reused in place; no files are downloaded or
written there. A borrowed SDK requires keeping its Darner installation.
An unavailable/incomplete SDK leaves the previous rendering path in place.

`VICTORY_STREAMLINE_PRESENT=1` requests the existing proxy swap-chain path
so DLSS's common plugin sees presents and can retire resources. The proxy
retains its existing warning and fallback on upgrade failure and does not
replace frame generation's swap chain. The runtime logs requested/available
features, successful title-upscaler preparation and preparation errors.
Actual proxy activation and DLSS evaluations must be checked in a Windows log.

Frame generation remains off by default, and no driver or registry setting
changes. This does not port Darner's half-texture policy, heap aliases,
sparse mappings or shader changes. Translator fingerprint inputs, shader
cache formats and pipeline recording formats are unchanged. No new shader
warm-up is required solely because of these application-level defaults.
The target of 20-25 rendered FPS and visual stability still require a game run.

## The memory model

Foxhound already bridges console memory to a PC with separate RAM and
VRAM. `xmem` owns console address mappings; `shadow` tracks host
buffer copies; `watch` tracks CPU writes; the submission queue orders
uploads, shader work and readback. Textures have a separate detiling and
upload path. Mapping the console's entire address space into 8 GiB of VRAM
would not implement that model correctly.

These changes retain that design and address its small-card policy and
coherency gaps:

- An 8 GiB GeForce RTX 30 board is identified from the adapter actually
  used by D3D12, using its vendor, name and dedicated memory. A software
  adapter never selects the profile. WDDM's smaller *budget* is used for
  allocation decisions, rather than treating an 8 GiB board as though it
  had an 8 GiB application budget.
- Frequently read windows receive a VRAM cache of 7% of that budget,
  capped at 512 MiB (501 MiB at a 7 GiB budget). Sized window requests use
  a 256 KiB grid instead of allocating a 4 MiB copy for a small range.
  Unsized views retain their existing 4 MiB coverage.
- Eligible buffer and window mirrors have separate CPU and GPU-visible sides.
  When local cache room is exhausted, the GPU-visible side can be in
  system RAM while retaining the existing submission snapshot, upload,
  hashing and readback ordering. Those fallback bytes no longer consume
  the local-cache allowance. Local reservations are atomic and released
  with the owning copy. The address-based mirror cache also releases its
  reservations on allocation failure and destruction; previously its
  cumulative counter could permanently exclude local allocations.
- The profile retains GPU-to-CPU writeback even for write-combined title
  memory. CPU cache properties do not prove that the CPU or another
  alias will never read a shader's result. Merges under pending shader
  writes preserve changed bytes rather than overwriting an entire dword.
- A cached descriptor sweep holds weak references, so an inactive heap's
  old sweep does not keep otherwise-unused RAM/VRAM mirrors alive. This
  follows the weak-reference fix in VIctory-Turing `26a5c2cb`.
- Texture caps and startup floors no longer bypass the current VRAM
  budget and reservations. A new pooled texture heap is checked for the
  entire block size, not just the texture's texels. A dedicated texture
  fallback also checks its allocation size. Read-only streamed textures
  can fall back to the existing system-memory path when local growth
  would consume the last 256 MiB. Reusing an existing pool hole adds no
  resident bytes and remains possible.

Required render targets are not silently dropped to enforce this policy.
This is not a complete demand-paging or live-migration implementation:
data needed by the game still requires enough system RAM and Windows
commit, and another application's VRAM use can change the budget.

## Use and comparison

Build with the normal Windows toolchain:

```powershell
.\scripts\build-launcher.ps1 -Package
```

Start `target\foxhound-windows-x64\Foxhound.exe`. For an 8 GiB card,
begin with the launcher's Recommended settings: Series S / 1080p class,
30 fps and frame generation off. DLSS Performance is selected when the
user-supplied Streamline SDK is configured; otherwise leave DLSS off.
Keep the Windows page file enabled and use 32 GiB or more of system RAM;
the extra fallback mirrors and snapshots still require Windows commit.

The experimental profile requires an explicit opt-in. When enabled, the run log states
`8 GiB RTX 30 memory profile` and reports `split-memory mirrors`, with
local and system bytes of GPU-visible mirrors separately. CPU staging and
submission snapshots still consume additional system memory. Advanced overrides:

In the launcher's **Further switches** box, enter these without the
`VICTORY_` prefix, for example `RTX30_8GB=0`. The launcher clears inherited
`VICTORY_` environment variables before supplying its own settings.

| Setting | Effect |
|---|---|
| `VICTORY_RTX30_8GB=0` | Keep the experimental profile disabled (the default) |
| `VICTORY_RTX30_8GB=1` | Force the profile on a hardware adapter |
| `VICTORY_RTX30_8GB=auto` | Opt in only when the active adapter matches the 8 GiB RTX 30 detector |
| `VICTORY_CARD_WINDOWS_MB` | Override the window cache size |
| `VICTORY_WINDOW_KB` | Override the sized-window grid |
| `VICTORY_CARD_ALL=0`, `VICTORY_WINDOWS_OWN=0` | Restore one-sided fallback mirrors; use only to investigate a regression |

The profile keeps readback and byte-preserving merges on even if an old
launcher supplies `VICTORY_WC_NO_BACK=1` or `VICTORY_UNDER_WORDS=1`.
The global texture-admission and weak-reference fixes remain active when
the profile is disabled. To compare the entire patch, build the base commit
separately.

Compare the same save, camera path, settings and warm cache on the same
driver. Record median and p95/p99 frame time, local and shared DXGI usage,
system commit, texture faults and missing or flickering objects. Include
world loading and at least a 15-minute drive; first-start compilation is
not a steady-state performance measure. An improvement is not established
until those runs show it without visual or simulation regressions.

## Validation

The portable memory-policy tests exercise budget shrinkage, floor/cap
bypasses, actual growth size, overflow, concurrent reservations and GPU
identification. The production relay merge and outstanding-flight tracking
are extracted unchanged into `coherence.rs`, allowing their byte-wise and
overlapping-submission tests to run without D3D12. Windows checks must also
compile the full workspace, including diagnostics and tests.

The normal checks are:

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

Checks completed for this change on 2026-12-01:

- 14 portable policy/coherence regression tests passed (9 + 5).
- 255 existing shader, format and pipeline tests passed; 7 optional tests
  were ignored by their existing annotations.
- The complete Windows workspace, including test targets, passed Clippy
  with `-D warnings`, both with default features and with all features.
- The Windows x64 `dist` runtime linked successfully with LTO and
  `x86-64-v3`. The unchanged C# launcher compiled as an x64 WinForms app.
- `git diff --check` and the repository's staged asset-policy check passed.

Additional checks for the XSEmu custom-runner source build:

- All 6 CLI parser tests passed against the production `WarmOptions` module,
  including a game path containing spaces, existing pipeline-only options,
  and rejection of a game path in an internal worker request.
- A native harness using XSEmu v0.2.5's actual `CustomRunner`, `Runner` and
  `Paths` code passed 17 source-layout, command and configuration checks.
  This validates the importer contract; it does not run XSEmu's GUI or a game.
- The full Windows workspace passed Clippy again with default and all features,
  including test targets and `-D warnings`.
- The Windows x64 runtime linked successfully with the `release` profile that
  XSEmu uses, with fat LTO, one codegen unit and `x86-64-v3` enabled.

Windows code was cross-compiled using Rust 1.98.1 and Clang/LLD 22.1.8;
the launcher used Mono C# 6.12.0.199. No Windows GUI, D3D12 game run or RTX
benchmark was executed. The full native Linux workspace test suite is
blocked by existing Windows-only modules; it is not counted as a pass.
The 14 portable tests were built directly from the production module files.

## Source-runner regression repair

XSEmu's generic importer starts the executable directly and supplies paths,
but does not supply the upstream C# launcher's runtime switch table. The
executable now fills in that table at startup, preserving explicit settings,
and applies the NVIDIA shader-wave setting before shader-only translation.
This includes `VICTORY_PIPELINE_BOOK=1`: encountered pipeline descriptions
are recorded in the custom runner's own cache for a later `warm` invocation.
`VICTORY_RUNNER_PROFILE=0` leaves the launch defaults unset for comparison.

Shader translation is separate from pipeline creation. Without recorded
pipeline state, a successful shader scan does not build graphics pipelines.
Warm-up now creates its pipeline directory even on a fresh cache and explains
the empty-recording case. At that stage XSEmu's importer still chose a
different line parser; the subsequent protocol repair below addresses that.
A real run and subsequent warm-up on Windows are still required to verify
the complete path.

Repair checks on 2026-12-01: all 4 production launch-default tests and all 9
memory-policy tests passed natively. The tests check parity with the upstream
launcher, preservation of explicit overrides, pipeline recording and the new
opt-in policy. The full Windows workspace passed Clippy with default and all
features (`--all-targets`, `--locked`, `-D warnings`), and the Windows x64
release runtime linked successfully. The staged six-file asset-policy and
whitespace checks also passed. These checks do not demonstrate a gameplay
performance or stability improvement on the reported RTX 3070.

## Automatic logging for the unresolved warm-up report

Each public run/warm/shaders/translate command now creates a session file in
`Config::data_dir/logs`, with a distinct command/timestamp/PID filename. The
launcher console filter is separate from the file's INFO-level filter. Runtime
events from the GPU, loader and pipeline recorder reach the file while the
CLI's existing stdout lines remain available to XSEmu's progress parser.

Startup/end snapshots include the actual cache path and recording-file sizes.
Warm-up records known, previously done, blacklisted, used-list and selected
pipeline counts, plus completed/refused counts and failed or incomplete worker
batches. Worker stderr is drained concurrently, retaining only 32 lines of at
most 4096 characters each for a failed/incomplete batch. Internal `warm --these`
workers do not open their own session files. Recorder initialization failures,
write failures and output paths are now explicit GPU log events.

File creation uses create-new semantics, retention only recognizes this
logger's filenames, and writes are not held in a user-space file buffer.
Returned CLI errors and Rust panic information are saved; a process killed
externally may lack its end-of-session snapshot. An unwritable log location is
reported to stderr and does not prevent the command from running.

The update adds diagnostics for the user's continued zero-pipeline report;
it does not claim the report has been resolved.

Logging validation: 17 native `victory-core` tests and 2 tests against the
production session module passed. Eight separate-process scenarios exercised
gameplay/pre-cache file creation with a quiet console, returned errors, Rust
panic capture, worker suppression, an unwritable log directory, malformed
config fallback and forced termination after diagnostics had been written.
The full Windows workspace passed Clippy with default and all features,
including test targets and `-D warnings`; the Windows release runtime linked.
These checks validate logging behavior, not a game or GPU performance result.

## Pre-cache protocol and completion repair

The supplied gameplay log reports 83,581 pipeline descriptions written, while
the pre-cache video shows XSEmu's custom runner with an unchanging zero count.
The video ends during scanning and does not establish the final GPU result.
The released XSEmu v0.2.5 importer selects `victory-dexnom` for the previous
CLI shape, but that parser recognizes none of Foxhound's shader-count or
pipeline-count lines. This mismatch is reproduced against XSEmu's actual C++
importer and parser.

`Translate` now implements `--cache`: its `--pipelines` mode fills the runtime
shader cache and then runs recorded-pipeline warm-up. The backwards-compatible
`Warm` command uses Clap's tuple form, so XSEmu detects the implemented
cache-capable Translate contract and selects its generic count parser.
Reimport the same repository URL to replace both the saved commit and the
pre-cache contract. No XSEmu executable modification is required.

Scanning emits file/container counts; the pipeline phase emits actual
acknowledged successful builds. Empty recordings and missing shader files
produce explicit errors. Worker receipts must be in the requested order,
name a started pipeline and contain a valid time/outcome. A zero exit without
all receipts, a spawn failure or a malformed protocol stops the pass instead
of silently consuming a batch. Only a compiler failure during a named pipeline
can blacklist that pipeline. Refused creations are not written to the done
file, and a partial pass retains successful markers but returns an error.
The `pso2-` completion stamp retries older markers that could include refusals;
it does not invalidate shader translations or delete driver caches.

Validation for this repair: 16 native tests exercise the production receipt
parser, CLI shapes and existing warm options. Sixteen process scenarios import
the actual production worker orchestration with a fixture GPU backend: success,
reuse, missing/partial receipts, retries, host refusals, compiler crashes,
startup/protocol/spawn failures, concurrent workers, old markers and empty
recordings. Every scenario's output is read by the actual released XSEmu
progress parser. The complete Windows workspace also passed Clippy with
default/all features and test targets under `-D warnings`; the Windows x64
release runtime linked successfully. This is protocol and persistence
testing, not execution of D3D12 or proof of an RTX FPS improvement.

## FPS pass after the pre-cache repair

The supplied post-warm-up logs show 83,559 successful host-pipeline builds,
22 refusals and no compiler-worker crashes. The failed overall status is
the strict partial-completion check; successful builds were retained.
The busy gameplay samples have a median 8.7 FPS with no pipelines being made
in those samples. The median submission-thread wait for GPU work is about
89 ms per frame, largely before reads of title memory. This is a CPU fence
wait, not a per-shader GPU timer. The log also shows roughly 0.9 GiB free
inside 64 MiB texture blocks while textures fall back to shared memory.

The first hardware run of this experiment produced 6.9 FPS median across
25 busy-scene samples, versus 8.7 across 23 samples in the previous log.
These were not a controlled paired benchmark. All 186 transfer-counter
samples reported zero uses of the new prefix/split path; the final texture
pool still had about 864 MiB free inside occupied blocks. This does not
establish a performance benefit. The experiment is now **off by default**.

`VICTORY_RTX30_FPS=1` permits the following on a matching selected hardware
adapter (software and nonmatching adapters retain their previous defaults):

- **Order-aware read-only transfers.** A fill ahead of a placed copy is
  allowed to stay ahead, rather than refusing the whole submission for a
  conflict that is behind it. When a later list depends on the placed copy,
  the existing list-boundary split keeps it behind that copy. Real conflicts
  still wait. GPU copies that modify a placed copy's source/destination
  remain refused, even when ahead: CPU preparation may capture those bytes
  before the GPU copy has run. Remaining CPU readers of deferred destinations
  and refreshes of different GPU mirrors over those bytes are also checked
  after GPU fills have been removed from the CPU steps.
- **Packed 16 MiB texture heaps.** Existing GPU texture blocks are filled
  from the fullest block with an aligned fit; smaller blocks can drain and
  return whole. Staging and shared-memory pools retain their existing default
  placement policies. Allocation budgets, quarantine and resource lifetimes
  are unchanged; live textures are not relocated.

These defaults do not enable `VICTORY_PLACED_READS`, change mirrors, suppress
GPU readback or change shader translation. The shader/pipeline cache
fingerprint and paths are unchanged. Keep the existing cache; another full
warm-up is not required to test these changes.

| Setting | Effect |
| --- | --- |
| `VICTORY_RTX30_FPS=1` | Opt into the allocation/ordering experiment on matching hardware |
| `VICTORY_RTX30_FPS=0` or unset | Retain the previous allocation/ordering defaults |
| `VICTORY_PLACED_ORDER=0` | Restore conservative submission ordering checks |
| `VICTORY_TEXTURE_BLOCK_MB=64` | Restore the previous GPU texture block size |
| `VICTORY_POOL_PACK=0` | Restore first-fit block selection |

Explicit overrides take precedence. The automatic session log records these
settings. At device startup it reports the adapter match and whether the new
defaults are enabled. During gameplay, `ordered GPU transfer planning per
frame` reports actual read-only prefix plans and list-boundary splits; the
existing pool line reports actual block size and placement policy. Compare
the same scene against the supplied baseline, including refusal counts,
frame times, texture fragmentation and rendering correctness.

Validation: 38 native CPU tests run the production planning, allocation and
policy code, including 20,000 randomized fill/placed-copy sequences compared
with sequential execution and the existing 4,000 dependency-order sequences.
The GPU backend is not exercised by these tests. Windows workspace Clippy
checks and the linked release build are recorded separately. An RTX 3070
FPS improvement is not established until the updated runner is tested there.

### Detailed waits in normal release logs

Release builds now include the existing first-blocking-read diagnostics:
the read kind, address, requested byte count, directly overlapping declared
GPU-write range, number of waits and CPU time spent waiting. A reader of a
deferred placed-copy destination also reports its actual read kind and range.
An indirect dependency without a directly overlapping shader-write range
reports zero for that range, rather than attributing an unrelated next range.
Shader-level write attribution remains a diagnostics-build feature; these
records are CPU wait measurements, not GPU shader timings.

The report keeps at most 128 groups per reporting interval, merges excess
groups into an overflow count and prints only the five longest groups. It
does not scan game memory, dump bytes, change copy ordering or bypass a wait.
`VICTORY_WAIT_DETAILS=0` disables the added detail. Successful shader/pipeline
cache work remains reusable. The next same-scene run should use these baseline
defaults so that a subsequent change can target the actual blocked range.

Validation for this update: 12 allocation/policy tests, three default-on
wait-detail cases and a separate opt-out process passed natively. One case
compares the production reader predicate before and after the metadata change
over 4,000 generated workloads. Other cases check the 128-group limit,
preserved counts and an indirect read with no directly overlapping writer.
This is CPU logic validation, not a GPU performance measurement.

### Coalescing unaligned constant-buffer gathers

The next supplied gameplay log confirms the restored defaults: the FPS
experiment is disabled and texture blocks are 64 MiB with first-fit placement.
Its 13 samples with at least 1,000 draws per frame have median 10.6 FPS,
22.1 ms preparing, 65.0 ms waiting for GPU work, and 6.9 ms copying back.
These runs do not establish a controlled performance comparison. The cache
loads successfully; only one of these samples has a pipeline being compiled.
Unsupported pipeline methods and dropped draws remain separate compatibility
limitations that this change does not repair.

Wait details identify 240–384-byte reads inside the declared 174 MiB shader
write range. A copy inside the same list often makes hoisting those reads
unsafe; the existing dependency refusal is retained. Near the run's end,
7,201 constant fills are served by about 1,784 GPU gather copies per frame.
This is a concrete command-count cost in addition to the unresolved waits.

The previous gather layout gives every unaligned constant source a separate
256-byte-aligned destination. Sources with the same remainder modulo 256
can instead share a span: their offsets from its first source are multiples
of 256, so every destination view remains aligned. The new layout groups
only reads from the same host copy and dependency level. It retains all
logical read ranges, copies before writes, mirror ownership, resource
lifetimes, descriptor sizes, CPU wait checks and GPU writeback.

Packing is selected only if it uses fewer copy commands, no more transferred
bytes, and no larger gather-buffer footprint than the previous layout.
Otherwise both the original copies and every original destination offset
are restored. A formerly accepted plan therefore cannot overflow the 4 MiB
gather buffer because of this change. The additional layout calculation is
CPU work; lower command counts are not a measured FPS gain.

`VICTORY_CARD_STEPS_PACK` is independent of `VICTORY_RTX30_FPS`: unset or `0`
keeps it disabled, and `1` opts in. Submitted A/B gameplay logs selected no
packed layouts, so its extra CPU work is no longer automatic. Software adapters keep it disabled. Startup logs
report the effective selection. `GPU gather layout per frame` reports packed
layouts and copy counts, transferred KiB and buffer footprint before/after;
only successfully recorded plans are counted. Existing shader/pipeline
cache files and their fingerprint inputs are unchanged.

Validation: 13 production allocation/policy tests and six production layout
tests passed natively. The latter include 2,000 generated layouts whose
copies are executed in a simulated buffer, checking every logical read,
CBV alignment, mirror/level separation, nonoverlapping destinations, byte
counts and allocation bounds. A separate comparison against the unchanged
previous layout passed 10,000 generated workloads, including destination
offsets. One synthetic overlapping-constant case reduces 40 copies to one;
this is a CPU model result, not an RTX benchmark. Windows compilation and
code checks are recorded separately; gameplay performance remains unverified.

The architecture and budget rules follow Microsoft's
[D3D12 resource heap model](https://microsoft.github.io/DirectX-Specs/d3d/ResourceHeaps.html)
and [DXGI memory budget contract](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info).
