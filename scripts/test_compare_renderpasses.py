import importlib.util
import struct
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("compare-renderpasses.py")
SPEC = importlib.util.spec_from_file_location("compare_renderpasses", SCRIPT)
assert SPEC and SPEC.loader
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def synthetic_exr(payload: bytes = b"pixels", bounds: tuple[int, int, int, int] = (0, 0, 3, 1)) -> bytes:
    zero = bytes([0])
    header = (
        bytes.fromhex("762f3101")
        + bytes([2, 0, 0, 0])
        + b"dataWindow"
        + zero
        + b"box2i"
        + zero
        + struct.pack("<I", 16)
        + struct.pack("<4i", *bounds)
        + zero
    )
    return header + payload


class ExrFallbackTests(unittest.TestCase):
    def test_identical_exr_is_exact_encoded_match_without_decoder(self):
        with tempfile.TemporaryDirectory() as directory:
            reference = Path(directory) / "reference.exr"
            candidate = Path(directory) / "candidate.exr"
            reference.write_bytes(synthetic_exr())
            candidate.write_bytes(synthetic_exr())

            result = MODULE.compare_images(reference, candidate, None, "linear")

        self.assertEqual(result["status"], "ok")
        self.assertEqual(result["comparisonMode"], "encoded-bytes")
        self.assertTrue(result["exactEncodedBytes"])
        self.assertEqual(result["dimensions"], [4, 2])
        self.assertEqual(result["referenceDimensions"], [4, 2])
        self.assertEqual(result["candidateDimensions"], [4, 2])

    def test_different_exr_reports_hashes_and_unsupported_pixels(self):
        with tempfile.TemporaryDirectory() as directory:
            reference = Path(directory) / "reference.exr"
            candidate = Path(directory) / "candidate.exr"
            reference.write_bytes(synthetic_exr(b"reference"))
            candidate.write_bytes(synthetic_exr(b"candidate", bounds=(0, 0, 1, 1)))

            result = MODULE.compare_images(reference, candidate, None, "linear")

        self.assertEqual(result["status"], "unsupported-format")
        self.assertFalse(result["exactEncodedBytes"])
        self.assertEqual(result["referenceDimensions"], [4, 2])
        self.assertEqual(result["candidateDimensions"], [2, 2])
        self.assertFalse(result["dimensionsMatch"])
        self.assertNotEqual(result["referenceSha256"], result["candidateSha256"])


if __name__ == "__main__":
    unittest.main()
