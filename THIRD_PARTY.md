# Third-party software

Vibe CS uses open-source Rust and JavaScript packages through Cargo and pnpm. Exact versions and checksums are recorded in `Cargo.lock` and `pnpm-lock.yaml`.

Demo decoding and bounded cosmetic field rewriting currently use the crates.io `source2-demo` 0.5.10 public parser/writer API under its MIT OR Apache-2.0 license.

The Rust `parser` 0.1.1 and `csgoproto` 0.1.5 packages from LaihoE/demoparser are source-pinned under `vendor/demoparser` at commit `45ca85aeac8fb0de9d385124d2c7fe0e7b8ff0c8` under the MIT license. This source revision follows the `demoparser2` 0.42.0 release. The snapshot consumes protocol/map Rust modules already generated and committed upstream; local packaging patches disable mutable network generation, add a bounded local Rayon pool and hard resource limits, and are covered by the checked-in tree manifest. The integrity-pinned desktop demo worker uses this backend by default, while the in-process recovery parser remains `source2-demo`. The upstream MIT text retains placeholder copyright fields, so redistribution requires release/legal review. See `docs/DEPENDENCY_PROVENANCE.md` and `vendor/demoparser/UPSTREAM.md` for exact provenance, exclusions, hashes, and patch policy.

The Rust media layer uses `ffmpeg-next` 8.1.0 (WTFPL) and `ez-ffmpeg` 0.19.3 (MIT OR Apache-2.0 OR MPL-2.0) to call the FFmpeg libraries in-process. Windows builds use the checksum-verified BtbN FFmpeg 8.1.3 `win64-lgpl-shared` SDK under LGPL v2.1-or-later; its license is bundled with the application. The selected LGPL build includes NVENC, Intel QSV, AMD AMF, Media Foundation, and OpenH264 encoders but excludes GPL-only libx264/libx265. Steam and CS2 AppID 730 discovery use `steamlocate` 2.1.1 (MIT) and still validate the resolved executable before launch.

Local BGM rhythm analysis uses `rustfft` 6.4.1 (MIT OR Apache-2.0) for spectral-flux onset and tempo features after in-process libav decoding. It does not invoke an audio-analysis executable or download a model.

The Windows adapter uses Microsoft's `windows` Rust crate under its MIT OR Apache-2.0 license to call documented Win32 APIs without shell command construction.

Compiled radar and material textures are decoded with `lz4_flex` (MIT), `png` (MIT OR Apache-2.0), and `texture2ddecoder` (MIT OR Apache-2.0).

The unsigned BC6H block decoder in `crates/source-assets/src/bc6h.rs`, used to bake light probes, is vendored from `texture2ddecoder` 0.1.2 (MIT OR Apache-2.0, used under MIT; its BC codecs derive from Perfare/AssetStudio, MIT) with two faults fixed. The notice is at `crates/source-assets/licenses/texture2ddecoder-MIT.txt`.

The readers for compiled Source 2 resources in `crates/source-assets` (resource container, binary KV3, texture metadata, world and clutter placement, entity placement, spawn poses and skies, both model buffer layouts, material parameters, and collision shapes) are written in Rust with ValveResourceFormat (MIT) as the format reference; small routines such as the packed clutter rotation follow it closely. Source files that follow a particular revision name it, and the license is at `crates/source-assets/licenses/ValveResourceFormat-MIT.txt`. No ValveResourceFormat source files and no game assets are vendored. The map preview's layer blend, water, lighting and tonemap shaders in `apps/web/src/domain/scene3d` follow ValveResourceFormat's shaders, so its notice also ships with the web bundle as `apps/web/public/licenses/ValveResourceFormat-MIT.txt`.

Compressed model vertex and index buffers are decoded by `meshoptimizer-rs` 0.2.20 (MIT; Copyright (c) 2016-2026 Arseny Kapoulkine, original Rust contributions Copyright (c) 2026 meshoptimizer-rs contributors), a Rust port of meshoptimizer built without its `simd` feature. Test vectors copied from meshoptimizer are covered by `crates/source-assets/licenses/meshoptimizer-MIT.txt`.

Loose radar files and managed playback launch paths are compared by operating-system file identity through `same-file` (MIT OR Unlicense), so a path cannot silently resolve to a different file between validation and use.

Managed editor-file quarantine and playback-cache operations use Bytecode Alliance `cap-std` (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) so journal, move, restore, publish, validation, and cleanup remain relative to opened directory capabilities on Windows and Unix.

The editing workspace uses `flexlayout-react` 0.11.1 (MIT) for dockable panels. The Project Timeline is implemented by Vibe CS over its canonical Editing Document, and final media is produced by the bounded Rust/FFmpeg pipeline.

The desktop interface sets its type in Barlow and Barlow Condensed (SIL Open Font License 1.1) by Jeremy Tribby. Five static faces — Barlow Regular/Medium/Bold and Barlow Condensed Regular/SemiBold, all version 1.408 — are checked into `apps/web/public/fonts/` as unsubsetted woff2 and loaded by `@font-face` from the application origin. No webfont service is contacted: the desktop content security policy allows fonts only from `'self'`, so a hosted stylesheet would fail closed to the system stack instead of failing loudly. The OFL text ships beside the files at `apps/web/public/fonts/OFL.txt`, and `docs/DEPENDENCY_PROVENANCE.md` records the upstream commits and per-file hashes.

Confirmation tokens for bounded application proposals use RustCrypto `hmac` (MIT OR Apache-2.0) with `sha2`. Session and confirmation key material is obtained through `getrandom` (MIT OR Apache-2.0).

Before redistributing a packaged build, generate a dependency license report and include the applicable notices. If FFmpeg is bundled, its build configuration determines the corresponding LGPL or GPL obligations.
