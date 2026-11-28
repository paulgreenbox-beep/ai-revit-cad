# Navisworks adapter

AI CAD opens an NWD for viewing through an optional local Windows worker, `NwdRender.exe`. The model path must be an existing absolute `.nwd` path readable by the local process. The worker uses an existing, licensed Autodesk Navisworks Manage 2022 installation. It renders on a hidden WinForms `ViewControl` and returns a PNG. The separate process also reads the model tree and handles native selection and clipping. The adapter does not write the NWD. Editable annotations made in the calibrated XY view belong to the normal AI CAD document.

## Build and launch

On a host with the supported Autodesk installation, run:

```powershell
& ./integrations/navisworks/Build-NwdRender.ps1 -OutputDirectory <new-package-directory>
```

The script uses the Windows .NET Framework x64 compiler and references the installed SDK by its absolute path. Its output is one worker executable and its SHA-256. The script leaves the Autodesk installation and SDK files in place. A local opt-in configuration places the worker beside the AI CAD executable. The Rust desktop uses `bridge`, a standard-library-only local process adapter. Building the Rust application requires no Autodesk installation.

Open the **NWD** tab and enter the full path to the source NWD. For the same path at startup, use `--no-cad-api --nwd-preview <path-to-model.nwd>` in the app's normal process. For an owned drawing check use `--window=1920x1080@1`. The 1920 × 1080 Makepad window contains a 1280 × 720 worker-rendered image.

## Local protocol

The worker receives distinct process arguments. It opens an existing `.nwd`, computes the source SHA-256 and verifies that the bytes remain unchanged after the operation. Every output path must be new.

| Arguments | Output |
| --- | --- |
| `NWD PNG hidden-view CAMERA FILTER [X Y] [--section X0,Y0,Z0,X1,Y1,Z1] [--isolate PATH,PATH,...]` | A 1280 × 720 PNG and adjacent JSON. |
| `--tree NWD JSON PATH OFFSET` | A page of children. Use `-` as the root and slash-separated item indices for a branch. |
| `--search NWD JSON QUERY` | Names and paths matching the query. |
| `--rooms NWD JSON` | Candidates with classification evidence. |
| `--catalog NWD JSON`, `--names NWD JSON` | Diagnostic tray catalog or layer names. |

JSON responses include `input_sha256`. A render response also includes the requested camera and filter, optional calibrated plan transform, optional selection, requested isolation paths, section coordinates and six-face native readback. A render with active sectioning disables pixel selection. The box works along world X, Y and Z. Each worker request reopens the model.

AI CAD launches the worker without a console, reads at most 8 MiB per PNG/JSON file and 16 KiB per diagnostic stream, and times out after 120 seconds. It removes the owned request files after processing. The view checks the reported source hash, camera, filter, isolation paths, section and actual PNG dimensions. The tree response must match the source SHA of the displayed model. The worker's camera and tree filters are unrelated to the DWG worker.

## Availability

| Status | Meaning |
| --- | --- |
| `NOT_INSTALLED` | The supported Manage 2022 installation was absent at the configured local location. |
| `LICENSE_UNAVAILABLE` | Autodesk reported that the Navisworks API is unlicensed for the current process. |
| `API_UNAVAILABLE` | Unsupported host, missing worker or SDK component, failed API operation, timeout or incompatible response. The error includes the observed diagnostic. |
| `UNSUPPORTED_VERSION` | Only another local Manage version was detected, or the configured/resolved API major was other than the supported 19. |
| `CONNECTED` | AI CAD validated and displayed a native render for the current NWD request. |

The worker emits a single `NWD_STATUS=...` line on standard error before the exception detail. It leaves Autodesk licensing and trust settings to the user installation. The image and tree interfaces permit the existing source opening checks to remain independent of the DWG controller.

## Provenance and verification

`SOURCE_ORIGIN.json` records the verified Nov 25 sources carried from `nwd-section-tree-002` and the Viewer orientation cube. The new adapter extracts the worker transport from the desktop controller and adds SDK availability diagnostics to the original worker.

Historical source-bound verification is in the workspace evidence at `artifacts/nwd-section-tree-002`. `Verify-Worker.ps1` validated the worker and `Verify-SectionTree.ps1` verified native tree navigation and clipping on the original NWD. The earlier `artifacts/nwd-trays-001/Verify-Trays.ps1` validates picking and the editable line with the original tray-button interface. A current integrated test should address the newer tree rather than those historical buttons. The older direct Windows Makepad Remote runs passed. The original private MSS launch reported an Autodesk licensing restriction. These results describe their recorded executables and sessions.
