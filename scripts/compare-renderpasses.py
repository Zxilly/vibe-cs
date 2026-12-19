#!/usr/bin/env python3
"""Compare official CS2 and Vibe CS render-pass image directories.

The comparison is intentionally stricter than a browser screenshot check. It
requires matching provenance manifests for the two capture directories and
reports encoded-byte and linear-light error for every pass. The tool only
reads files and never launches CS2 or changes Steam state.

Examples
--------
python scripts/compare-renderpasses.py \
  --reference captures/cs2/tick-118000 \
  --candidate captures/vibe-cs/tick-118000 \
  --reference-manifest captures/cs2/tick-118000/manifest.json \
  --candidate-manifest captures/vibe-cs/tick-118000/manifest.json \
  --diff-dir captures/diff/tick-118000 \
  --out captures/diff/tick-118000/report.json \
  --fail-on --max-linear-mae 0.001 --min-exact-ratio 0.995

The script uses Pillow for PNG decoding and diff output.  It does not launch
CS2 or mutate Steam state.  Capture launch/isolation remains the responsibility
of the HLAE harness.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import statistics
import struct
import sys
from pathlib import Path
from typing import Any

try:
    from PIL import Image, ImageChops, ImageFilter, ImageOps, ImageStat
except ImportError as exc:  # pragma: no cover - exercised by the CLI only
    raise SystemExit("Pillow is required: python -m pip install pillow") from exc


PASS_SUFFIXES = {".png", ".tga", ".exr", ".jpg", ".jpeg"}
IGNORED_PARTS = {"diff", "__pycache__"}
IDENTITY_FIELDS = (
    "gameBuild",
    "demoSha256",
    "map",
    "tick",
    "camera",
    "resolution",
    "fps",
    "colorSpace",
)
METADATA_NAMES = ("renderpass.json", "capture.json", "metadata.json", "manifest.json")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def discover(root: Path) -> dict[str, Path]:
    """Return pass paths keyed by relative POSIX path, excluding sidecars."""
    result: dict[str, Path] = {}
    for path in root.rglob("*"):
        if not path.is_file() or path.suffix.lower() not in PASS_SUFFIXES:
            continue
        relative = path.relative_to(root).as_posix()
        if any(part in IGNORED_PARTS for part in Path(relative).parts):
            continue
        if relative in result:
            raise ValueError(f"duplicate pass path: {relative}")
        result[relative] = path
    return result


def load_manifest(path: Path | None) -> dict[str, Any]:
    if path is None:
        return {}
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"manifest must be a JSON object: {path}")
    return value


def manifest_errors(manifest: dict[str, Any], label: str) -> list[str]:
    errors: list[str] = []
    for field in IDENTITY_FIELDS:
        if field not in manifest:
            errors.append(f"{label} manifest is missing {field}")
    resolution = manifest.get("resolution")
    if resolution is not None and (
        not isinstance(resolution, list)
        or len(resolution) != 2
        or any(not isinstance(value, int) or value <= 0 for value in resolution)
    ):
        errors.append(f"{label} manifest resolution must be [positive integer width, height]")
    if "tick" in manifest and not isinstance(manifest["tick"], (int, float)):
        errors.append(f"{label} manifest tick must be numeric")
    if "fps" in manifest and (
        not isinstance(manifest["fps"], (int, float)) or manifest["fps"] <= 0
    ):
        errors.append(f"{label} manifest fps must be positive")
    if "camera" in manifest and not isinstance(manifest["camera"], dict):
        errors.append(f"{label} manifest camera must be an object")
    if "colorSpace" in manifest and not isinstance(manifest["colorSpace"], str):
        errors.append(f"{label} manifest colorSpace must be a string")
    if "demoSha256" in manifest and (
        not isinstance(manifest["demoSha256"], str)
        or len(manifest["demoSha256"]) != 64
        or any(character not in "0123456789abcdefABCDEF" for character in manifest["demoSha256"])
    ):
        errors.append(f"{label} manifest demoSha256 must be a 64-character hexadecimal digest")
    return errors


def compare_manifests(
    reference: dict[str, Any], candidate: dict[str, Any], *, require: bool
) -> list[str]:
    if not reference and not candidate and not require:
        return []
    errors = manifest_errors(reference, "reference") + manifest_errors(candidate, "candidate")
    if require and (not reference or not candidate):
        errors.append("both reference and candidate manifests are required for --fail-on")
    if reference and candidate:
        for field in IDENTITY_FIELDS:
            if field in reference and field in candidate and canonical(reference[field]) != canonical(candidate[field]):
                errors.append(
                    f"manifest mismatch for {field}: "
                    f"reference={reference[field]!r}, candidate={candidate[field]!r}"
                )
    return errors


def load_capture_metadata(root: Path, explicit: Path | None) -> dict[str, Any]:
    """Load per-capture metadata when present, without guessing from filenames."""
    path = explicit
    if path is None:
        path = next((root / name for name in METADATA_NAMES if (root / name).is_file()), None)
    if path is None:
        return {}
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"capture metadata must be a JSON object: {path}")
    return value


def metadata_mismatches(
    reference: dict[str, Any], candidate: dict[str, Any], contract: dict[str, Any]
) -> list[str]:
    """Reject captures that do not describe the same deterministic frame."""
    errors: list[str] = []
    fields = (
        "gameBuild", "demoSha256", "map", "tick", "frame", "camera", "fov",
        "resolution", "fps", "colorSpace", "alphaMode",
    )
    for field in fields:
        ref_value = reference.get(field, contract.get(field))
        candidate_value = candidate.get(field, contract.get(field))
        if ref_value is not None and candidate_value is not None and canonical(ref_value) != canonical(candidate_value):
            errors.append(f"metadata {field} differs between reference and candidate")
        if field in contract:
            if ref_value is not None and canonical(ref_value) != canonical(contract[field]):
                errors.append(f"reference metadata {field} differs from manifest")
            if candidate_value is not None and canonical(candidate_value) != canonical(contract[field]):
                errors.append(f"candidate metadata {field} differs from manifest")
    return errors


def canonical(value: Any) -> Any:
    if isinstance(value, dict):
        return {key: canonical(value[key]) for key in sorted(value)}
    if isinstance(value, list):
        return [canonical(item) for item in value]
    return value


def percentile(values: list[int], fraction: float) -> int:
    if not values:
        return 0
    ordered = sorted(values)
    index = (len(ordered) - 1) * fraction
    lower = math.floor(index)
    upper = math.ceil(index)
    if lower == upper:
        return ordered[lower]
    return round(ordered[lower] + (ordered[upper] - ordered[lower]) * (index - lower))


def exr_dimensions(path: Path) -> list[int] | None:
    """Read an OpenEXR data-window size without requiring an EXR decoder.

    Pillow builds in CI commonly omit OpenEXR support.  The header is still
    useful for proving that two depth captures have the same extent, and the
    encoded-byte fallback below can establish an exact match when their SHA256
    digests are equal.  Malformed or non-EXR input deliberately returns None.
    """
    try:
        with path.open("rb") as stream:
            if stream.read(4) != b"\x76\x2f\x31\x01":
                return None
            stream.read(4)  # version and flags
            while True:
                name = bytearray()
                while True:
                    byte = stream.read(1)
                    if not byte:
                        return None
                    if byte == b"\0":
                        break
                    name.extend(byte)
                if not name:
                    break
                type_name = bytearray()
                while True:
                    byte = stream.read(1)
                    if not byte:
                        return None
                    if byte == b"\0":
                        break
                    type_name.extend(byte)
                size_bytes = stream.read(4)
                if len(size_bytes) != 4:
                    return None
                size = struct.unpack("<I", size_bytes)[0]
                value = stream.read(size)
                if len(value) != size:
                    return None
                if name == b"dataWindow" and type_name == b"box2i" and size == 16:
                    x_min, y_min, x_max, y_max = struct.unpack("<4i", value)
                    width, height = x_max - x_min + 1, y_max - y_min + 1
                    if width > 0 and height > 0:
                        return [width, height]
    except (OSError, struct.error):
        return None
    return None


def encoded_only_result(reference: Path, candidate: Path) -> dict[str, Any]:
    """Return a deterministic result when pixel decoding is unavailable."""
    reference_hash = sha256(reference)
    candidate_hash = sha256(candidate)
    reference_dimensions = exr_dimensions(reference)
    candidate_dimensions = exr_dimensions(candidate)
    if reference_hash == candidate_hash:
        result: dict[str, Any] = {
            "status": "ok",
            "comparisonMode": "encoded-bytes",
            "exactEncodedBytes": True,
            "referenceSha256": reference_hash,
            "candidateSha256": candidate_hash,
            "exactRatio": 1.0,
            "changedRatio": 0.0,
            "meanAbsoluteChannelError": 0.0,
            "meanAbsoluteLinearRgbError": 0.0,
            "rmseRgb": 0.0,
            "edgeMeanAbsoluteError": 0.0,
        }
        if reference_dimensions:
            result["dimensions"] = reference_dimensions
            result["pixels"] = reference_dimensions[0] * reference_dimensions[1]
        if reference_dimensions:
            result["referenceDimensions"] = reference_dimensions
        if candidate_dimensions:
            result["candidateDimensions"] = candidate_dimensions
        return result
    result = {
        "status": "unsupported-format",
        "comparisonMode": "encoded-bytes",
        "exactEncodedBytes": False,
        "error": "EXR comparison requires an EXR-capable Pillow build or conversion to PNG/TGA before comparison",
        "referenceSha256": reference_hash,
        "candidateSha256": candidate_hash,
    }
    if reference_dimensions:
        result["referenceDimensions"] = reference_dimensions
    if candidate_dimensions:
        result["candidateDimensions"] = candidate_dimensions
    if reference_dimensions and candidate_dimensions:
        result["dimensionsMatch"] = reference_dimensions == candidate_dimensions
    return result


def compare_images(
    reference: Path, candidate: Path, diff_path: Path | None, colour_space: str
) -> dict[str, Any]:
    try:
        ref_image = Image.open(reference)
        candidate_image = Image.open(candidate)
    except (OSError, ValueError) as exc:
        if reference.suffix.lower() == ".exr" or candidate.suffix.lower() == ".exr":
            return encoded_only_result(reference, candidate)
        raise
    with ref_image, candidate_image:
        ref = ref_image.convert("RGBA")
        actual = candidate_image.convert("RGBA")
        if ref.size != actual.size:
            return {
                "status": "dimension-mismatch",
                "referenceDimensions": list(ref.size),
                "candidateDimensions": list(actual.size),
                "referenceSha256": sha256(reference),
                "candidateSha256": sha256(candidate),
            }
        ref_bytes = ref.tobytes()
        actual_bytes = actual.tobytes()
        pixels = ref.width * ref.height
        if ref_bytes == actual_bytes:
            if diff_path:
                diff_path.parent.mkdir(parents=True, exist_ok=True)
                Image.new("RGBA", ref.size, (0, 0, 0, 0)).save(diff_path)
            return {
                "status": "ok",
                "dimensions": [ref.width, ref.height],
                "pixels": pixels,
                "exactPixels": pixels,
                "exactRatio": 1.0,
                "within1Ratio": 1.0,
                "within3Ratio": 1.0,
                "changedPixels": 0,
                "changedRatio": 0.0,
                "meanAbsoluteChannelError": 0.0,
                "meanAbsoluteLumaError": 0.0,
                "meanAbsoluteLinearRgbError": 0.0,
                "rmseRgb": 0.0,
                "edgeMeanAbsoluteError": 0.0,
                "p95PeakChannelError": 0,
                "p99PeakChannelError": 0,
                "maxPeakChannelError": 0,
                "alphaExactRatio": 1.0,
                "changedBounds": None,
                "referenceSha256": sha256(reference),
                "candidateSha256": sha256(candidate),
            }
        exact = within1 = within3 = changed = 0
        alpha_exact = 0
        channel_total = 0
        linear_total = 0.0
        squared_total = 0.0
        luma_total = 0.0
        deltas: list[int] = []
        x_min, y_min, x_max, y_max = ref.width, ref.height, -1, -1
        diff = Image.new("RGBA", ref.size, (0, 0, 0, 0)) if diff_path else None
        diff_pixels = diff.load() if diff else None
        for offset in range(0, len(ref_bytes), 4):
            index = offset // 4
            x, y = index % ref.width, index // ref.width
            channels = [abs(ref_bytes[offset + channel] - actual_bytes[offset + channel]) for channel in range(4)]
            peak = max(channels)
            deltas.append(peak)
            if peak == 0:
                exact += 1
            else:
                changed += 1
                x_min, y_min = min(x_min, x), min(y_min, y)
                x_max, y_max = max(x_max, x), max(y_max, y)
            if peak <= 1:
                within1 += 1
            if peak <= 3:
                within3 += 1
            if channels[3] == 0:
                alpha_exact += 1
            channel_total += sum(channels[:3])
            ref_luma = 0.2126 * ref_bytes[offset] + 0.7152 * ref_bytes[offset + 1] + 0.0722 * ref_bytes[offset + 2]
            actual_luma = 0.2126 * actual_bytes[offset] + 0.7152 * actual_bytes[offset + 1] + 0.0722 * actual_bytes[offset + 2]
            luma_total += abs(ref_luma - actual_luma)
            if diff_pixels is not None:
                intensity = min(255, peak * 8)
                diff_pixels[x, y] = (255, intensity, 0, 255 if peak else 0)
            for channel in range(3):
                ref_srgb = ref_bytes[offset + channel] / 255.0
                actual_srgb = actual_bytes[offset + channel] / 255.0
                if colour_space.lower() in {"srgb", "s-rgb", "display-srgb"}:
                    ref_linear = ref_srgb / 12.92 if ref_srgb <= 0.04045 else ((ref_srgb + 0.055) / 1.055) ** 2.4
                    actual_linear = actual_srgb / 12.92 if actual_srgb <= 0.04045 else ((actual_srgb + 0.055) / 1.055) ** 2.4
                else:
                    ref_linear, actual_linear = ref_srgb, actual_srgb
                linear_total += abs(ref_linear - actual_linear)
                squared_total += (ref_linear - actual_linear) ** 2
        if diff is not None:
            diff_path.parent.mkdir(parents=True, exist_ok=True)
            diff.save(diff_path)
        ref_edge = ImageOps.grayscale(ref).filter(ImageFilter.FIND_EDGES)
        actual_edge = ImageOps.grayscale(actual).filter(ImageFilter.FIND_EDGES)
        edge_delta = ImageStat.Stat(ImageChops.difference(ref_edge, actual_edge)).mean[0] / 255.0
        return {
            "status": "ok",
            "dimensions": [ref.width, ref.height],
            "pixels": pixels,
            "exactPixels": exact,
            "exactRatio": exact / pixels,
            "within1Ratio": within1 / pixels,
            "within3Ratio": within3 / pixels,
            "changedPixels": changed,
            "changedRatio": changed / pixels,
            "meanAbsoluteChannelError": channel_total / (pixels * 3),
            "meanAbsoluteLumaError": luma_total / pixels,
            "meanAbsoluteLinearRgbError": linear_total / (pixels * 3),
            "colourSpace": "sRGB->linear" if colour_space.lower() in {"srgb", "s-rgb", "display-srgb"} else "linear",
            "rmseRgb": math.sqrt(squared_total / (pixels * 3)),
            "edgeMeanAbsoluteError": edge_delta,
            "p95PeakChannelError": percentile(deltas, 0.95),
            "p99PeakChannelError": percentile(deltas, 0.99),
            "maxPeakChannelError": max(deltas, default=0),
            "alphaExactRatio": alpha_exact / pixels,
            "changedBounds": None if changed == 0 else [x_min, y_min, x_max, y_max],
            "referenceSha256": sha256(reference),
            "candidateSha256": sha256(candidate),
        }


def evaluate(result: dict[str, Any], args: argparse.Namespace) -> list[str]:
    failures: list[str] = []
    if result.get("status") != "ok":
        return [result["status"]]
    if args.max_mae is not None and result["meanAbsoluteChannelError"] > args.max_mae:
        failures.append(f"meanAbsoluteChannelError {result['meanAbsoluteChannelError']:.5f} > {args.max_mae}")
    if args.max_linear_mae is not None and result["meanAbsoluteLinearRgbError"] > args.max_linear_mae:
        failures.append(
            f"meanAbsoluteLinearRgbError {result['meanAbsoluteLinearRgbError']:.7f} > {args.max_linear_mae}"
        )
    if args.min_exact_ratio is not None and result["exactRatio"] < args.min_exact_ratio:
        failures.append(f"exactRatio {result['exactRatio']:.6f} < {args.min_exact_ratio}")
    if args.max_changed_ratio is not None and result["changedRatio"] > args.max_changed_ratio:
        failures.append(f"changedRatio {result['changedRatio']:.6f} > {args.max_changed_ratio}")
    if args.max_rmse is not None and result["rmseRgb"] > args.max_rmse:
        failures.append(f"rmseRgb {result['rmseRgb']:.6f} > {args.max_rmse}")
    if args.max_edge_mae is not None and result["edgeMeanAbsoluteError"] > args.max_edge_mae:
        failures.append(f"edgeMeanAbsoluteError {result['edgeMeanAbsoluteError']:.6f} > {args.max_edge_mae}")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, help="Use one manifest for both sides")
    parser.add_argument("--reference-manifest", type=Path)
    parser.add_argument("--candidate-manifest", type=Path)
    parser.add_argument("--reference-meta", type=Path)
    parser.add_argument("--candidate-meta", type=Path)
    parser.add_argument("--diff-dir", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--max-mae", type=float)
    parser.add_argument("--max-linear-mae", type=float)
    parser.add_argument("--min-exact-ratio", type=float)
    parser.add_argument("--max-changed-ratio", type=float)
    parser.add_argument("--max-rmse", type=float)
    parser.add_argument("--max-edge-mae", type=float)
    parser.add_argument("--fail-on", action="store_true", help="return exit code 1 when a pass or threshold fails")
    args = parser.parse_args()
    reference = args.reference.resolve()
    candidate = args.candidate.resolve()
    if not reference.is_dir() or not candidate.is_dir():
        raise SystemExit("reference and candidate must both be directories")
    if args.manifest and (args.reference_manifest or args.candidate_manifest):
        raise SystemExit("use --manifest or the two side-specific manifest options, not both")
    reference_manifest = load_manifest(args.reference_manifest or args.manifest)
    candidate_manifest = load_manifest(args.candidate_manifest or args.manifest)
    manifest_errors = compare_manifests(reference_manifest, candidate_manifest, require=args.fail_on)
    # A single shared contract is still useful for validating sidecar metadata,
    # while the two manifests remain the source of truth for capture identity.
    contract = reference_manifest if reference_manifest == candidate_manifest else {}
    reference_meta = load_capture_metadata(reference, args.reference_meta)
    candidate_meta = load_capture_metadata(candidate, args.candidate_meta)
    metadata_errors = metadata_mismatches(reference_meta, candidate_meta, contract)
    reference_passes = discover(reference)
    candidate_passes = discover(candidate)
    missing = sorted(set(reference_passes) - set(candidate_passes))
    extra = sorted(set(candidate_passes) - set(reference_passes))
    report: dict[str, Any] = {
        "schema": "vibe-cs.renderpass-comparison.v2",
        "reference": str(reference),
        "candidate": str(candidate),
        "contract": canonical(contract),
        "referenceManifest": canonical(reference_manifest),
        "candidateManifest": canonical(candidate_manifest),
        "manifestErrors": manifest_errors,
        "referenceMetadata": canonical(reference_meta),
        "candidateMetadata": canonical(candidate_meta),
        "metadataErrors": metadata_errors,
        "missingPasses": missing,
        "extraPasses": extra,
        "passes": {},
    }
    failures = [*manifest_errors, *metadata_errors]
    if not reference_passes:
        failures.append("reference capture contains no supported render-pass images")
    if not candidate_passes:
        failures.append("candidate capture contains no supported render-pass images")
    if missing:
        failures.append(f"missing passes: {', '.join(missing)}")
    if extra:
        failures.append(f"extra passes: {', '.join(extra)}")
    for name in sorted(set(reference_passes) & set(candidate_passes)):
        # Preserve nested render-pass directories. HLAE commonly emits
        # screen/00000.tga and depth/00000.tga, which must not overwrite one
        # another in the diff output.
        diff_path = args.diff_dir / Path(name).with_suffix(".diff.png") if args.diff_dir else None
        colour_space = str(reference_manifest.get("colorSpace", reference_meta.get("colorSpace", "srgb")))
        result = compare_images(reference_passes[name], candidate_passes[name], diff_path, colour_space)
        report["passes"][name] = result
        failures.extend(f"{name}: {failure}" for failure in evaluate(result, args))
        if reference_manifest and result.get("status") == "ok" and reference_manifest.get("resolution"):
            if result["dimensions"] != reference_manifest["resolution"]:
                failures.append(f"{name}: dimensions do not match manifest resolution")
    report["summary"] = {
        "passCount": len(report["passes"]),
        "failed": bool(failures),
        "failures": failures,
        "meanByteMae": statistics.fmean(
            result["meanAbsoluteChannelError"]
            for result in report["passes"].values()
            if result.get("status") == "ok"
        )
        if any(result.get("status") == "ok" for result in report["passes"].values())
        else None,
        "meanLinearMae": statistics.fmean(
            result["meanAbsoluteLinearRgbError"]
            for result in report["passes"].values()
            if result.get("status") == "ok"
        )
        if any(result.get("status") == "ok" for result in report["passes"].values())
        else None,
    }
    document = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(document, encoding="utf-8")
    else:
        print(document, end="")
    if failures:
        print("renderpass comparison failed:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
    return 1 if args.fail_on and failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
