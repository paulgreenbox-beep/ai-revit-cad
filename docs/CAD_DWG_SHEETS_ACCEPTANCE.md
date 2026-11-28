# CAD-DWG-SHEETS-001 acceptance scope

Local prototype branch: `feature/cad-dwg-sheets-001`, based on public commit
`75972126b4a52de1b41141bdc9082d89512b7040`. This matrix is separate from all
historical GEO/Foundation/Structural and public-baseline validation records.
Exact final source, executable identities, logs and artifact hashes belong to
the local delivery record under `artifacts/cad-dwg-sheets-001/delivery`.

| Stage | Status | Evidence and remaining boundary |
|---|---|---|
| A — Sheet Core / paper references / two viewports / PDF | PARTIAL | Typed IDs, source references, scales, clipping, Native8 history and new-process CLI Save/Open, physical-size vector PDFs. BIM-source projection and automatic structural-configurator drawings are unavailable; the example uses manually authored model drawings. Native editing remains unobserved. |
| B — External DWG adapter | PARTIAL | Real ODA 27.9 / ACAD2018 passes four analytic mm/metre round trips, including production DXF export. Preview losses and owned-process guards are recorded. Actual Document import/export through the desktop has not been exercised. |
| C — Blocks / text / dimensions / hatches / DXF layouts | FAIL | Full import/render/export for these requested types is not implemented. Metadata inspection and explicit loss/refusal are available and must not be counted as entity support. |
| D — Native / independent CAD program | NOT_TESTED | No qualified action profile for this exact CAD/Makepad source; no real UI create/edit/Save/Open or rendering in another CAD application. |

## Supported evidence

| Check | Status | Scope |
|---|---|---|
| One Document, stable sheet/view IDs, common Undo/Redo and persistence | PASS | Selected Core tests and separate CLI processes; no UI proof |
| Viewports reference source geometry; extra page does not duplicate it | PASS | Two drawings / 18 entities remain unchanged when adding a third viewport on the second page |
| A3 landscape, 1:100 plan and 1:50 section | PASS | 420 x 297 mm; independent PDF checks find 120/100 mm plan dimensions and 140/84/200 mm section dimensions |
| Multipage output and physical print widths | PASS | A3 plus A4 portrait 210 x 297 mm; 0.35 mm print strokes; deterministic bytes after reopen |
| PDF clipping and print preview helpers | PARTIAL | PDF clip operators and stroke polygons checked; actual native pixels unobserved |
| ASCII paper text / richer typography | PARTIAL | ASCII PDF supported; Unicode is reported and refused by strict export. Native preview deliberately omits paper text |
| Polyline print joins | PARTIAL | Rectangle square joins preserved; proven straight open chains supported. Other/uncertain polyline joins are explicit losses |
| DWG synthetic analytic geometry and mm/metre units | PASS | LINE / CIRCLE / ARC / straight LWPOLYLINE, four entities per case; 1e-6 m and 1e-8 rad comparison tolerances |
| Original DXF/DWG byte preservation | PASS | Generated originals retained; SHA-256 checked before/after conversion |
| Default import loss gate | PASS | Real converted files remain blocked by critical losses; synthetic opted-in preview never applies a Document command |
| General DWG fidelity, arbitrary DWG validity, signatures, rich entities | NOT_TESTED | Six-byte DWG signature observation and a successful subprocess do not prove these |
| Bounds, timeout and unexpected sidecars | PASS | Selected unit tests and separately labelled mock process cases; mock is not ODA qualification |
| Protected engineering kernels and SDK | PASS | Source identity comparison only; no inherited solver/GPU/native acceptance transferred |

The read-only Toolkit adoption receipt was an evidence-only call with no CAD
app. Its MCP child exited 1 and normal MCP close was false. It establishes no
native CAD action path. Compatibility with this Makepad revision, a new trusted
profile and real owned runtime observations are still required.

An inherited Core limitation remains: editing a Document returned by historical
`replay_revision` can collide with retained future receipts and prevent Save.
Read-only replay and ordinary monotonic Undo/Redo are separate supported paths.
No performance SLO or engineering/normative certification is established here.

Next acceptance work: rich entity import/render/export, linked BIM projection,
paper typography, qualified native interaction, desktop import/Save/Open, and
control drawings opened in an independent CAD application. Public merge and
real-project mutating engineering API commands retain their separate approval
boundaries.
