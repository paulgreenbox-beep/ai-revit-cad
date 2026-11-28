"""Independent PDF page/scale checks; requires pypdf, never uses the Rust exporter.

Example: python tools/verify-sheet-pdf.py drawing.pdf --page-mm 420x297
  --line-mm 120 --line-mm 100 --line-mm 140 --line-mm 84 --line-mm 200
Rendering/visual inspection and real-printer scale are separate checks.
"""
from __future__ import annotations
import argparse
import hashlib
import json
import math
from pathlib import Path
from pypdf import PdfReader
from pypdf.generic import ContentStream

def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path)
    parser.add_argument("--page-mm", action="append", required=True)
    parser.add_argument("--line-mm", action="append", type=float, default=[])
    args = parser.parse_args()
    raw = args.pdf.read_bytes()
    reader = PdfReader(args.pdf, strict=True)
    if len(reader.pages) != len(args.page_mm):
        raise ValueError("Unexpected page count")
    rows, all_lengths = [], []
    point_to_mm = 25.4 / 72.0
    for page, dimensions in zip(reader.pages, args.page_mm, strict=True):
        width, height = map(float, dimensions.lower().split("x"))
        measured = [float(page.mediabox.width)*point_to_mm, float(page.mediabox.height)*point_to_mm]
        if any(abs(a-b) > 1e-5 for a, b in zip(measured, [width, height], strict=True)):
            raise ValueError(f"Page size mismatch: {measured}")
        current, lengths, rectangles, widths = None, [], [], []
        for operands, op in ContentStream(page.get_contents(), reader).operations:
            if op == b"cm":
                raise ValueError("Unexpected graphics transform; verifier refuses unmeasured scales")
            if op == b"m":
                current = [float(v)*point_to_mm for v in operands]
            elif op == b"l":
                end = [float(v)*point_to_mm for v in operands]
                if current is None:
                    raise ValueError("Line without a current path")
                lengths.append(math.dist(current, end)); current = end
            elif op == b"re":
                rectangle = [float(v)*point_to_mm for v in operands]
                x, y, w, h = rectangle
                if min(x, y) < -1e-5 or min(w, h) <= 0 or x+w > width+1e-5 or y+h > height+1e-5:
                    raise ValueError(f"Rectangle outside physical page: {rectangle}")
                rectangles.append(rectangle)
            elif op == b"w":
                widths.append(float(operands[0])*point_to_mm)
        if len(rectangles) < 3:
            raise ValueError("Expected page clipping and at least two viewport clips")
        if not widths or any(not (0 < value <= 10) for value in widths):
            raise ValueError("Unexpected physical stroke widths")
        all_lengths.extend(lengths)
        rows.append({"page_mm": measured, "vector_lines": len(lengths), "rectangles": rectangles,
                     "stroke_widths_mm": sorted(set(round(v, 6) for v in widths))})
    for expected in args.line_mm:
        if not any(abs(length-expected) <= 1e-5 for length in all_lengths):
            raise ValueError(f"Analytically expected vector length absent: {expected} mm")
    print(json.dumps({"status":"PASS", "pdf_sha256":hashlib.sha256(raw).hexdigest(), "pages":rows,
                      "independent_expected_line_lengths_mm": args.line_mm,
                      "scope":"PDF structure and physical vector dimensions; no printer, GUI, DWG or engineering acceptance"}, indent=2))

if __name__ == "__main__":
    main()
