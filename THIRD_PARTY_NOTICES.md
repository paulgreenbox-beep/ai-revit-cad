# Third-party notices

The application's own code is offered under the MIT license in [LICENSE](LICENSE).
Third-party code and resources retain their original copyright notices and
license terms. The application MIT license does not relicense those materials.

## IBM Plex Sans font

The unmodified `third_party/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf` is
from the official [IBM Plex distribution](https://github.com/IBM/plex).
Copyright 2017 IBM Corp., Reserved Font Name "Plex". The font is distributed
under SIL Open Font License 1.1, retained with the font in `OFL.txt`; it is not
relicensed MIT. `font-asset.json` pins the upstream Git blob, actual SHA-256,
license notice, embedding flags and tested Cyrillic corpus. No Windows/Office
system font is redistributed. The unchanged font and its notice may be bundled
under the supplied OFL conditions; generated PDFs do not become OFL software.

## Noto Sans fallback font

`third_party/fonts/noto-sans/NotoSans-Regular.ttf` is the unmodified Noto Sans
1.06 from the pinned Makepad `widgets/resources` directory. Copyright 2012
Google Inc. All Rights Reserved. The SIL Open Font License 1.1 is retained in
`third_party/fonts/noto-sans/OFL.txt`. The application's font manifest pins the
exact file by SHA-256. The font supplies glyphs absent from IBM Plex Sans,
including the tray orientation characters `└` and `┘`.

## ACadSharp DWG worker

The optional .NET worker uses [ACadSharp 3.8.35](https://www.nuget.org/packages/ACadSharp/3.8.35). Reading and the limited, separately admitted DWG edit workflows share the same pinned dependency.
Copyright (c) 2021 Albert Domenech. Retain the upstream
[MIT license](licenses/ACadSharp-MIT.txt) with distributions containing ACadSharp.
The worker targets `net10.0`. Its locked package group adds ACadSharp only, with
no transitive NuGet packages. The local dependency audit records the package,
assembly and Cargo lock hashes in
[acadsharp-dependency-audit.json](licenses/acadsharp-dependency-audit.json).

The worker expects a separately supplied Microsoft .NET 10 runtime. Runtime
files remain subject to the accompanying .NET license and
[third-party notices](https://github.com/dotnet/runtime/blob/main/THIRD-PARTY-NOTICES.TXT)
if redistributed. This source integration adds no ODA or GPL dependency.
Source drawings and their derived catalogs are local test material, outside
the source release and its MIT grant.

## Separately installed ODA File Converter

The CAD interoperability adapter contains only application-owned MIT code. It
does not include, download or redistribute ODA binaries or SDK source. ODA's
[File Converter page](https://www.opendesign.com/guestfiles/oda_file_converter)
and [FAQ](https://www.opendesign.com/faq/question/what-are-oda-viewer-and-oda-file-converter)
define the converter's separate availability and usage terms. The FAQ describes
non-member use for noncommercial applications; an application MIT license does
not grant commercial ODA rights. Verify terms for the exact externally installed
build and intended use. The current adapter's positional CLI profile remains
experimental. Local synthetic subset tests with ODA 27.9 establish no general
DWG, licensing, commercial-use or redistribution qualification.

## CADCraft DXF

The minimal [cadcraft-dxf source package](third_party/cadcraft-dxf/) is from
[CADCraft](https://github.com/storytold/cadcraft), revision
`43e33add44ffcf386f7ca0f06cfe1af7acae7256` (version 0.4.0).

Copyright (c) 2026 ArtCraft Team and the CADCraft contributors. The package is
available under the [MIT license](third_party/cadcraft-dxf/LICENSE-MIT) or the
[Apache License 2.0](third_party/cadcraft-dxf/LICENSE-APACHE), at your option.
Its [NOTICE](third_party/cadcraft-dxf/NOTICE) records exact source hashes and
the standalone manifest adaptation. The implementation source is unchanged.
The application uses this package as a DXF tag parser/writer.

The vendored package excludes unrelated CADCraft crates, DWG/acadrust, brand
assets, fonts, example drawings and research artifacts. The upstream author
and project names above are plain-text attribution and do not imply endorsement.

## Viewer-derived code and repository code

The application preserves attribution for Viewer-derived code in the relevant
source files. Project geometry is not covered by those source-code attributions.
Repository-owned Toolkit code retains the repository's MIT license; the public
application dependency graph does not include the operator-only Toolkit Windows
automation crate or rudra-runtime.

## Makepad SDK and resources obtained separately

The Makepad SDK is an external build input, obtained separately. It is not
vendored in this application directory. The SDK and its bundled dependencies
and resources retain their own licenses; a single application MIT file does
not cover them. In particular, font resources may use SIL Open Font License,
GUST Font License or other terms. Obtain and retain the license texts and
notices for the exact SDK revision and resources actually distributed.

This source package contains no bundled SDK font assets, FH-87 project meshes
or BRep geometry, ArtCraft logos, or compiled application binaries. Binary
packaging and its exact SDK/resource license bundle require a separate review.

## Lock-bound dependency inventories

The CAD upgrade additionally records the exact current lockfile's registry
declarations and available notice hashes in
[cad-upgrade-dependency-licenses.json](licenses/cad-upgrade-dependency-licenses.json).
The older inventory below remains historical evidence for its stated snapshot.

## Optional Open CASCADE solid backend

The application-owned `solid_core` adapter is MIT. Enabling its `occt` feature
links to a separately obtained [Open CASCADE Technology](https://github.com/Open-Cascade-SAS/OCCT)
SDK under LGPL 2.1 with the OCCT exception. The MIT application license does not
relicense OCCT. Preserve the exact SDK's `LICENSE_LGPL_21.txt`,
`OCCT_LGPL_EXCEPTION.txt`, copyright notices and applicable source/relinking
obligations when distributing a linked application. Static linkage requires
its own compliance review; this source integration does not grant binary
distribution clearance.

The validated development SDK is official OCCT 8.0.1 for Windows/MSVC with
dynamic linkage. The SDK, its DLLs, import libraries and third-party runtime
files are external development inputs and are excluded from this source tree.
The upstream prebuilt SDK uses TBB and jemalloc; retain their supplied notices
and licenses in any separately reviewed binary package. No system FreeCAD,
ODA or private site assets are copied into the application source.

The CXX bridge dependencies (`cxx` / `cxx-build` 1.0.205 and their locked Rust
dependencies) retain their upstream licenses, primarily MIT or Apache-2.0.
See the lock-bound inventory above, including the Zlib-licensed foldhash
dependency. A build without `occt` explicitly reports the exact backend as
unavailable; it does not substitute a mesh-only Boolean implementation.

## Cargo registry dependencies

Cargo registry dependencies retain their individual upstream licenses and are
not copied into this source package or collectively relicensed MIT. The
[registry license inventory](licenses/registry-dependency-licenses.json) binds
the reviewed source dependency snapshot to the SHA-256 of Cargo.lock and lists
exact package versions, declared licenses and the available original license
files. The newly resolved libc, smallvec and unicode-ident versions were
checked against their original MIT/Apache texts; unicode-ident additionally
requires its Unicode license notice.

Some downloaded packages have a permissive license declaration without a full
local license document. The inventory records that limit explicitly. It does
not clear the separately obtained SDK, font resources or a binary distribution,
and does not apply to a changed dependency lock. Preserve original upstream
license and notice files for any third-party code actually redistributed.
## Autodesk Navisworks

The optional local NWD adapter compiles against Autodesk Navisworks Manage 2022 assemblies already installed on the host. The source tree contains the AI CAD adapter. Autodesk assemblies, SDK samples, installers and license files are external and excluded from distribution. License initialization is handled by the Autodesk runtime. Review the applicable product and API terms before distributing any integration package. [Navisworks API documentation](https://aps.autodesk.com/developer/overview/navisworks-api) · [Autodesk terms](https://www.autodesk.com/company/terms-of-use/en/general-terms)
