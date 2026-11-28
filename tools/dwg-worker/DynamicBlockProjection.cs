using System.Globalization;
using System.Security.Cryptography;
using System.Text.Json;
using ACadSharp.Entities;
using ACadSharp.Objects;
using ACadSharp.Objects.Evaluations;
using ACadSharp.Tables;
using CSMath;

internal sealed partial class CadProjection
{
    private const int MaxDynamicNodes = 256;
    private const int MaxDynamicCacheEntries = 256;
    private const int MaxDynamicRecordTags = 64;
    private const int MaxDynamicNameLength = 512;
    private const int MaxDynamicContexts = 16;
    private const int MaxDynamicContextBytes = 512 * 1024;

    private void WriteDynamicBlockMetadata(Utf8JsonWriter writer, BlockRecord block)
    {
        if (block.IsAnonymous && block.Source is { EvaluationGraph: not null } source && source.Handle != block.Handle)
        {
            writer.WriteString("dynamicSourceHandle", Program.Handle(source.Handle));
            writer.WriteString("dynamicSourceName", Text(source.Name));
        }
        if (block.EvaluationGraph is not { } graph)
            return;

        var nodes = ReadGraphNodes(block);
        if (nodes is null)
            return;
        writer.WriteString("dynamicGraphHandle", Program.Handle(graph.Handle));
        writer.WritePropertyName("dynamicGraphNodes");
        WriteValue(writer, nodes.Values.Select(node => new
        {
            id = node.Id,
            expressionHandle = Program.Handle(node.Expression.Handle),
            kind = node.Expression.ObjectName,
            label = DynamicLabel(node.Expression),
            visibilityStates = VisibilityStateNames(node.Expression),
            linearValueSet = node.Expression is BlockLinearParameter linear ? new
            {
                type = (int)linear.ValueSet.Type,
                minimum = FiniteOrNull(linear.ValueSet.Minimum),
                maximum = FiniteOrNull(linear.ValueSet.Maximum),
                increment = FiniteOrNull(linear.ValueSet.Increment),
                allowedValues = linear.ValueSet.AllowedValues.Take(MaxDynamicCacheEntries).Where(double.IsFinite).ToArray(),
            } : null,
        }).ToArray());
    }

    private static double? FiniteOrNull(double number) => double.IsFinite(number) ? number : null;

    private SortedDictionary<int, EvaluationGraph.Node>? ReadGraphNodes(BlockRecord source)
    {
        if (source.EvaluationGraph is not { } graph)
            return null;
        var nodes = new SortedDictionary<int, EvaluationGraph.Node>();
        foreach (var node in graph.Nodes)
        {
            if (node.Expression is null)
                continue;
            if (node.Id < 0 || nodes.Count == MaxDynamicNodes || !nodes.TryAdd(node.Id, node))
            {
                losses.Add("dynamic_graph_nodes_unresolved", "Dynamic graph node identifiers are invalid, ambiguous or beyond the metadata limit.", Program.Handle(source.Handle));
                return null;
            }
        }
        return nodes;
    }

    private DynamicInsertMetadata? ReadDynamicInsertMetadata(Insert insert, string handle)
    {
        if (insert.Block is not { } block || insert.XDictionary is not { } dictionary ||
            !dictionary.TryGetEntry<CadDictionary>("AcDbBlockRepresentation", out var representation) ||
            representation is null ||
            !representation.TryGetEntry<BlockRepresentationData>("AcDbRepData", out var representationData) ||
            representationData?.Block is not { EvaluationGraph: not null } source ||
            !representation.TryGetEntry<CadDictionary>("AppDataCache", out var cacheRoot) || cacheRoot is null ||
            !cacheRoot.TryGetEntry<CadDictionary>("ACAD_ENHANCEDBLOCKDATA", out var cache) || cache is null)
            return null;

        var expectedSource = block.IsAnonymous ? block.Source : block;
        if (expectedSource?.Handle != source.Handle)
        {
            losses.Add("dynamic_insert_source_mismatch", "The INSERT representation and the block record do not identify the same dynamic source.", handle);
            return null;
        }

        var nodes = ReadGraphNodes(source);
        if (nodes is null)
            return null;
        string[] keys = cache.EntryNames;
        if (keys.Length > MaxDynamicCacheEntries)
        {
            losses.Add("dynamic_insert_cache_limit", "Dynamic INSERT property cache exceeds the metadata limit.", handle);
            return null;
        }

        var result = new DynamicInsertMetadata(Program.Handle(source.Handle), Program.Handle(representation.Handle), Program.Handle(cache.Handle));
        foreach (var node in nodes.Values)
        {
            if (node.Expression is BlockVisibilityParameter)
                result.VisibilityPropertyIds.Add(node.Id.ToString(CultureInfo.InvariantCulture));
        }
        foreach (var key in keys)
        {
            if (!int.TryParse(key, NumberStyles.None, CultureInfo.InvariantCulture, out int id) ||
                key != id.ToString(CultureInfo.InvariantCulture) ||
                !nodes.TryGetValue(id, out var node) ||
                DynamicLabel(node.Expression) is not { } label ||
                !cache.TryGetEntry<XRecord>(key, out var record) || record is null ||
                !TryReadDynamicScalar(node.Expression, record, out var value))
                continue;
            result.Properties.Add(key, value);
            result.Labels.Add(key, label);
            result.Kinds.Add(key, node.Expression.ObjectName);
            result.RecordHandles.Add(key, Program.Handle(record.Handle));
        }
        AddVisibilityContextHashes(result, cache, keys);
        return result;
    }

    private static string[]? VisibilityStateNames(EvaluationExpression expression)
    {
        if (expression is not BlockVisibilityParameter parameter || parameter.States.Count > MaxDynamicCacheEntries)
            return null;
        return parameter.States.Values.Select(state => state.Name).Where(ValidDynamicName).Order(StringComparer.Ordinal).ToArray();
    }

    // A visibility switch may only reuse another evaluated cache when all other
    // state is equal, including linear points and action tags with no scalar UI.
    private static void AddVisibilityContextHashes(DynamicInsertMetadata result, CadDictionary cache, string[] keys)
    {
        if (result.VisibilityPropertyIds.Count is 0 or > MaxDynamicContexts)
            return;
        var rows = new SortedDictionary<string, List<DynamicCacheTag>>(StringComparer.Ordinal);
        foreach (string key in keys)
        {
            if (!ValidDynamicName(key) || !cache.TryGetEntry<XRecord>(key, out var record) || record is null)
                return;
            var tags = new List<DynamicCacheTag>();
            foreach (var tag in record.Entries)
            {
                if (tags.Count == MaxDynamicRecordTags || tag.HasLinkedObject || CacheTagValue(tag.Value) is not { } value)
                    return;
                tags.Add(new DynamicCacheTag(tag.Code, value));
            }
            if (!rows.TryAdd(key, tags))
                return;
        }
        foreach (var id in result.VisibilityPropertyIds)
        {
            if (!result.Properties.ContainsKey(id))
                continue;
            var otherRows = rows.Where(row => row.Key != id).ToArray();
            using var buffer = new MemoryStream();
            try
            {
                using var bounded = new BoundedOutput(buffer, MaxDynamicContextBytes);
                JsonSerializer.Serialize(bounded, otherRows, Program.JsonOptions);
            }
            catch (IOException)
            {
                continue;
            }
            result.VisibilityContextHashes.Add(id, Convert.ToHexStringLower(SHA256.HashData(buffer.ToArray())));
        }
    }

    private static object? CacheTagValue(object? value) => value switch
    {
        byte or sbyte or short or ushort or int or uint or long or ulong or bool => value,
        string text when text.Length <= MaxDynamicNameLength && !text.Contains('\0') => text,
        double number when double.IsFinite(number) => number,
        float number when float.IsFinite(number) => number,
        XYZ point when double.IsFinite(point.X) && double.IsFinite(point.Y) && double.IsFinite(point.Z) => new[] { point.X, point.Y, point.Z },
        _ => null,
    };

    private static string? DynamicLabel(EvaluationExpression expression)
    {
        string? label = expression switch
        {
            BlockVisibilityParameter property => property.Label,
            BlockLookupParameter property => property.Label,
            BlockLinearParameter property => property.Label,
            BlockFlipParameter property => property.Label,
            BlockPolarParameter property => property.Label,
            BlockPointParameter property => property.Label,
            _ => null,
        };
        return ValidDynamicName(label) ? label : null;
    }

    private static bool ValidDynamicName(string? name) =>
        name is { Length: > 0 and <= MaxDynamicNameLength } && !string.IsNullOrWhiteSpace(name) && !name.Contains('\0');

    private static bool TryReadDynamicScalar(EvaluationExpression expression, XRecord record, out object value)
    {
        value = null!;
        int count = 0;
        object? found = null;
        foreach (var tag in record.Entries)
        {
            if (++count > MaxDynamicRecordTags)
                return false;
            object? candidate = expression switch
            {
                BlockVisibilityParameter or BlockLookupParameter when tag.Code == 1 && tag.Value is string text && ValidDynamicName(text) => text,
                BlockLinearParameter or BlockPolarParameter when tag.Code == 40 && tag.Value is double number && double.IsFinite(number) => number,
                BlockFlipParameter when tag.Code == 290 && tag.Value is bool state => state,
                _ => null,
            };
            if (candidate is null)
                continue;
            if (found is not null)
                return false;
            found = candidate;
        }
        if (found is null)
        {
            if (expression is not BlockLinearParameter || !AnchorLinearPoints.TryRead(record, out var distance))
                return false;
            found = distance;
        }
        value = found;
        return true;
    }

    private sealed record DynamicInsertMetadata(string SourceHandle, string RepresentationHandle, string CacheHandle)
    {
        public SortedDictionary<string, object> Properties { get; } = new(StringComparer.Ordinal);
        public SortedDictionary<string, string> Labels { get; } = new(StringComparer.Ordinal);
        public SortedDictionary<string, string> Kinds { get; } = new(StringComparer.Ordinal);
        public SortedDictionary<string, string> RecordHandles { get; } = new(StringComparer.Ordinal);
        public List<string> VisibilityPropertyIds { get; } = [];
        public SortedDictionary<string, string> VisibilityContextHashes { get; } = new(StringComparer.Ordinal);
    }

    private sealed record DynamicCacheTag(int Code, object Value);
}
