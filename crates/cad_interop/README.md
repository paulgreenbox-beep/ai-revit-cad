# CAD interoperability adapter

This crate is an isolated, byte-in/byte-out adapter around an explicitly
configured ODA File Converter executable. It supports DWG → DXF and DXF → DWG
conversion. It never opens the caller's source path: the caller supplies a
bounded byte snapshot, which is staged under a fresh job directory.

The caller must bind that snapshot to the original source identity: open the
source through its allowed-root policy, reject reparse components, record the
volume/file ID and canonical path, and hash bytes read from that same handle.
This crate can attest only the supplied byte snapshot and its SHA-256.

## Public contract

`convert_dwg_to_dxf(bytes, display_name, allowed_temp_root, config)` and
`convert_dxf_to_dwg(...)` return the converted bytes and a receipt containing
the original and converted SHA-256 digests, byte counts, DWG signature when
present, executable digest, candidate CLI profile, process result, and retained
job directory. A conversion of either direction preflights the DXF side with
`drafting_interop::import_preview`; this validates the bounded ASCII DXF
contract and records its exact loss report, unit-decision state, and
`can_apply` result in the receipt. Parser acceptance does not certify DWG
structure, whole-file fidelity, or that imported entities are applicable.
Callers must separately surface the parser's unit and loss decisions before
applying geometry.

The input display name must have the expected `.dwg` or `.dxf` extension and
must be a filename, not a path. Staging always uses `source.dwg` or
`source.dxf`; it never uses the supplied display name as a filesystem path.
Source and converted files are each limited to 8 MiB. The converter is given
separate fresh `input` and `out` directories, a single staged source file, a
fixed extension filter, recursion disabled, audit/repair disabled, and a
30-second wall-clock deadline. Extra, unexpected, oversized, non-regular, or
reparse-point output fails closed.

## Candidate command profile

The only current profile is named
`ExperimentalUnqualifiedOdaPositionalV1`. It constructs the candidate argv as
separate arguments, never through a shell:

```text
<exe> <input-dir> <out-dir> <output-version> <output-type> 0 0 <input-filter>
```

The output version is an explicit configuration field such as `ACAD2018`; it
has no implicit default. `output-type` is fixed to `DXF` for DWG input and
`DWG` for DXF input. The input filter is fixed to `*.dwg` or `*.dxf` for the
selected direction.

ODA's [public File Converter page](https://www.opendesign.com/guestfiles/oda_file_converter?language=en)
describes the accepted inputs and the effects of recursion and audit, but does
not specify positional ordering. Therefore
this profile remains **EXPERIMENTAL / UNQUALIFIED** until the exact installed
converter build and argument order are confirmed. Source code and
documentation alone do not establish a successful CLI run or profile
qualification.

## Executable and licensing boundary

The caller must provide an absolute executable path and its expected SHA-256.
The adapter rejects missing, non-regular, reparse-point, or hash-mismatched
executables. It does not search `PATH`, discover an installation, download,
bundle, copy, or redistribute ODA files. ODA's public FAQ describes File
Converter as an example project and restricts non-members to non-commercial
application use. Commercial use and any redistribution require separate
license review. See ODA's [converter FAQ](https://www.opendesign.com/faq/question/what-are-oda-viewer-and-oda-file-converter)
and [source-code FAQ](https://www.opendesign.com/faq/question/source-code-oda-file-converter-available).
The initial audit preceded a later user installation. Converter paths and
hashes are runtime inputs and are not embedded in this repository.

## Process ownership and workspaces

The adapter owns one child process. On Windows it starts the process suspended,
assigns it to a Job Object with kill-on-close, then resumes its initial thread;
timeout or output-budget failure terminates that job. If containment cannot be
established, conversion fails before the child is resumed. On non-Windows
targets only the direct child can be killed by this implementation, and the
receipt marks process-tree containment unavailable.

Job directories are retained and returned in the receipt so callers can review
the exact staged input/output and decide their own preservation or cleanup
policy. The adapter never deletes them automatically.

The fixed warning on every successful result is:

> Whole-file DWG fidelity is not verified. This experimental format conversion
> does not establish complete entity, metadata, layout, font, xref, or signature
> preservation, nor engineering or release acceptance.

The DWG check recognizes only the six-byte `ACdddd` signature. It is not a
structural DWG validator. Process cleanup polls with a bounded wait; receipts
state whether the direct process and, on Windows, its owned tree were observed
stopped. A false stopped flag is an explicit cleanup limitation.

`examples/converter_adapter_smoke.rs` is an optional `MOCK_TRANSPORT_ONLY`
process-boundary harness. It uses its own generated executable and synthetic
bytes; it is not an ODA CLI qualification or genuine DWG acceptance test.

`examples/oda_roundtrip.rs` is a separately invoked real-converter subset
driver. It requires explicit `--converter`, `--converter-sha256`,
`--output-parent`, and `--output-version` arguments, creates a fresh owned run
directory beneath the existing output parent, and retains both conversion
receipts, input/output bytes, metadata, strict loss reports, and comparison
results. Its expected metre geometry is independently authored in the example.
It reports subset results only and leaves the CLI profile unqualified.
The coordinator exercised four synthetic mm/metre round trips with ODA
27.9 and `ACAD2018`; see `docs/CAD_DWG_SHEETS.md`. This includes production
DXF export, but remains preview-only and does not qualify general DWG fidelity
or native Document import. The conservative profile name is unchanged.
Example invocation shape (supply the exact executable/hash and an existing
output parent explicitly):

```text
cargo run -p cad_interop --example oda_roundtrip -- --converter <absolute-exe> --converter-sha256 <sha256> --output-parent <existing-dir> --output-version <ACAD-token> [--accept-synthetic-losses]
```

The optional acceptance flag only changes the recorded preview for the
generated synthetic fixtures; it does not apply geometry to a drawing.
