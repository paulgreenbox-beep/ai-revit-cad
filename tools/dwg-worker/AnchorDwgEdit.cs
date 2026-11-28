using System.Globalization;
using System.Security.Cryptography;
using System.Text.Json;
using ACadSharp;
using ACadSharp.Entities;
using ACadSharp.IO;
using ACadSharp.Objects;
using ACadSharp.Objects.Evaluations;
using ACadSharp.Tables;
using ACadSharp.Types.Units;
using ACadSharp.XData;
using CSMath;

internal sealed record AnchorEditRequest(int Protocol, string Format, string SourceSha256, int SourceBytes,
    string SpaceHandle, string InsertHandle, double LengthMm, int WidthMm, string View);

internal static class AnchorLinearPoints
{
    private static readonly int[] Codes = [1071, 1071, 70, 70, 10, 10, 10];

    internal static bool TryRead(XRecord record, out double length)
    {
        length = 0;
        var entries = record.Entries.Take(Codes.Length + 1).ToArray();
        if (!entries.Select(entry => entry.Code).SequenceEqual(Codes)
            || entries[4].Value is not XYZ first || entries[5].Value is not XYZ second
            || entries[6].Value is not XYZ normal || normal.X != 0 || normal.Y != 0 || Math.Abs(normal.Z) != 1)
            return false;
        length = Distance(first, second);
        return double.IsFinite(length);
    }

    internal static double Distance(XYZ a, XYZ b)
    {
        var x = a.X - b.X;
        var y = a.Y - b.Y;
        var z = a.Z - b.Z;
        return Math.Sqrt(x * x + y * y + z * z);
    }

    internal static void Write(XRecord record, XYZ second)
    {
        if (!TryRead(record, out _) || record.Entries.ElementAt(4).Value is not XYZ origin || origin != XYZ.Zero)
            throw new InvalidDataException("Unexpected native linear parameter cache structure or origin.");
        record.Entries.ElementAt(5).Value = second;
    }
}

internal static class AnchorDwgEdit
{
    internal const int MaximumBytes = 1024 * 1024;
    private const string RoleApp = "AICAD_ANCHOR_PRIMITIVE";
    private const string CacheLayout = "AICAD_ANCHOR_STATE_CACHE";
    private const string CacheLayer = "AICAD_ANCHOR_CACHE_NONPLOT";
    private const int ViewId = 1;
    private const int LengthId = 5;
    private const int WidthId = 12;
    private const double Tolerance = 1e-8;
    private static readonly double[] StandardWidths = [8, 10, 12];
    private static readonly double[] RivetNutWidths = [4, 5, 6, 8, 10, 12];
    private static readonly string[] Views =
        ["Сбоку без маски", "Сбоку с маской", "Сверху без маски", "Сверху с маской"];
    private static readonly string[] MountingViews =
        ["Сбоку без маски", "Сбоку с маской", "С торца без маски", "С торца с маской"];

    private sealed record FamilySpec(string Name, double NominalLength, double MinLength, double MaxLength,
        int Nodes, int Edges, int Primitives, int StretchActions, int LengthActions, int TopScaleTargets,
        bool EndProjection = false, double LengthIncrement = 0.1, double NominalWidth = 10,
        string WidthLabel = "Ширина", double[]? SpecialWidths = null)
    {
        public string[] ViewChoices => EndProjection ? MountingViews : Views;
        public double[] WidthChoices => SpecialWidths ?? StandardWidths;

        public bool Accepts(double length) => double.IsFinite(length)
            && length >= MinLength && length <= MaxLength
            && Math.Abs(length / LengthIncrement - Math.Round(length / LengthIncrement)) <= Tolerance;
    }

    private static readonly FamilySpec[] Families =
    [
        new("EM_ANCHOR_DKC_M5_007", 80, 50, 300, 94, 91, 24, 75, 1, 6),
        new("AI_CAD_SCREW_009", 30, 12, 100, 48, 45, 13, 29, 1, 6),
        new("AI_CAD_NUT_009", 8, 3, 30, 38, 35, 14, 19, 1, 6),
        new("AI_CAD_WASHER_009", 2.5, 1, 12, 28, 25, 11, 9, 1, 5),
        new("AI_CAD_STUD_010", 60, 12, 150, 38, 35, 11, 19, 1, 5),
        new("AI_CAD_BOLT_011", 40, 12, 150, 54, 51, 13, 35, 1, 4),
        new("AI_CAD_CONSOLE_012", 120, 70, 300, 40, 37, 14, 21, 1, 7, EndProjection: true),
        new("AI_CAD_CLAMP_012", 36, 16, 110, 70, 67, 15, 51, 1, 6, EndProjection: true),
        new("AI_CAD_MOUNTING_CLAMP_012", 18, 8, 36, 78, 75, 15, 59, 1, 5, EndProjection: true),
        new("AI_CAD_CHANNEL_CLAMP_012", 41, 24, 90, 44, 41, 13, 25, 1, 6, EndProjection: true),
        new("AI_CAD_STEEL_RIVET_NUT_014", 16, 8, 50, 48, 45, 16, 29, 1, 6,
            LengthIncrement: 0.05, NominalWidth: 8, WidthLabel: "Резьба", SpecialWidths: RivetNutWidths),
    ];

    private sealed record Values(double LengthMm, int WidthMm, string View);
    private sealed record Target(BlockRecord Space, Insert Insert, BlockRecord Canonical, BlockRecord Effective,
        BlockVisibilityParameter Visibility, EvaluationExpression[] Expressions, CadDictionary Cache, FamilySpec Family);
    private sealed record Stroke(Entity Source, List<XY> Points);

    private sealed class BoundedDwgStream : MemoryStream
    {
        public override void Write(byte[] buffer, int offset, int count)
        {
            CheckSize(count);
            base.Write(buffer, offset, count);
        }

        public override void Write(ReadOnlySpan<byte> buffer)
        {
            CheckSize(buffer.Length);
            base.Write(buffer);
        }

        public override void WriteByte(byte value)
        {
            CheckSize(1);
            base.WriteByte(value);
        }

        public override void SetLength(long value)
        {
            if (value > MaximumBytes)
                throw new IOException("The edited DWG exceeds its output size limit.");
            base.SetLength(value);
        }

        private void CheckSize(int count)
        {
            if (Position + count > MaximumBytes)
                throw new IOException("The edited DWG exceeds its output size limit.");
        }
    }

    internal static void Run(AnchorEditRequest request, string sourceHash, CadDocument document)
    {
        var outputPath = Path.Combine("out", "result.dwg");
        var reportPath = Path.Combine("out", "edit-receipt.json");
        if (File.Exists(outputPath) || File.Exists(reportPath))
            throw new IOException("Refusing to overwrite an anchor edit result.");

        var target = FindTarget(document, request);
        var before = ReadValues(target);
        var after = new Values(request.LengthMm, request.WidthMm, request.View);
        var otherInsertions = OtherInsertions(document, target);
        var expected = Evaluate(target, after);
        Apply(target, expected, after.View);
        CacheViewRecord(target).Value = after.View;
        AnchorLinearPoints.Write(Record(target, LengthId), new XYZ(after.LengthMm, 0, 0));
        AnchorLinearPoints.Write(Record(target, WidthId), new XYZ(0, after.WidthMm, 0));

        using var buffer = new BoundedDwgStream();
        using (var writer = new DwgWriter(buffer, document))
        {
            writer.Configuration.WriteDynamicBlockData = true;
            writer.Write();
        }
        var bytes = buffer.ToArray();
        if (bytes.Length is <= 0 or > MaximumBytes)
            throw new InvalidDataException("The edited DWG exceeds its output size limit.");
        var outputHash = Convert.ToHexStringLower(SHA256.HashData(bytes));
        using var detached = new MemoryStream(bytes, writable: false);
        var reread = Program.ReadDocument(detached, "dwg", new LossReport());
        var actualTarget = FindTarget(reread, request);
        if (ReadValues(actualTarget) != after || !OtherInsertions(reread, actualTarget).SequenceEqual(otherInsertions)
            || actualTarget.Family != target.Family || actualTarget.Canonical.Handle != target.Canonical.Handle
            || Program.Handle(actualTarget.Effective.Handle) != Program.Handle(target.Effective.Handle)
            || actualTarget.Insert.InsertPoint != target.Insert.InsertPoint)
            throw new InvalidDataException("Anchor edit or the private cache INSERTs failed DWG readback.");
        VerifyGeometry(actualTarget, expected, after.View);

        bool published = false;
        bool receiptCreated = false;
        try
        {
            using (var output = new FileStream(outputPath, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                published = true;
                output.Write(bytes);
                output.Flush(flushToDisk: true);
            }
            var origin = actualTarget.Insert.InsertPoint;
            using var receipt = new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            receiptCreated = true;
            JsonSerializer.Serialize(receipt, new
            {
                protocol = Program.Protocol,
                status = "verified",
                sourceSha256 = sourceHash,
                sourceBytes = request.SourceBytes,
                outputSha256 = outputHash,
                outputBytes = bytes.Length,
                spaceHandle = Program.Handle(actualTarget.Space.Handle),
                insertHandle = Program.Handle(actualTarget.Insert.Handle),
                canonicalBlockName = actualTarget.Canonical.Name,
                canonicalBlockHandle = Program.Handle(actualTarget.Canonical.Handle),
                effectiveBlockHandle = Program.Handle(actualTarget.Effective.Handle),
                origin = new[] { origin.X, origin.Y, origin.Z },
                before,
                after,
            }, Program.JsonOptions);
        }
        catch
        {
            if (receiptCreated)
                File.Delete(reportPath);
            if (published)
                File.Delete(outputPath);
            throw;
        }
    }

    private static Target FindTarget(CadDocument document, AnchorEditRequest request)
    {
        if (document.Header.Version != ACadVersion.AC1032 || document.Header.InsUnits != UnitsType.Millimeters
            || !ValidHandle(request.SpaceHandle) || !ValidHandle(request.InsertHandle)
            || !double.IsFinite(request.LengthMm))
            throw new InvalidDataException("Expected DWG 2018 and verified fastener dimensions or view.");
        var space = document.BlockRecords[BlockRecord.ModelSpaceName];
        if (Program.Handle(space.Handle) != request.SpaceHandle.ToUpperInvariant() || space.Entities.Count() != 1)
            throw new InvalidDataException("Fastener edit requires the source Model Space handle.");
        var insert = space.Entities.OfType<Insert>().SingleOrDefault(item =>
            Program.Handle(item.Handle) == request.InsertHandle.ToUpperInvariant());
        if (insert?.Block is not { IsAnonymous: true, Source: { } canonical } effective
            || canonical.Units != UnitsType.Millimeters
            || effective.Units != UnitsType.Millimeters || effective.SortEntitiesTable is null
            || document.BlockRecords.Count > 12 || canonical.EvaluationGraph is not { } graph)
            throw new InvalidDataException("The selected INSERT does not resolve to a verified fastener family.");
        var family = Families.SingleOrDefault(candidate => candidate.Name == canonical.Name)
            ?? throw new InvalidDataException("The selected fastener family is not supported for DWG editing.");
        if (!family.WidthChoices.Contains(request.WidthMm))
            throw new InvalidDataException("Invalid nominal size for the selected fastener family.");
        if (!family.ViewChoices.Contains(request.View, StringComparer.Ordinal))
            throw new InvalidDataException("Invalid view for the selected fastener family.");
        if (!family.Accepts(request.LengthMm))
            throw new InvalidDataException($"Expected a length from {family.MinLength} to {family.MaxLength} mm in {family.LengthIncrement} mm steps.");
        ValidateLibrary(document, space, canonical, effective);
        if (document.BlockRecords.SelectMany(block => block.Entities).OfType<Insert>()
            .Count(other => other.Block.Handle == effective.Handle) != 1)
            throw new InvalidDataException("The evaluated representation is shared with another INSERT.");

        var expressions = graph.Nodes.Select(node => node.Expression).OfType<EvaluationExpression>().ToArray();
        var visibility = expressions.OfType<BlockVisibilityParameter>().Single();
        var length = expressions.OfType<BlockLinearParameter>().Single(linear => linear.Id == LengthId);
        var width = expressions.OfType<BlockLinearParameter>().Single(linear => linear.Id == WidthId);
        if (expressions.Length != family.Nodes || graph.Edges.Count() != family.Edges || visibility.Id != ViewId || visibility.Label != "Вид"
            || length.Label != "Длина" || width.Label != family.WidthLabel || length.FirstPoint != XYZ.Zero || width.FirstPoint != XYZ.Zero
            || length.SecondPoint != new XYZ(family.NominalLength, 0, 0) || width.SecondPoint != new XYZ(0, family.NominalWidth, 0)
            || length.ValueSet.Minimum != family.MinLength || length.ValueSet.Maximum != family.MaxLength || length.ValueSet.Increment != family.LengthIncrement
            || !width.ValueSet.AllowedValues.SequenceEqual(family.WidthChoices)
            || !visibility.States.Keys.ToHashSet(StringComparer.Ordinal).SetEquals(family.ViewChoices)
            || visibility.Entities.Count != family.Primitives || canonical.Entities.Count() != family.Primitives
            || effective.Entities.Count() != family.Primitives)
            throw new InvalidDataException("The dynamic graph differs from the verified native fastener contract.");
        ValidateViewGeometry(canonical, visibility, family.ViewChoices);
        var representation = insert.XDictionary?.GetEntry<CadDictionary>("AcDbBlockRepresentation")
            ?? throw new InvalidDataException("Missing native INSERT representation.");
        if (representation.GetEntry<BlockRepresentationData>("AcDbRepData").Block.Handle != canonical.Handle)
            throw new InvalidDataException("The INSERT cache references a different dynamic definition.");
        var cache = representation.GetEntry<CadDictionary>("AppDataCache").GetEntry<CadDictionary>("ACAD_ENHANCEDBLOCKDATA");
        return new Target(space, insert, canonical, effective, visibility, expressions, cache, family);
    }

    private static void ValidateLibrary(CadDocument document, BlockRecord model, BlockRecord canonical, BlockRecord effective)
    {
        var cache = document.Layouts.SingleOrDefault(layout => layout.Name == CacheLayout)?.AssociatedBlock
            ?? throw new InvalidDataException("The dedicated fastener library cache layout is absent.");
        var references = cache.Entities.OfType<Insert>().ToArray();
        if (document.Layouts.Any(layout => layout.Name is not ("Model" or "Layout1" or "Layout2" or CacheLayout))
            || references.Length != 3 || cache.Entities.Any(entity => entity is not (Insert or Viewport))
            || references.Select(item => item.Block.Handle).Distinct().Count() != 3
            || references.Any(item => item.Block.Source?.Handle != canonical.Handle || item.Block.Handle == effective.Handle
                || item.Layer.Name != CacheLayer || item.Layer.IsOn || item.Layer.PlotFlag
                || !item.Layer.Flags.HasFlag(LayerFlags.Locked)))
            throw new InvalidDataException("Only a verified standalone fastener library can be edited.");
        foreach (var block in document.BlockRecords)
        {
            if (block.Handle == model.Handle || block.Handle == cache.Handle)
                continue;
            bool member = block.Handle == canonical.Handle || block.Source?.Handle == canonical.Handle;
            if (block.Entities.Any(entity => member ? entity is not (LwPolyline or Circle or Wipeout) : entity is not Viewport))
                throw new InvalidDataException("Standalone anchor edit would rewrite unrelated drawing content.");
        }
    }

    private static bool ValidHandle(string? value) =>
        value is { Length: >= 1 and <= 16 } && value.All(Uri.IsHexDigit);

    private static XRecord Record(Target anchor, int property) =>
        anchor.Cache.GetEntry<XRecord>(property.ToString(CultureInfo.InvariantCulture));

    private static XRecord.Entry CacheViewRecord(Target anchor) => Record(anchor, ViewId).Entries
        .Single(entry => entry.Code == 1 && entry.Value is string);

    private static Values ReadValues(Target anchor)
    {
        if (!AnchorLinearPoints.TryRead(Record(anchor, LengthId), out var length) || !anchor.Family.Accepts(length)
            || !AnchorLinearPoints.TryRead(Record(anchor, WidthId), out var width)
            || !anchor.Family.WidthChoices.Contains(width) || CacheViewRecord(anchor).Value is not string view
            || !anchor.Family.ViewChoices.Contains(view, StringComparer.Ordinal))
            throw new InvalidDataException("The native INSERT property cache is not valid.");
        return new Values(Math.Round(length, 2), (int)width, view);
    }

    private static string[] OtherInsertions(CadDocument drawing, Target selected) =>
        drawing.BlockRecords.SelectMany(space => space.Entities.OfType<Insert>().Where(insert => insert.Handle != selected.Insert.Handle)
            .Select(insert => FormattableString.Invariant(
                $"{space.Handle:X}|{insert.Handle:X}|{insert.Block.Handle:X}|{insert.Layer.Name}|{insert.InsertPoint}|{insert.Rotation}|{insert.XScale}|{insert.YScale}|{insert.ZScale}")))
            .Order(StringComparer.Ordinal).ToArray();

    private static string Role(Entity entity) =>
        entity.ExtendedData.TryGet(RoleApp, out var data)
            ? data.Records.OfType<ExtendedDataString>().Single().Value
            : throw new InvalidDataException("An anchor primitive is missing its native binding.");

    private static void ValidateViewGeometry(BlockRecord definition, BlockVisibilityParameter visibility, string[] views)
    {
        var side = new HashSet<ulong>();
        var top = new HashSet<ulong>();
        ulong? sideMask = null;
        ulong? topMask = null;
        foreach (var entity in definition.Entities)
        {
            var role = Role(entity);
            bool isSide = role.StartsWith("SIDE|", StringComparison.Ordinal);
            if (!isSide && !role.StartsWith("TOP|", StringComparison.Ordinal))
                throw new InvalidDataException("The native fastener geometry lacks a declared view.");
            (isSide ? side : top).Add(entity.Handle);
            if (entity is not Wipeout mask)
                continue;
            if (role is not ("SIDE|mask" or "TOP|mask")
                || mask.UVector.X <= 0 || mask.VVector.Y <= 0
                || mask.UVector.Y != 0 || mask.VVector.X != 0)
                throw new InvalidDataException("Expected an axis-aligned native fastener mask.");
            if (isSide && sideMask is null)
                sideMask = entity.Handle;
            else if (!isSide && topMask is null)
                topMask = entity.Handle;
            else
                throw new InvalidDataException("A native fastener view has more than one mask.");
        }
        if (sideMask is not { } sideMaskHandle || topMask is not { } topMaskHandle
            || !visibility.Entities.Select(entity => entity.Handle).ToHashSet().SetEquals(side.Concat(top)))
            throw new InvalidDataException("The native views do not manage the verified fastener geometry.");

        for (int index = 0; index < views.Length; index++)
        {
            var isSide = index < 2;
            var expected = isSide ? side : top;
            if (index % 2 == 0)
                expected = expected.Where(handle => handle != (isSide ? sideMaskHandle : topMaskHandle)).ToHashSet();
            var state = visibility.States[views[index]];
            if (state.Entities.Count != expected.Count || !expected.SetEquals(state.Entities.Select(entity => entity.Handle)))
                throw new InvalidDataException("The native fastener view mixes or omits geometry from its declared state.");
        }
    }

    private static Dictionary<string, Stroke> Evaluate(Target anchor, Values values)
    {
        var shapes = anchor.Canonical.Entities.ToDictionary(Role, source => new Stroke(source, GetPoints(source)), StringComparer.Ordinal);
        if (!shapes.Keys.ToHashSet(StringComparer.Ordinal).SetEquals(anchor.Effective.Entities.Select(Role)))
            throw new InvalidDataException("The native and evaluated anchor primitive roles differ.");
        var actions = anchor.Expressions.OfType<BlockStretchAction>().ToArray();
        if (actions.Length != anchor.Family.StretchActions
            || actions.Count(action => action.EndXDeltaConnection.Id == LengthId) != anchor.Family.LengthActions)
            throw new InvalidDataException("Unexpected native stretch action count.");
        foreach (var action in actions)
        {
            var id = action.EndXDeltaConnection.Id;
            var delta = id switch
            {
                LengthId => values.LengthMm - anchor.Family.NominalLength,
                WidthId => values.WidthMm - anchor.Family.NominalWidth,
                _ => throw new InvalidDataException("An anchor stretch is wired to an unsupported parameter."),
            };
            if (action.EndYDeltaConnection.Id != id || !double.IsFinite(action.DistanceMultiplier)
                || !double.IsFinite(action.AngleOffset))
                throw new InvalidDataException("Invalid anchor stretch binding.");
            var angle = action.AngleOffset + (id == WidthId ? Math.PI / 2 : 0);
            var dx = Math.Cos(angle) * delta * action.DistanceMultiplier;
            var dy = Math.Sin(angle) * delta * action.DistanceMultiplier;
            foreach (var binding in action.StretchBindings)
            {
                var role = Role(binding.Entity);
                if (!role.StartsWith("SIDE|", StringComparison.Ordinal) || !shapes.TryGetValue(role, out var shape)
                    || shape.Source.Handle != binding.Entity.Handle)
                    throw new InvalidDataException("A native stretch references an unexpected primitive.");
                var worldDy = shape.Source is Wipeout mask && id == WidthId
                    ? dy * Math.Pow(mask.VVector.Y / mask.UVector.X, 2) : dy;
                foreach (var index in binding.PointIndexes)
                {
                    if (index < 0 || index >= shape.Points.Count)
                        throw new InvalidDataException("Invalid native stretch vertex.");
                    var point = shape.Points[index];
                    shape.Points[index] = new XY(point.X + ZeroNearOrigin(dx), point.Y + ZeroNearOrigin(worldDy));
                }
            }
        }
        var scale = anchor.Expressions.OfType<BlockScaleAction>().Single();
        if (scale.BasePoint != XYZ.Zero || scale.ScaleConnection.Id != WidthId
            || scale.Entities.Count != anchor.Family.TopScaleTargets)
            throw new InvalidDataException("Unexpected native top-view scale action.");
        foreach (var entity in scale.Entities)
        {
            var role = Role(entity);
            if (!role.StartsWith("TOP|", StringComparison.Ordinal) || !shapes.TryGetValue(role, out var shape))
                throw new InvalidDataException("Invalid top-view scale target.");
            var multiplier = values.WidthMm / anchor.Family.NominalWidth;
            for (var i = 0; i < shape.Points.Count; i++)
                shape.Points[i] = new XY(shape.Points[i].X * multiplier, shape.Points[i].Y * multiplier);
        }
        return shapes;
    }

    private static List<XY> GetPoints(Entity entity) => entity switch
    {
        LwPolyline polyline => polyline.Vertices.Select(vertex => vertex.Location).ToList(),
        Circle circle => [new XY(circle.Center.X, circle.Center.Y), new XY(circle.Radius, 0)],
        Wipeout mask => mask.ClipBoundaryVertices.Select(point => new XY(
            mask.InsertPoint.X + mask.UVector.X * (0.5 + point.X),
            mask.InsertPoint.Y + mask.VVector.Y * (0.5 - point.Y))).ToList(),
        _ => throw new InvalidDataException("Unsupported native anchor primitive."),
    };

    private static void Apply(Target anchor, Dictionary<string, Stroke> desired, string view)
    {
        var visible = anchor.Visibility.States[view].Entities.Select(Role).ToHashSet(StringComparer.Ordinal);
        foreach (var entity in anchor.Effective.Entities)
        {
            var id = Role(entity);
            var shape = desired[id];
            if (shape.Source.ObjectName != entity.ObjectName)
                throw new InvalidDataException("The evaluated primitive type differs from its source.");
            entity.IsInvisible = !visible.Contains(id);
            switch (entity)
            {
                case LwPolyline polyline when polyline.Vertices.Count == shape.Points.Count:
                    for (var index = 0; index < shape.Points.Count; index++)
                        polyline.Vertices[index].Location = shape.Points[index];
                    break;
                case Circle circle:
                    circle.Center = new XYZ(shape.Points[0].X, shape.Points[0].Y, 0);
                    circle.Radius = shape.Points[1].X;
                    if (circle is Arc arc && shape.Source is Arc originalArc)
                    {
                        arc.StartAngle = originalArc.StartAngle;
                        arc.EndAngle = originalArc.EndAngle;
                    }
                    break;
                case Wipeout mask:
                    WriteMask(mask, (Wipeout)shape.Source, shape.Points);
                    break;
                default:
                    throw new InvalidDataException("Unsupported evaluated anchor primitive.");
            }
        }
    }

    private static double ZeroNearOrigin(double value) => Math.Abs(value) < 1e-12 ? 0 : value;

    private static void WriteMask(Wipeout mask, Wipeout nominal, List<XY> points)
    {
        var originX = points.Min(point => point.X);
        var top = points.Max(point => point.Y);
        var aspect = nominal.VVector.Y / nominal.UVector.X;
        var width = Math.Max(points.Max(point => point.X) - originX, (top - points.Min(point => point.Y)) / aspect);
        var height = width * aspect;
        if (!(width > 0 && height > 0) || !double.IsFinite(width) || !double.IsFinite(height)
            || mask.ClipBoundaryVertices.Count != points.Count)
            throw new InvalidDataException("The anchor mask has invalid dimensions or vertex count.");
        // Native WIPEOUT grips apply a factor based on the stored image aspect.
        // Keep its nominal ratio while allowing the independent clip to reshape.
        var originY = top - height;
        mask.InsertPoint = new XYZ(originX, originY, 0);
        mask.UVector = new XYZ(width, 0, 0);
        mask.VVector = new XYZ(0, height, 0);
        mask.Size = new XY(1, 1);
        for (var index = 0; index < points.Count; index++)
        {
            var point = points[index];
            mask.ClipBoundaryVertices[index] = new XY((point.X - originX) / width - 0.5, 0.5 - (point.Y - originY) / height);
        }
    }

    private static void VerifyGeometry(Target anchor, Dictionary<string, Stroke> desired, string view)
    {
        var visible = anchor.Visibility.States[view].Entities.Select(Role).ToHashSet(StringComparer.Ordinal);
        foreach (var entity in anchor.Effective.Entities)
        {
            var id = Role(entity);
            var expected = desired[id].Points;
            var actual = GetPoints(entity);
            if (entity.IsInvisible == visible.Contains(id) || expected.Count != actual.Count
                || expected.Zip(actual).Any(pair => Math.Abs(pair.First.X - pair.Second.X) > Tolerance
                    || Math.Abs(pair.First.Y - pair.Second.Y) > Tolerance)
                || (entity is Arc arc && desired[id].Source is Arc sourceArc
                    && (Math.Abs(arc.StartAngle - sourceArc.StartAngle) > Tolerance
                        || Math.Abs(arc.EndAngle - sourceArc.EndAngle) > Tolerance)))
                throw new InvalidDataException("Anchor shape or visibility did not survive DWG readback: " + id);
        }
    }
}
