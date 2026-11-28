# drawing_sheets

MIT pure Rust paper-space domain. The existing Core Document owns `SheetSet`, ID allocation, commands, history and native persistence. This crate owns no second Document, files, converter process, GUI or solver.

Stable public DTOs and function signatures are recorded in [contract.md](contract.md); fields are in `src/model.rs`.

## Stage A source behavior

- A4 through A0 in either orientation, custom millimetre pages, generic borders/title blocks and paper annotations.
- Multiple reference-only viewports with independent metre-space center, 1:N scale, rotation, hidden layers, physical print style and an explicit scale lock.
- Immutable source resolution through the existing `DraftDrawing` or `DraftViewDefinition` identity. Geometry is transient export data; it is not persisted in a sheet.
- Exact line transformation `paper_mm = viewport_center_mm + R*(model_m-center_m)*(1000/N)`. Resizing/moving the paper rectangle does not change N. Input model geometry is already metres; import unit metadata is not applied again.
- Analytic line clipping and hard PDF clipping paths. Source circles/arcs/bulges become vector cubic curves in PDF; the approximation is an explicit loss, with subdivisions no larger than 45 degrees.
- Deterministic multipage PDF with physical MediaBox dimensions, stroke widths in millimetres, stable page ordering and no generated timestamp/randomness.

The uniform viewport `PrintStyle` is an explicit print setting. Screen `DraftStyle.width_px` is not converted into a physical line weight. Original source-layer visibility and per-viewport hidden layer IDs are respected.

`compile_sheets` returns paper primitives for preview plus source bindings and losses. It resolves each exact reference once within one call and requires consistent document identity/revision. The adapter must supply a real Core SHA-256 source fingerprint; a legacy LabDocument FNV fingerprint is not relabelled as SHA-256.

## Text and losses

The initial PDF font is built-in Helvetica with printable ASCII only. Unsupported Cyrillic/Unicode/control text produces `unicode_text_omitted` and a visible `[TEXT OMITTED]` marker; the source text remains in the durable model and bounded loss report. Text that cannot conservatively fit its paper region produces `text_layout_overflow`. Missing sources produce an explicit placeholder and loss. Invalid or oversized source data is refused.

`PdfOptions::default()` is strict: any recorded loss returns `SheetsError::LossRefused` before PDF bytes are produced. Explicit `allow_lossy: true` returns `ExportStatus::Partial` and all recorded losses. A lossless ASCII line-only fixture can return `Complete`; that status describes this export's supported representation, not native/GUI, DWG, normative or engineering acceptance.

No third-party font or ODA binary is embedded or redistributed by this crate. Unicode font embedding, DWG conversion and broader CAD text/dimension/block/hatch/layout support require their own checks. The generic title block does not claim ESKD/SPDS compliance.

## Bounds and verification

State and commands validate positive typed decimal-string IDs, duplicate maps, references, revisions, paper-fit and finite numeric ranges. Aggregate limits are checked before candidate-state clones and primitive/cache growth where possible. The public contract records the fixed limits. Transport/parser byte budgets remain the caller's responsibility.

Source tests independently exercise 5 metres printed as 100 mm at 1:50 and 50 mm at 1:100; rotation, clipping, changed source fingerprints, imported-unit normalization, locked scale, atomic failure, multipage MediaBox/xref/stream lengths, deterministic bytes and explicit text losses.

Root runs the focused `drawing_sheets` gate, Core transaction/undo-redo/native checks, and actual PDF generation/reopen/render inspection. Tech authored source/tests only and did not execute Cargo, exports, GUI or solver checks. A compile or unit-test pass alone does not verify the final printed artifact.
