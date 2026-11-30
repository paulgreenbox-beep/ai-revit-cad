using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;
using Autodesk.AutoCAD.ApplicationServices.Core;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.Geometry;
using Autodesk.AutoCAD.Runtime;

public static class PortraitTable
{
    private const string SheetName = "A4-NX-W-L";
    private const string PaperHandle = "1491";
    private const int Rows = 7;
    private const int Columns = 5;
    private static readonly double[] Widths = { 10, 59, 38, 19, 46 };
    private static readonly CultureInfo Invariant = CultureInfo.InvariantCulture;

    [DataContract]
    private sealed class Observation
    {
        [DataMember] public string[] geometry;
        [DataMember] public string[][] before;
        [DataMember] public string[][] cells;
        [DataMember] public string input_sha256;
        [DataMember] public string table_handle;
        [DataMember] public string space_handle;
        [DataMember] public string status;
    }

    [CommandMethod("AICADPORTRAITTABLEEDIT")]
    public static void Edit() { Run(true); }

    [CommandMethod("AICADPORTRAITTABLEREAD")]
    public static void Read() { Run(false); }

    private static void Run(bool edit)
    {
        var document = Application.DocumentManager.MdiActiveDocument;
        try
        {
            var db = document.Database;
            string input = Path.GetFullPath(Required("AI_CAD_PORTRAIT_INPUT"));
            string expectedHash = Required("AI_CAD_PORTRAIT_INPUT_SHA256");
            string tableHandle = Required("AI_CAD_PORTRAIT_TABLE");
            string output = edit ? Path.GetFullPath(Required("AI_CAD_PORTRAIT_OUTPUT")) : null;
            string observation = Path.GetFullPath(Required("AI_CAD_PORTRAIT_OBSERVATION"));
            Require(String.Equals(input, Path.GetFullPath(db.Filename), StringComparison.OrdinalIgnoreCase)
                && String.Equals(expectedHash, Hash(input), StringComparison.Ordinal), "Wrong DWG source.");
            Require(tableHandle == "1890" || tableHandle == "1894", "Unqualified table handle.");
            if (edit)
                Require(input != output && !File.Exists(output), "The result must use a new location.");

            var record = new Observation();
            string[][] desired = edit ? ReadDesired() : null;
            using (var tx = db.TransactionManager.StartTransaction())
            {
                var layouts = (DBDictionary)tx.GetObject(db.LayoutDictionaryId, OpenMode.ForRead);
                var layout = (Layout)tx.GetObject(layouts.GetAt(SheetName), OpenMode.ForRead);
                var paper = (BlockTableRecord)tx.GetObject(layout.BlockTableRecordId, OpenMode.ForRead);
                Require(paper.Handle.ToString() == PaperHandle && db.Insunits == UnitsValue.Millimeters
                    && Near(layout.PlotPaperSize.X, 210) && Near(layout.PlotPaperSize.Y, 297)
                    && layout.PlotRotation == PlotRotation.Degrees000, "Wrong A4 layout identity or paper size.");
                var entities = Entities(tx, paper);
                var table = entities.OfType<Table>().Single();
                Require(table.Handle.ToString() == tableHandle && table.Rows.Count == Rows && table.Columns.Count == Columns
                    && Near(table.Position.X, 27) && Near(table.Position.Y, 181)
                    && Enumerable.Range(0, Columns).All(column => Near(table.Columns[column].Width, Widths[column])),
                    "Wrong native A4 table identity or geometry.");
                record.geometry = Geometry(db, tx, entities, table, tableHandle, input);
                var previous = ReadCells(table);
                record.before = previous;
                if (edit)
                {
                    var changes = Enumerable.Range(0, Rows * Columns).Where(index =>
                        !String.Equals(previous[index / Columns][index % Columns],
                            desired[index / Columns][index % Columns], StringComparison.Ordinal)).ToArray();
                    Require(changes.Length == 1, "Only one literal cell can be changed in a qualified portrait DWG.");
                    int row = changes[0] / Columns, column = changes[0] % Columns;
                    Require(!desired[row][column].Any(character => Char.IsControl(character)
                        || character == '\\' || character == '{' || character == '}'),
                        "Only a single line of literal text is supported on portrait A4.");
                    table.UpgradeOpen();
                    table.Cells[row, column].TextString = desired[row][column];
                    table.GenerateLayout();
                }
                record.cells = ReadCells(table);
                tx.Commit();
            }
            if (edit)
                db.SaveAs(output, DwgVersion.AC1032);
            record.input_sha256 = expectedHash;
            record.table_handle = tableHandle;
            record.space_handle = PaperHandle;
            record.status = edit ? "saved" : "read";
            using (var file = new FileStream(observation, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                new DataContractJsonSerializer(typeof(Observation)).WriteObject(file, record);
            }
            document.Editor.WriteMessage("\nAICADPORTRAITTABLE|{0}\n", edit ? "SAVED" : "READ");
        }
        catch (System.Exception error)
        {
            document.Editor.WriteMessage("\nAICADPORTRAITTABLE|FAIL|{0}\n", error);
        }
    }

    private static string Required(string variable)
    {
        string value = Environment.GetEnvironmentVariable(variable);
        if (String.IsNullOrWhiteSpace(value)) throw new InvalidDataException("Missing " + variable);
        return value;
    }

    private static void Require(bool valid, string error)
    {
        if (!valid) throw new InvalidDataException(error);
    }

    private static string Hash(string path)
    {
        using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
        using (var hash = SHA256.Create())
            return BitConverter.ToString(hash.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
    }

    private static bool Near(double left, double right) { return Math.Abs(left - right) < 0.000001; }

    private static string Number(double value) { return Math.Round(value, 8).ToString("R", Invariant); }

    private static string Point(Point3d point)
    {
        return String.Join(",", new[] { point.X, point.Y, point.Z }.Select(Number));
    }

    private static Entity[] Entities(Transaction tx, BlockTableRecord block)
    {
        return block.Cast<ObjectId>().Select(id => (Entity)tx.GetObject(id, OpenMode.ForRead)).ToArray();
    }

    private static string[][] ReadDesired()
    {
        string path = Required("AI_CAD_PORTRAIT_CELLS");
        using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
        {
            Require(file.Length <= 16384, "Cell input exceeds its size limit.");
            var cells = (string[][])new DataContractJsonSerializer(typeof(string[][])).ReadObject(file);
            Require(cells != null && cells.Length == Rows && cells.All(row => row != null && row.Length == Columns
                && row.All(cell => cell != null && Encoding.UTF8.GetByteCount(cell) <= 512)), "Invalid 7×5 cell data.");
            return cells;
        }
    }

    private static string[][] ReadCells(Table table)
    {
        return Enumerable.Range(0, Rows).Select(row => Enumerable.Range(0, Columns)
            .Select(column => table.Cells[row, column].TextString ?? "").ToArray()).ToArray();
    }

    private static string[] Geometry(Database db, Transaction tx, Entity[] paper, Table table,
        string tableHandle, string drawingPath)
    {
        var frame = paper.OfType<BlockReference>().Single(item => item.Handle.ToString() == "67A");
        Require(frame.IsDynamicBlock && frame.DynamicBlockReferencePropertyCollection.Cast<DynamicBlockReferenceProperty>()
            .Any(property => Object.Equals(property.Value, "A4-V")), "The frame is not in A4-V state.");
        var effectiveFrame = (BlockTableRecord)tx.GetObject(frame.BlockTableRecord, OpenMode.ForRead);
        var logo = Entities(tx, effectiveFrame).OfType<Ole2Frame>().Single(item => item.Visible);
        var callouts = paper.OfType<MLeader>().ToArray();
        Require(callouts.Length == 6, "Six original callouts are required.");
        var blocks = (BlockTable)tx.GetObject(db.BlockTableId, OpenMode.ForRead);
        var model = Entities(tx, (BlockTableRecord)tx.GetObject(blocks[BlockTableRecord.ModelSpace], OpenMode.ForRead));
        Require(model.OfType<Dimension>().Count() == 8, "Eight original model dimensions are required.");
        string[] anchorHandles = tableHandle == "1890" ? new[] { "17C4", "1869" } : new[] { "17C8", "186D" };
        var anchors = paper.OfType<BlockReference>().Where(item => anchorHandles.Contains(item.Handle.ToString())).ToArray();
        Require(anchors.Length == 2, "Expected two paper anchors.");
        foreach (var anchor in anchors)
        {
            Require(anchor.IsDynamicBlock && anchor.DynamicBlockReferencePropertyCollection.Cast<DynamicBlockReferenceProperty>()
                .Any(property => Object.Equals(property.Value, "Сбоку с маской")), "The anchor mask is missing.");
            var effectiveAnchor = (BlockTableRecord)tx.GetObject(anchor.BlockTableRecord, OpenMode.ForRead);
            Require(Entities(tx, effectiveAnchor).OfType<Wipeout>().Count(item => item.Visible) == 1, "Expected one anchor mask.");
        }
        var dependencies = new List<string>();
        foreach (ObjectId id in blocks)
        {
            var block = (BlockTableRecord)tx.GetObject(id, OpenMode.ForRead);
            if (!block.IsFromExternalReference) continue;
            string relative = block.PathName;
            const string signatureDirectory = @".\Подписи\";
            Require(relative != null && relative.StartsWith(signatureDirectory, StringComparison.Ordinal)
                && block.XrefStatus.ToString() == "Resolved", "A relative signature reference is unresolved.");
            string filename = relative.Substring(signatureDirectory.Length);
            Require(filename == Path.GetFileName(filename) && filename.EndsWith(".dwg", StringComparison.OrdinalIgnoreCase),
                "An external reference leaves the signature bundle.");
            string resolved = Path.Combine(Path.GetDirectoryName(drawingPath), "Подписи", filename);
            dependencies.Add(relative + "|" + Hash(resolved));
        }
        Require(dependencies.Count == 4, "Expected four relative signature references.");

        var facts = new List<string>(dependencies);
        facts.Add("logo|" + EntityFact(logo));
        facts.Add("table-style|" + table.TableStyle.Handle);
        facts.AddRange(Enumerable.Range(0, Rows).Select(row => "row|" + row.ToString(Invariant)
            + "|" + Number(table.Rows[row].Height)));
        facts.AddRange(paper.Where(entity => entity.Handle != table.Handle).Select(entity => "paper|" + EntityFact(entity)));
        facts.AddRange(model.Select(entity => "model|" + EntityFact(entity)));
        return facts.OrderBy(item => item, StringComparer.Ordinal).ToArray();
    }

    private static string EntityFact(Entity entity)
    {
        string result = entity.Handle + "|" + entity.GetType().Name + "|" + entity.Layer + "|" + entity.Visible;
        var extents = entity.GeometricExtents;
        result += "|" + Point(extents.MinPoint) + "|" + Point(extents.MaxPoint);
        var dimension = entity as Dimension;
        if (dimension != null) result += "|" + dimension.DimensionText;
        var aligned = entity as AlignedDimension;
        if (aligned != null)
            result += "|" + Point(aligned.XLine1Point) + "|" + Point(aligned.XLine2Point) + "|" + Point(aligned.DimLinePoint);
        var rotated = entity as RotatedDimension;
        if (rotated != null)
            result += "|" + Point(rotated.XLine1Point) + "|" + Point(rotated.XLine2Point) + "|"
                + Point(rotated.DimLinePoint) + "|" + Number(rotated.Rotation);
        var leader = entity as MLeader;
        if (leader != null)
            using (var text = leader.MText) result += "|" + text.Contents + "|" + Number(text.TextHeight);
        var insert = entity as BlockReference;
        if (insert != null && insert.IsDynamicBlock)
            result += "|" + String.Join("|", insert.DynamicBlockReferencePropertyCollection.Cast<DynamicBlockReferenceProperty>()
                .Select(property => property.PropertyName + "=" + Convert.ToString(property.Value, Invariant)));
        return result;
    }
}
