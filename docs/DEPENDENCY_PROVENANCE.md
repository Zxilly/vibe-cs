# Dependency provenance

## Vendored demoparser Rust packages

Vibe CS vendors the Rust parser packages from
[`LaihoE/demoparser`](https://github.com/LaihoE/demoparser) at the immutable Git
commit `0f587c692e781d9aa4244660025c62d70e86d045`. The imported packages are
`parser` 0.1.1 and `csgoproto` 0.1.5. This source revision follows the latest
published Python release, `demoparser2` 0.42.2, and includes the subsequent CS2
`fixed8` / `ResourceId_t` decoding, cut-recording trailer framing, FullPacket
string-table and UserCmd delta-chain fixes, and needed-props/dictionary-column
optimizations. It is not a new published Python package version.

The source is stored in `vendor/demoparser`. The import contains the required
Rust sources, generated protocol/map modules, build metadata, documentation, and
the upstream MIT license. It deliberately excludes Git metadata, language
bindings, lockfiles, build products, test demos, update scripts, and the mutable
`GameTracking-CS2` checkout that upstream build scripts would otherwise clone.

For deterministic offline compilation, local packaging patches disable protocol
and map regeneration and add standalone Cargo workspace boundaries. These
patches use only generated Rust files already committed in the audited upstream
revision. Exact scope, redistribution caveats, and patch policy are recorded
beside the sources in `UPSTREAM.md`; source-tree integrity is tracked directly
by Git.

Upstream demoparser already parallelizes work with Rayon. Multithreading is not a
vendoring justification and Vibe does not claim it as one. The audited fork is
kept because the product contract also needs deterministic offline compilation,
hard parser resource/decompression limits and checked decode, the
`player_userids` to `spectator_slot` projection used by POV capture, exact-roster
and identity corrections, and the reviewed performance patches. Pointing Cargo
at a bare upstream Git revision would discard those audited inputs and behavior.

The integrity-pinned demo worker selects this vendored backend by default. Its
adapter uses owned, re-hashed input bytes, bounded parser resources, an event
pass, and a selected-tick roster pass. The in-process engine remains on the
cooperatively cancellable Source 2 backend, and the worker accepts only an explicit
`VIBE_CS_DEMO_BACKEND=cooperative` diagnostic override. Parser errors are returned
by the selected backend without retrying the other implementation. Any future
upstream update must pin and audit a new full commit, repeat the mechanical import,
review licensing and generated inputs, and reapply only still-required local
patches.

## Native FFmpeg SDK

The desktop build links the LGPL shared FFmpeg 8.1.3 SDK from
[BtbN's September 2026 monthly build](https://github.com/BtbN/FFmpeg-Builds/releases/tag/autobuild-2026-09-30-13-08):

- archive: `ffmpeg-n8.1.3-9-g29e619e767-win64-lgpl-shared-8.1.zip`
- reported version: `n8.1.3-9-g29e619e767-20260930`
- SHA-256: `3e47bda1607740550141e37c0e49d1e5182b34699f15adfd137ee266d346811a`

`scripts/bootstrap-ffmpeg-sdk.mjs` verifies the archive against the release's
checksum manifest, installs its headers and import/shared libraries under
`.deps/ffmpeg`, and removes the bundled command-line executables. BtbN retains
month-end builds for two years; ordinary daily build tags expire after 14 days.
The script uses the retained monthly URL instead of the floating `latest` asset.

`ez-ffmpeg` 0.19.3 requires `ffmpeg-next` and `ffmpeg-sys-next` 8.1. The direct
`ffmpeg-next` dependency stays at 8.1.0 because Cargo rejects simultaneously
linking the 8.1 and 9.0 `ffmpeg-sys-next` packages to the same native FFmpeg library.

## Application-managed HLAE runtime

HLAE is not vendored into this repository's Git tree. Desktop builds prepare the pinned portable
archive from the official AdvancedFX GitHub release via `scripts/bootstrap-hlae.mjs` into
`.deps/hlae/v2.193.2/` and bundle it as a Tauri resource under `runtimes/hlae/v2.193.2/`.
AdvancedFX's top-level source repository is MIT-licensed, but that license explicitly excludes
submodules and the working Source 2 hook includes code from the separately maintained
`advancedfx-prop` repository, so public redistribution requires separate license review.

The reviewed runtime is HLAE `v2.193.2`:

- release page: <https://github.com/advancedfx/advancedfx/releases/tag/v2.193.2>
- archive: `hlae_2_193_2.zip`
- size: `9,137,061` bytes
- SHA-256: `44eec643c4abbe2965b17a0b5e0a9afce5cb77f437b1907a5dd359c021e0dd86`
- reviewed detached-signature fingerprint:
  `7707 F418 7976 6E34 1A24 99D3 60C1 5927 55AE 313F`

The fingerprint records the identity used during release review; the application currently enforces
the fixed HTTPS URL, exact byte length, SHA-256, safe archive shape and complete extracted-file
integrity. It does not claim to perform runtime OpenPGP verification. The immutable archive is kept
beside the extracted version so every discovery or launch can rederive and compare every artifact.
Unknown, missing, linked, reparse-point, same-size modified or extra files invalidate the runtime.

HLAE is used only for offline demo movie work. Every launch profile requires `-insecure`, a fresh CS2
process, an isolated per-job config root and managed output paths. The product never attaches HLAE to
an existing CS2 process and never treats a loader exit code as proof that a hook or capture succeeded.

## HLAE-compatible camera sampling

The Rust camera sampler under `crates/hlae/src/camera_sampling` follows the public
math contract in advancedfx v2.191.1, commit
`b97636852b8eecae09285b5a386192bb285638eb`, specifically `shared/AfxMath.h`,
`shared/AfxMath.cpp` and `shared/CamPath.cpp`. Quaternion interpolation adapts
James McEnnan's qspline CC0 routines as used by HLAE; the MIT and CC0 notices are
retained under `crates/hlae/licenses/`. It does not incorporate the proprietary
Source 2 hook or distribute an HLAE executable.

The scalar C2 spline uses an independently expressed first-derivative tridiagonal
solve with zero endpoint velocities. Runtime sampling is pure Rust with per-shot
storage. `scripts/generate-campath-oracle.py` compiles the pinned upstream math
only in a temporary development directory to produce synthetic comparison
fixtures; it requires no C++ toolchain in the application or ordinary CI tests.
