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
    @unittest.skipUnless(importlib.util.find_spec("OpenEXR"), "requires the OpenEXR Python bindings")
    def test_openexr_depth_files_have_the_expected_dimensions(self):
        import numpy as np
        import OpenEXR

        with tempfile.TemporaryDirectory() as directory:
            frame = Path(directory) / "depth.exr"
            for width, height, order, compression in [
                (128, 128, OpenEXR.INCREASING_Y, OpenEXR.NO_COMPRESSION),
                (17, 19, OpenEXR.DECREASING_Y, OpenEXR.ZIP_COMPRESSION),
            ]:
                with self.subTest(width=width, height=height):
                    z = np.arange(width * height, dtype=np.float32).reshape(height, width)
                    header = {"lineOrder": order, "compression": compression}
                    OpenEXR.File(header, {"Z": z}).write(str(frame))
                    result = MODULE.encoded_only_result(frame, frame)
                    self.assertEqual(result["status"], "ok")
                    self.assertEqual(result["dimensions"], [width, height])

    def test_exr_header_budget_includes_terminator_and_excludes_pixels(self):
        header = synthetic_exr(b"", bounds=(-2, -1, 1, 0))[:-1]
        attribute = b"notes\0string\0"
        with tempfile.TemporaryDirectory() as directory:
            frame = Path(directory) / "depth.exr"
            for header_size, dimensions in [(65536, [4, 2]), (65537, None)]:
                with self.subTest(header_size=header_size):
                    size = header_size - len(header) - len(attribute) - 4 - 1
                    frame.write_bytes(
                        header + attribute + struct.pack("<i", size) + b"x" * size + b"\0" + bytes(131072)
                    )
                    self.assertEqual(MODULE.exr_dimensions(frame), dimensions)

    def test_identical_corrupt_headers_fail_even_with_matching_hashes(self):
        header = synthetic_exr(b"")[:-1]
        cases = {
            "not EXR": b"broken",
            "truncated version": header[:6],
            "unsupported version": header[:4] + bytes(4) + header[8:] + b"\0",
            "missing terminator": header,
            "truncated attribute": header + b"tail\0string\0" + struct.pack("<i", 7) + b"abc",
            "negative size": header + b"tail\0string\0" + struct.pack("<i", -1) + b"\0",
            "empty type": header + b"tail\0\0" + bytes(5),
            "duplicate window": header + header[8:] + b"\0",
            "inverted window": synthetic_exr(bounds=(2, 0, 1, 0)),
            "overflowing width": synthetic_exr(bounds=(-(2**31), 0, 2**31 - 1, 0)),
            "extreme origin": synthetic_exr(bounds=(2**30 - 1, 0, 2**30 - 1, 0)),
        }
        with tempfile.TemporaryDirectory() as directory:
            frame = Path(directory) / "depth.exr"
            for label, data in cases.items():
                with self.subTest(label=label):
                    frame.write_bytes(data)
                    result = MODULE.encoded_only_result(frame, frame)
                    self.assertEqual(result["referenceSha256"], result["candidateSha256"])
                    self.assertNotEqual(result["status"], "ok")
                    self.assertNotIn("exactRatio", result)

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
