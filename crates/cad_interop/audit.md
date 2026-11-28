# CAD-DWG-SHEETS-001 source audit

Status: static source/configuration audit only. No ODA executable was run, and
no build or test was executed by this audit. No ODA installation or CLI profile
is qualified here.

## Existing DXF boundary

- `crates/desktop/src/file_guard.rs`: the desktop file policy caps generic DXF
  reads at 64 MiB, canonicalizes a source path, checks it remains under an
  import root, requires a regular file, checks size, and reads at most limit +
  1 bytes. It does not itself reject every reparse component or capture a
  volume/file ID from the same handle as the read.
- `crates/desktop/src/drawing_import_api.rs`: preview bindings include process,
  kind, canonical path, content SHA-256/size, options, document identity,
  runtime identity, document epoch/revision, and drawing IDs. Commit re-reads
  the source and rebuilds/recompares the command payload and binding. Hash and
  canonical path do not substitute for an original-handle file identity.
- `crates/drafting_interop/src/ascii.rs`: the actual DXF parser is stricter:
  8 MiB, 200,000 tags, 16 KiB per line, ASCII only (UTF-8 BOM allowed),
  binary DXF rejected, complete group-code/value pairs required.
- `crates/drafting_interop/src/import.rs`: import limits are 20,000 entities,
  1,024 layers, 4,096 vertices per lightweight polyline and 65,536 total
  polyline vertices. The analytic entity set is LINE, CIRCLE, ARC, and
  LWPOLYLINE. Paper-space entities, unsupported entities/sections/tags/XDATA,
  unsupported geometry, and non-planar entities are reported as losses; some
  structural or budget violations reject the input outright.
- `crates/drafting_interop/src/units.rs`: supported `$INSUNITS` mappings are
  1 inch, 2 foot, 4 millimeter, 5 centimeter, and 6 meter. Code 0 is unitless;
  absent, unitless, conflicting, or unsupported declarations require an
  explicit unit choice. `ImportPreview` reports `decision_required`,
  `can_apply`, and the structured loss report. Critical losses block apply by
  default; an explicit opt-in can permit reported losses.
- `crates/drafting_interop/src/loss.rs`: at most 512 loss entries are retained;
  omitted entry and critical-loss counts remain in the report. Opaque fields
  are not preserved by this adapter version.
- `README.md` already states there is no native DWG backend/promise without a
  real licensed backend.

The new `cad_interop` adapter deliberately limits both its source and converted
streams to 8 MiB and carries the DXF preflight loss/unit/apply decision in the
conversion receipt. Its DWG check is only the six-byte `ACdddd` signature.

## ODA CLI and licensing evidence

The official [ODA File Converter page](https://www.opendesign.com/guestfiles/oda_file_converter?language=en)
says the application has a CLI and accepts source directory, target directory,
input file filter, output version/type, recursive flag, and audit flag. It
converts every matching file; recursion processes source subdirectories; audit
applies audit/repair while loading. The page does **not** document positional
argument ordering. The candidate profile currently passes seven separate argv
values in this order:

```text
input-dir, output-dir, output-version, output-type, 0, 0, input-filter
```

That candidate remains `ExperimentalUnqualifiedOdaPositionalV1`; the order,
exact version token, exit behavior, output naming, and options must be confirmed
against the exact converter build before use.

The official [ODA FAQ](https://www.opendesign.com/faq/question/what-are-oda-viewer-and-oda-file-converter)
calls Viewer/File Converter example projects, states that nonmembers may use
them only for noncommercial applications, and says ODA does not distribute
File Converter as a product. The [source FAQ](https://www.opendesign.com/faq/question/source-code-oda-file-converter-available)
places the example source in the Drawings archive. This is not a license grant
for this application or permission to redistribute ODA files; licensing and
distribution need separate review.

The initial audit checked standard ODA locations, ODA uninstall registry keys,
and PATH narrowly and found no converter; no user-drive-wide search was
performed. A later user installation postdates that observation. The bounded
discovery helper now checks `%LOCALAPPDATA%\Programs\ODA` one folder level deep.
The real-converter example takes the executable path and SHA-256 as explicit
runtime arguments; no machine-specific path or hash is stored in source. The
candidate argv order remains unqualified until a result from that exact
converter build is reviewed.

## Adapter/caller boundary

- The adapter receives bytes and a display basename; it never receives or
  opens the original source path. The UI/caller must read an admitted source
  from an allowed root, reject reparse components, and bind canonical path,
  stable volume/file identity and SHA-256 from the same source handle across
  preview and commit.
- The executable is supplied by explicit absolute path and expected SHA-256;
  the adapter does not search PATH or package ODA. It stages exactly one
  `source.dwg` or `source.dxf` in a fresh input directory and gives ODA a
  separate output directory, with recursion and audit disabled.
- Windows starts the child suspended, verifies its image path, assigns it to
  a kill-on-close Job Object, and only then resumes it. Timeout/output failures
  terminate the owned job and use bounded reaping; receipts report direct
  process and tree stopped state. Other platforms cannot establish equivalent
  tree containment in this adapter and report that limit.
- Conversion success, DXF parser acceptance, entity applicability, whole-file
  DWG fidelity, engineering acceptance, and release qualification remain
  separate claims. Only the first two are reported by this adapter.

The optional `examples/converter_adapter_smoke.rs` is explicitly
`MOCK_TRANSPORT_ONLY`. It uses generated synthetic inputs and its own executable
as a mock; it does not qualify the ODA CLI or genuine DWG handling. The
`examples/oda_roundtrip.rs` driver is separate, requires explicit executable
path/hash/output parent/output version arguments, and compares only the
hand-authored analytic subset. Neither example was run by this source audit.

## Coordinator runtime follow-up, 2026-10-27

The later installed ODA 27.9 was run by Root on four isolated generated
mm/metre cases. Both independently authored DXF and production writer output
passed the bounded four-entity round trip after correcting space/linetype
scaffolding and ARC subclass ordering. Eight processes exited 0 and their
owned Job trees stopped; original snapshots were unchanged. This supersedes
the initial absence observation, while leaving this source audit's own
read-only scope intact. Critical losses still block default import, and the
opted-in subset preview did not mutate a Document. General DWG fidelity,
native rendering, other converter versions and production use remain outside
this result; see the repository task document and retained local evidence.
