import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  mkdirSync, readFileSync, realpathSync, unlinkSync, writeFileSync,
} from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { gzipSync } from "node:zlib";

const [inspector, existingCatalog, destination] = process.argv.slice(2);
if (!inspector || !existingCatalog || !destination) {
  throw new Error("usage: node tools/check-acadsharp-corpus.mjs INSPECTOR.exe EM_CATALOG.json NEW_OUTPUT_DIR");
}
const catalogPath = realpathSync(existingCatalog);
const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
const root = dirname(catalogPath);
const sourceRoot = realpathSync(join(root, "sources"));
const output = resolve(destination);
const fromSources = relative(sourceRoot, output);
if (!fromSources || (!isAbsolute(fromSources) && fromSources !== ".." && !fromSources.startsWith(".." + sep))) {
  throw new Error("output must be separate from source drawings");
}
mkdirSync(output);
const jobs = join(output, "jobs");
mkdirSync(jobs);
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const handle = (value) => String(value ?? "").trim().toUpperCase();

function inspectDxfTags(buffer) {
  // DXF ASCII pairs, independent of both the .NET worker and Rust CAD readers.
  const rows = buffer.toString("utf8").split(/\r?\n/);
  const result = new Map();
  let isLayout = false;
  let layoutHandle;
  let layoutName;
  let inLayoutSubclass = false;
  let section;
  let expectSectionName = false;
  let expectUnits = false;
  let units;
  let dimensionCount = 0;
  for (let index = 0; index + 1 < rows.length; index += 2) {
    const code = rows[index].trim();
    const value = rows[index + 1].trim();
    if (code === "0" && value === "SECTION") expectSectionName = true;
    if (code === "2" && expectSectionName) {
      section = value;
      expectSectionName = false;
    }
    if (code === "0" && value === "ENDSEC") section = undefined;
    if (section === "HEADER" && code === "9") expectUnits = value === "$INSUNITS";
    if (expectUnits && code === "70") {
      units = Number(value);
      expectUnits = false;
    }
    if ((section === "ENTITIES" || section === "BLOCKS") && code === "0" && value === "DIMENSION") {
      dimensionCount += 1;
    }
    if (code === "0") {
      if (isLayout && layoutHandle && layoutName) {
        if (result.has(layoutHandle)) throw new Error("duplicate raw DXF layout handle");
        result.set(layoutHandle, layoutName);
      }
      isLayout = value === "LAYOUT";
      layoutHandle = undefined;
      layoutName = undefined;
      inLayoutSubclass = false;
    } else if (isLayout) {
      if (code === "5" && !layoutHandle) layoutHandle = handle(value);
      if (code === "100") inLayoutSubclass = value === "AcDbLayout";
      if (code === "1" && inLayoutSubclass) layoutName = value;
    }
  }
  return { layouts: result, dimensionCount, units };
}

function counts(values) {
  const result = new Map();
  for (const value of values) result.set(value, 1 + (result.get(value) ?? 0));
  return Object.fromEntries([...result].sort(([a], [b]) => a.localeCompare(b)));
}

function indexDrawing(drawing) {
  const spaces = drawing.spaces.map((space) => ({
    kind: space.kind,
    name: space.name,
    handle: space.handle,
    layoutHandle: space.layoutHandle,
    entityCounts: counts(space.entities.map((entity) => entity.kind)),
    blockReferences: space.entities.filter((entity) => entity.kind === "INSERT").map((entity) => ({
      handle: entity.handle,
      blockHandle: entity.geometry?.blockHandle,
    })),
    dimensions: space.entities.filter((entity) => entity.kind.startsWith("DIMENSION")).map((entity) => ({
      handle: entity.handle,
      layer: entity.layer,
      geometry: entity.geometry,
    })),
  }));
  return {
    units: drawing.units,
    version: drawing.version,
    spaceCounts: counts(spaces.map((space) => space.kind)),
    entityCounts: counts(drawing.spaces.flatMap((space) => space.entities.map((entity) => entity.kind))),
    spaceIndex: spaces,
    lossCount: drawing.lossCount,
    lossSamples: counts(drawing.losses.map((loss) => loss.code)),
  };
}

const sources = catalog.sources.filter((source) => /\.(dwg|dxf)$/i.test(source.source_path));
if (sources.filter((source) => extname(source.source_path).toLowerCase() === ".dwg").length !== 5 ||
    sources.filter((source) => extname(source.source_path).toLowerCase() === ".dxf").length !== 1) {
  throw new Error("expected five DWG originals and one DXF containing 93 paper layouts");
}
const summary = [];
const evidence = [];
for (const source of sources) {
  if (!/^[a-z0-9_-]+$/i.test(source.id)) throw new Error("invalid source ID");
  const path = realpathSync(join(root, source.source_path));
  if (dirname(path) !== sourceRoot) throw new Error("drawing is not a regular entry in the catalog source directory");
  const before = readFileSync(path);
  const digest = sha256(before);
  if (digest !== source.sha256.toLowerCase()) throw new Error("source does not match catalog SHA-256: " + source.id);
  const raw = join(output, source.id + ".json");
  const run = spawnSync(resolve(inspector), [path, jobs, raw], {
    encoding: "utf8", timeout: 105_000, maxBuffer: 2 * 1024 * 1024, windowsHide: true,
  });
  const after = sha256(readFileSync(path));
  if (after !== digest) throw new Error("source digest changed during read: " + source.id);
  const base = { sourceId: source.id, name: basename(path), sha256: digest, bytes: before.length };
  if (run.status !== 0) {
    summary.push({ ...base, read: "FAILED", exitCode: run.status, diagnostic: run.stderr || String(run.error) });
    continue;
  }
  const bytes = readFileSync(raw);
  const packet = JSON.parse(bytes);
  const drawing = packet.drawing;
  if (drawing.sourceSha256 !== digest || drawing.sourceBytes !== before.length ||
      !packet.process.process_tree_stopped) throw new Error("unbound inspector result: " + source.id);
  const compressed = raw + ".gz";
  writeFileSync(compressed, gzipSync(bytes), { flag: "wx" });
  unlinkSync(raw);
  const index = indexDrawing(drawing);
  let layoutVerification;
  if (drawing.format === "dxf") {
    const tags = inspectDxfTags(before);
    const declared = tags.layouts;
    const expected = new Set(source.items.map((item) => handle(item.locator.match(/LAYOUT\s+([0-9a-f]+)/i)?.[1])));
    const actual = new Map(drawing.spaces.filter((space) => space.kind === "layout").map(
      (space) => [handle(space.layoutHandle), space.name],
    ));
    const missingFromRaw = [...expected].filter((key) => !declared.has(key));
    const missingFromWorker = [...expected].filter((key) => !actual.has(key));
    const nameMismatches = [...expected].filter((key) => declared.has(key) && actual.has(key) &&
      declared.get(key) !== actual.get(key));
    layoutVerification = {
      expected: expected.size,
      declared: declared.size,
      observed: actual.size,
      missingFromRaw,
      missingFromWorker,
      nameMismatches,
      rawInsunits: tags.units,
      rawDimensionCount: tags.dimensionCount,
      workerDimensionCount: index.entityCounts.DIMENSION ?? 0,
      pass: expected.size === 93 && actual.size === 93 &&
        !missingFromRaw.length && !missingFromWorker.length && !nameMismatches.length &&
        drawing.units === tags.units && (index.entityCounts.DIMENSION ?? 0) === tags.dimensionCount,
    };
  }
  const { spaceIndex, ...overview } = index;
  evidence.push({ ...base, units: index.units, rawData: basename(compressed), spaces: spaceIndex });
  summary.push({
    ...base, read: drawing.lossCount ? "PARTIAL" : "READ", ...overview, layoutVerification,
    workerSha256: packet.workerSha256, runtimeSha256: packet.runtimeSha256, process: packet.process,
  });
}
writeFileSync(join(output, "summary.json"), JSON.stringify(summary, null, 2) + "\n", { flag: "wx" });
writeFileSync(join(output, "fastener-source-index.json.gz"), gzipSync(JSON.stringify({
  schema: 1,
  purpose: "Source handles and geometry for review before parametric modeling",
  acceptance: "Source extraction only. Block instances and dimension measurements require engineering interpretation.",
  sources: evidence,
})), { flag: "wx" });
process.exitCode = Number(summary.some((entry) => entry.read === "FAILED" ||
  entry.layoutVerification?.pass === false));
