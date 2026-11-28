# Simple DXF `TEXT` Unicode contract

This crate has a narrow typed preview/export path for one-line model-space DXF
`TEXT`. It does not add a text entity to `drafting_core::ImportBatch`.

## Supported data

`DxfText` carries decoded content, a canonical-metre insertion point and
height, rotation in radians, layer and style names, and the source DXF handle.
The importer accepts only visible, planar, baseline-left `TEXT` with zero
generation flags, width factor 1, zero oblique angle and thickness, default XY
extrusion, and absent/BYLayer entity color. It reads the documented `TEXT` string,
insertion, height, rotation, style, and justification groups. Other `TEXT`
configuration is reported as a critical `unsupported_text_feature` loss.

The strict byte preflight validates group-1 escape sequences before the pinned
tag parser can permissively decode them. It accepts `\U+hhhh` with exactly four
hexadecimal digits, rejects malformed escapes, surrogate values, Unicode
controls, invalid UTF-8, and non-BMP content, and never substitutes a replacement
character. Raw UTF-8 is accepted only in group 1 of model-space `TEXT` when the
file declares exactly one known modern `$ACADVER`: `AC1021`, `AC1024`, `AC1027`,
or `AC1032`. Raw UTF-8 in MTEXT, layer names, other groups, or legacy-version
files is rejected; legacy single-byte encodings and CIF decoding are unsupported.
Unicode escape handling outside `TEXT` remains the previous parser behavior and
is not broadened by this change. Input retains
the adapter's 8 MiB, 200,000-tag, 16 KiB-line limits; each text value is capped
at 2,048 bytes and the combined geometry/text entity budget is 20,000.
Canonical insertion coordinates and text height are also bounded to the Core
geometry limit of 1e12 metres. Rotations must convert to a finite DXF degree
value; invalid numeric payloads are rejected or reported as critical losses.

`export_dxf_with_texts` writes only `STANDARD`-style simple `TEXT`, with ASCII
`\U+hhhh` control sequences and an `AC1021` header when it writes text. It
exports `txt.shx`, default style/alignment fields, and by-layer color. Unsupported
styles or invalid text are omitted from preview output with critical losses;
normal export is gated unless the caller explicitly accepts critical losses.
Source handles remain preview provenance and are not reused. The report warns
that font glyph coverage and rendered appearance were not verified.

Import preview stores text in `ImportPreview.texts` and adds a critical
`text_not_applied_to_core_batch` loss for each supported text item. Therefore
default `can_apply` stays false. An explicit critical-loss acceptance can apply
the other supported geometry, but `to_batch` still contains no text. Callers
must not treat that as text application.

MTEXT formatting/chunk assembly, text styles other than `STANDARD`, SHX/TTF
rendering, blocks, layouts, and unsupported document sections are not covered
by this contract. Existing unsupported-section and other critical loss gates
remain in force. No native DWG viewer acceptance is claimed by this source
change.

## Autodesk references

- [Group Code Value Types Reference (DXF)](https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-DXF/files/GUID-2553CF98-44F6-4828-82DD-FE3BC7448113.htm): string encodings, UTF-8 support from AutoCAD 2007 DXF onward, and Unicode control sequences.
- [HEADER Section Group Codes (DXF)](https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-DXF/files/GUID-A85E8E67-27CD-4C59-BE61-4DC9FADBE74A.htm): official `$ACADVER` codes and AutoCAD release mappings used by the raw UTF-8 allowlist.
- [TEXT (DXF)](https://help.autodesk.com/cloudhelp/2023/ENU/AutoCAD-DXF/files/GUID-62E5383D-8A14-47B4-BFC4-35824CAE8363.htm): `TEXT` group codes and default/unsupported justification behavior.
- [MTEXT (DXF)](https://help.autodesk.com/cloudhelp/2020/ENU/AutoCAD-DXF/files/GUID-5E5DB93B-F8D3-4433-ADF7-E92E250D2BAB.htm): additional text-content and formatting fields intentionally outside this subset.
- [STYLE (DXF)](https://help.autodesk.com/cloudhelp/2018/ENU/AutoCAD-DXF/files/GUID-EF68AF7C-13EF-45A1-8175-ED6CE66C8FC9.htm): text-style table record group codes.

Source-level tests have been added for Unicode escape validation, modern raw
UTF-8 import scope, typed TEXT preview/provenance, unsupported alignment/style,
and escaped Unicode round-trip. They have not been run in this task.
