using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using Autodesk.Navisworks.Api;

// Lazy, read-only model-tree, global name-search, and room/space evidence
// adapter for a loaded Navisworks document. Paths are Document.Models paths
// and remain meaningful only for the current source document revision.
internal static class NwdModelTree
{
    private const int MaxPageSize = 160;
    private const int MaxSearchResults = 160;
    private const int MaxDirectChildren = 50000;
    private const int MaxDirectChildScanMs = 5000;
    private const int MaxRoomResultsPerTerm = 512;
    private const int MaxRoomResults = 400;
    private const int MaxAncestryDepth = 256;
    private const int MaxIsolationBranches = 30000;
    private const int MaxSearchQueryLength = 128;

    private static readonly string[] RoomTerms = {
        "room", "space", "помещ", "комнат"
    };

    private static readonly string[] RoomPropertyTerms = {
        "room", "space", "помещ", "комнат"
    };

    private static readonly string[] AnnotationTerms = {
        "text", "label", "tag", "annotation", "текст", "марка", "выноск", "подпись"
    };

    internal static Dictionary<string, object> ReadChildren(Document document, int[] parentPath, int offset, int limit)
    {
        RequireDocument(document);
        if (offset < 0) throw new ArgumentOutOfRangeException("offset", "Offset must be non-negative.");
        if (limit < 1 || limit > MaxPageSize)
            throw new ArgumentOutOfRangeException("limit", "Page size must be between 1 and 160.");

        ModelItem parent = null;
        IEnumerable<ModelItem> children;
        if (parentPath == null || parentPath.Length == 0)
        {
            children = TreeRoots(document);
        }
        else
        {
            parent = Resolve(document, parentPath);
            if (parent == null) throw new InvalidDataException("Tree parent path does not resolve in this document.");
            children = parent.Children;
        }

        var elapsed = Stopwatch.StartNew();
        var pageItems = new List<ModelItem>(limit);
        int seen = 0;
        bool hasMore = false;
        int enumerationTarget = checked(offset + limit + 1);
        foreach (ModelItem child in children)
        {
            if (seen >= MaxDirectChildren || elapsed.ElapsedMilliseconds >= MaxDirectChildScanMs)
                throw new InvalidDataException("Direct-child scan exceeded the 50000-node / 5000-ms safety limit.");
            if (seen >= offset && pageItems.Count < limit) pageItems.Add(child);
            ++seen;
            if (seen >= enumerationTarget)
            {
                hasMore = true;
                break;
            }
        }
        if (offset > seen) throw new ArgumentOutOfRangeException("offset", "Offset is beyond the direct-child count.");
        var page = new List<object>(pageItems.Count);
        foreach (ModelItem child in pageItems) page.Add(DescribeNode(document, child, true));

        int end = offset + pageItems.Count;
        int[] normalizedParentPath = parent == null ? new int[0] : PathOf(document, parent);
        Dictionary<string, double[]> documentBounds = parent == null && offset == 0 ? DocumentBounds(document) : null;
        return new Dictionary<string, object> {
            { "schema", "ai-cad.nwd.model-tree.v1" },
            { "operation", "tree" },
            { "parent_path", normalizedParentPath },
            { "offset", offset },
            { "limit", limit },
            { "total_children", hasMore ? null : (object)seen },
            { "returned_children", page.Count },
            { "next_offset", hasMore ? (object)end : null },
            { "complete", !hasMore },
            { "count_complete", !hasMore },
            { "source_units", document.Units.ToString() },
            { "meters_per_source_unit", MetresPerSourceUnit(document) },
            { "document_bounds_source", documentBounds == null ? null : documentBounds["source"] },
            { "document_bounds_m", documentBounds == null ? null : documentBounds["metres"] },
            { "children", page }
        };
    }

    internal static Dictionary<string, object> Search(Document document, string query, int limit)
    {
        RequireDocument(document);
        ValidateQuery(query);
        int boundedLimit = Math.Min(limit, MaxSearchResults);
        if (boundedLimit < 1) throw new ArgumentOutOfRangeException("limit", "Search limit must be at least one.");

        var elapsed = Stopwatch.StartNew();
        using (var matches = FindByName(document, query))
        {
            int total = matches.Count;
            var reports = new List<object>(Math.Min(total, boundedLimit));
            for (int index = 0; index < total && reports.Count < boundedLimit; ++index)
            {
                ModelItem item = matches[index];
                reports.Add(DescribeMatch(document, item, false));
            }

            return new Dictionary<string, object> {
                { "schema", "ai-cad.nwd.model-tree.v1" },
                { "operation", "search" },
                { "query", query },
                { "search_scope", "Autodesk Navisworks native Search over Item.Name for the loaded document." },
                { "index_path_basis", "Document.Models.CreateIndexPath; current loaded document revision only." },
                { "source_units", document.Units.ToString() },
                { "meters_per_source_unit", MetresPerSourceUnit(document) },
                { "total_matches", total },
                { "returned_matches", reports.Count },
                { "limit", boundedLimit },
                { "truncated", total > reports.Count },
                { "complete", total <= reports.Count },
                { "elapsed_ms", elapsed.ElapsedMilliseconds },
                { "matches", reports }
            };
        }
    }

    internal static Dictionary<string, object> DiscoverRooms(Document document, int limit)
    {
        RequireDocument(document);
        int boundedLimit = Math.Min(limit, MaxRoomResults);
        if (boundedLimit < 1) throw new ArgumentOutOfRangeException("limit", "Room search limit must be at least one.");

        var elapsed = Stopwatch.StartNew();
        var unique = new Dictionary<string, RoomCandidate>(StringComparer.Ordinal);
        var termCounts = new List<object>();
        bool sourceSearchTruncated = false;
        foreach (string term in RoomTerms)
        {
            using (var matches = FindByName(document, term))
            {
                int total = matches.Count;
                int read = Math.Min(total, MaxRoomResultsPerTerm);
                if (total > read) sourceSearchTruncated = true;
                for (int index = 0; index < read; ++index)
                {
                    ModelItem item = matches[index];
                    string key = PathKey(PathOf(document, item));
                    RoomCandidate candidate;
                    if (!unique.TryGetValue(key, out candidate))
                    {
                        candidate = new RoomCandidate { Item = item };
                        unique.Add(key, candidate);
                    }
                    candidate.Terms.Add(term);
                }
                termCounts.Add(new Dictionary<string, object> {
                    { "term", term }, { "total_matches", total }, { "examined_matches", read },
                    { "truncated", total > read }
                });
            }
        }

        var ordered = unique.Values
            .OrderBy(candidate => PathKey(PathOf(document, candidate.Item)), StringComparer.Ordinal)
            .ToList();
        int returned = Math.Min(ordered.Count, boundedLimit);
        var reports = new List<object>(returned);
        var evidenceCounts = new Dictionary<string, int>(StringComparer.Ordinal);
        for (int index = 0; index < returned; ++index)
        {
            ModelItem item = ordered[index].Item;
            Dictionary<string, object> report = DescribeMatch(document, item, true);
            Dictionary<string, object> evidence = ClassifyRoomCandidate(item, report);
            report.Add("room_evidence", evidence);
            report.Add("matched_terms", ordered[index].Terms.OrderBy(term => term, StringComparer.Ordinal).ToArray());
            string classification = (string)evidence["classification"];
            int count;
            evidenceCounts.TryGetValue(classification, out count);
            evidenceCounts[classification] = count + 1;
            reports.Add(report);
        }

        bool truncated = sourceSearchTruncated || ordered.Count > returned;
        return new Dictionary<string, object> {
            { "schema", "ai-cad.nwd.model-tree.v1" },
            { "operation", "rooms" },
            { "terms", RoomTerms },
            { "search_scope", "Bounded union of Autodesk Navisworks native Item.Name contains searches; candidates are evidence, not confirmed rooms." },
            { "source_units", document.Units.ToString() },
            { "meters_per_source_unit", MetresPerSourceUnit(document) },
            { "unique_name_matches", ordered.Count },
            { "returned_matches", returned },
            { "limit", boundedLimit },
            { "truncated", truncated },
            { "complete", !truncated },
            { "term_counts", termCounts },
            { "evidence_counts", evidenceCounts },
            { "interpretation", "A name hit may be a room/space, label, tag, or other annotation. Native class, geometry, bounds, and matching properties are returned as separate evidence; geometry presence alone does not prove an enclosed spatial volume." },
            { "elapsed_ms", elapsed.ElapsedMilliseconds },
            { "matches", reports }
        };
    }

    // Resolves only a current-document CreateIndexPath. The empty path denotes
    // the document root and therefore has no ModelItem to return.
    internal static ModelItem Resolve(Document document, int[] path)
    {
        RequireDocument(document);
        if (path == null || path.Length == 0) return null;
        for (int index = 0; index < path.Length; ++index)
            if (path[index] < 0) throw new ArgumentOutOfRangeException("path", "Index paths must be non-negative.");
        return document.Models.ResolveIndexPath(path) as ModelItem;
    }

    // Explicit visibility operation. Restores source-model visibility first,
    // then hides sibling branches along the target's ancestry. Tree browsing,
    // search, and selection do not change visibility.
    internal static Dictionary<string, object> Isolate(Document document, int[] path)
    {
        return Isolate(document, new[] { path });
    }

    // Isolates several model branches as one selection. The union of all
    // selected ancestry paths remains visible, and selected branches keep
    // their complete subtrees. No model file is saved or modified.
    internal static Dictionary<string, object> Isolate(Document document, int[][] paths)
    {
        RequireDocument(document);
        if (paths == null || paths.Length == 0)
            throw new ArgumentException("At least one non-root model-item path is required.", "paths");

        var requested = new List<IsolationTarget>();
        var byPath = new Dictionary<string, IsolationTarget>(StringComparer.Ordinal);
        foreach (int[] path in paths)
        {
            if (path == null || path.Length == 0)
                throw new ArgumentException("Every isolation path must identify a model item.", "paths");
            ModelItem item = Resolve(document, path);
            if (item == null) throw new InvalidDataException("An isolation path does not resolve in this document.");
            int[] canonicalPath = PathOf(document, item);
            string key = PathKey(canonicalPath);
            if (!byPath.ContainsKey(key))
            {
                var target = new IsolationTarget { Path = canonicalPath, Item = item };
                byPath.Add(key, target);
                requested.Add(target);
            }
        }

        // An explicitly selected ancestor already preserves every descendant;
        // it absorbs any redundant selected paths below it.
        var minimalTargets = new List<IsolationTarget>();
        foreach (IsolationTarget candidate in requested.OrderBy(target => target.Path.Length)
            .ThenBy(target => PathKey(target.Path), StringComparer.Ordinal))
        {
            bool covered = false;
            foreach (IsolationTarget selected in minimalTargets)
            {
                if (IsPathPrefix(selected.Path, candidate.Path)) { covered = true; break; }
            }
            if (!covered) minimalTargets.Add(candidate);
        }

        var allowedRoots = new HashSet<ModelItem>();
        var allowedNodes = new HashSet<ModelItem>();
        var allowedChildren = new Dictionary<ModelItem, HashSet<ModelItem>>();
        foreach (IsolationTarget target in minimalTargets)
        {
            var ancestry = new List<ModelItem>();
            int depth = 0;
            foreach (ModelItem item in target.Item.AncestorsAndSelf)
            {
                if (++depth > MaxAncestryDepth) throw new InvalidDataException("Isolation ancestry exceeds 256 nodes.");
                ancestry.Add(item);
            }
            ancestry.Reverse();
            if (ancestry.Count == 0) throw new InvalidDataException("Isolation target has no model ancestry.");
            allowedRoots.Add(ancestry[0]);
            allowedNodes.Add(ancestry[0]);
            for (int depthIndex = 0; depthIndex + 1 < ancestry.Count; ++depthIndex)
            {
                allowedNodes.Add(ancestry[depthIndex + 1]);
                HashSet<ModelItem> keep;
                if (!allowedChildren.TryGetValue(ancestry[depthIndex], out keep))
                {
                    keep = new HashSet<ModelItem>();
                    allowedChildren.Add(ancestry[depthIndex], keep);
                }
                keep.Add(ancestry[depthIndex + 1]);
            }
        }

        // Build all hidden branches before changing visibility, so a budget
        // failure cannot leave the in-memory model partially isolated.
        var hidden = new HashSet<ModelItem>();
        int visitedBranches = 0;
        foreach (ModelItem root in document.Models.RootItems)
        {
            ++visitedBranches;
            if (!allowedRoots.Contains(root)) hidden.Add(root);
            CheckIsolationBudget(hidden.Count, visitedBranches);
        }
        foreach (KeyValuePair<ModelItem, HashSet<ModelItem>> entry in allowedChildren)
        {
            foreach (ModelItem child in entry.Key.Children)
            {
                ++visitedBranches;
                if (!entry.Value.Contains(child)) hidden.Add(child);
                CheckIsolationBudget(hidden.Count, visitedBranches);
            }
        }

        document.Models.ResetAllHiddenToModelState();
        if (allowedNodes.Count > 0) document.Models.SetHidden(allowedNodes, false);
        if (hidden.Count > 0) document.Models.SetHidden(hidden, true);

        var result = new Dictionary<string, object> {
            { "schema", "ai-cad.nwd.model-tree.v1" },
            { "operation", "isolate" },
            { "index_paths", requested.Select(target => target.Path).ToArray() },
            { "isolation_roots", minimalTargets.Select(target => target.Path).ToArray() },
            { "hidden_branch_count", hidden.Count },
            { "restored_model_state_before_isolation", true },
            { "targets", minimalTargets.Select(target => DescribeNode(document, target.Item, true)).ToArray() }
        };
        if (requested.Count == 1)
        {
            result.Add("index_path", requested[0].Path);
            result.Add("target", DescribeNode(document, requested[0].Item, true));
        }
        return result;
    }

    // Selection is useful for native Navisworks UI navigation. The caller may
    // then call View.FocusOnCurrentSelection(); this method does not alter the
    // camera or visibility.
    internal static Dictionary<string, object> Select(Document document, int[] path)
    {
        RequireDocument(document);
        if (path == null || path.Length == 0) throw new ArgumentException("A non-root model-item path is required.", "path");
        ModelItem item = Resolve(document, path);
        if (item == null) throw new InvalidDataException("Selection path does not resolve in this document.");
        document.CurrentSelection.CopyFrom(new[] { item });
        return new Dictionary<string, object> {
            { "schema", "ai-cad.nwd.model-tree.v1" },
            { "operation", "select" },
            { "index_path", PathOf(document, item) },
            { "node", DescribeNode(document, item, true) }
        };
    }

    private static void CheckIsolationBudget(int hiddenCount, int seen)
    {
        if (hiddenCount > MaxIsolationBranches || seen > MaxIsolationBranches)
            throw new InvalidDataException("Isolation exceeds the 30000 direct-branch safety limit; visibility was not changed.");
    }

    private static bool IsPathPrefix(int[] prefix, int[] path)
    {
        if (prefix.Length > path.Length) return false;
        for (int index = 0; index < prefix.Length; ++index)
            if (prefix[index] != path[index]) return false;
        return true;
    }

    private static ModelItemCollection FindByName(Document document, string query)
    {
        using (var search = new Search())
        {
            search.Selection.SelectAll();
            search.PruneBelowMatch = false;
            search.SearchConditions.Add(SearchCondition.HasPropertyByName(
                PropertyCategoryNames.Item, DataPropertyNames.ItemName)
                .DisplayStringContains(query).IgnoreStringValueCase());
            return search.FindAll(document, false);
        }
    }

    private static Dictionary<string, object> DescribeNode(Document document, ModelItem item, bool includeBounds)
    {
        bool hasGeometry = item.HasGeometry;
        var result = new Dictionary<string, object> {
            { "index_path", PathOf(document, item) },
            { "index_path_basis", "Document.Models.CreateIndexPath; current loaded document revision only." },
            { "name", item.DisplayName ?? String.Empty },
            { "class_name", item.ClassName },
            { "class_display_name", item.ClassDisplayName },
            { "is_layer", item.IsLayer },
            { "has_geometry", hasGeometry },
            { "has_children", HasChildren(item) }
        };
        if (includeBounds)
        {
            Dictionary<string, double[]> bounds = ReadBounds(item, MetresPerSourceUnit(document));
            result.Add("bounds_source", bounds["source"]);
            result.Add("bounds_m", bounds["metres"]);
        }
        return result;
    }

    private static Dictionary<string, object> DescribeMatch(Document document, ModelItem item, bool includeProperties)
    {
        var result = DescribeNode(document, item, true);
        var ancestry = new List<object>();
        int depth = 0;
        foreach (ModelItem ancestor in item.AncestorsAndSelf)
        {
            if (++depth > MaxAncestryDepth) throw new InvalidDataException("Search match ancestry exceeds 256 nodes.");
            ancestry.Add(DescribeNode(document, ancestor, false));
        }
        ancestry.Reverse();
        result.Add("ancestry", ancestry);
        if (includeProperties) result.Add("property_samples", PropertySamples(item, 24));
        return result;
    }

    private static List<object> PropertySamples(ModelItem item, int limit)
    {
        var samples = new List<object>();
        foreach (var category in item.PropertyCategories)
        {
            foreach (var property in category.Properties)
            {
                string propertyName = ((property.Name ?? String.Empty) + " " + (property.DisplayName ?? String.Empty));
                if (!ContainsAny(propertyName, RoomPropertyTerms) &&
                    !ContainsAny(propertyName, new[] { "number", "area", "volume", "номер", "площад" })) continue;
                samples.Add(new Dictionary<string, object> {
                    { "category_name", category.Name },
                    { "category_display_name", category.DisplayName },
                    { "name", property.Name },
                    { "display_name", property.DisplayName },
                    { "data_type", property.Value.DataType.ToString() },
                    { "value_text", Truncate(property.Value.ToString(), 256) }
                });
                if (samples.Count >= limit) return samples;
            }
        }
        return samples;
    }

    private static Dictionary<string, object> ClassifyRoomCandidate(ModelItem item, Dictionary<string, object> report)
    {
        string searchable = ((item.DisplayName ?? String.Empty) + " " +
            (item.ClassName ?? String.Empty) + " " + (item.ClassDisplayName ?? String.Empty));
        bool roomTerm = ContainsAny(searchable, RoomTerms);
        bool annotation = ContainsAny(searchable, AnnotationTerms);
        bool geometry = item.HasGeometry;
        double[] bounds = report["bounds_m"] as double[];
        bool threeDimensionalBounds = bounds != null &&
            bounds[3] - bounds[0] > 0.000001 &&
            bounds[4] - bounds[1] > 0.000001 &&
            bounds[5] - bounds[2] > 0.000001;
        var propertySamples = report["property_samples"] as List<object>;
        bool roomMetadata = false;
        if (propertySamples != null)
        {
            foreach (object property in propertySamples)
            {
                var fields = property as Dictionary<string, object>;
                if (fields != null && ContainsAny(Convert.ToString(fields["name"], CultureInfo.InvariantCulture) + " " +
                    Convert.ToString(fields["display_name"], CultureInfo.InvariantCulture) + " " +
                    Convert.ToString(fields["category_name"], CultureInfo.InvariantCulture) + " " +
                    Convert.ToString(fields["category_display_name"], CultureInfo.InvariantCulture), RoomPropertyTerms))
                {
                    roomMetadata = true;
                    break;
                }
            }
        }

        string classification;
        string basis;
        if (annotation)
        {
            classification = "label_or_annotation_candidate";
            basis = "Node name or class identifies text, label, tag, or annotation; not a modeled room conclusion.";
        }
        else if (roomMetadata && geometry && threeDimensionalBounds)
        {
            classification = "spatial_object_evidence";
            basis = "Room/space-specific native property plus geometry and a non-degenerate 3D AABB; enclosed volume is not proven.";
        }
        else if (roomMetadata)
        {
            classification = "spatial_metadata_evidence";
            basis = "Room/space-specific native property found; a spatial solid is not proven.";
        }
        else if (roomTerm && geometry && threeDimensionalBounds)
        {
            classification = "modeled_geometry_candidate";
            basis = "Name/class contains a room/space term and native geometry has a non-degenerate 3D AABB; semantic room identity is unverified.";
        }
        else if (roomTerm && !geometry)
        {
            classification = "semantic_node_or_label_candidate";
            basis = "Name/class contains a room/space term but this node has no directly attached geometry.";
        }
        else
        {
            classification = "ambiguous_name_match";
            basis = "Name search matched a room/space term; model geometry and properties do not establish a room object.";
        }

        return new Dictionary<string, object> {
            { "classification", classification },
            { "basis", basis },
            { "name_or_class_room_term", roomTerm },
            { "room_specific_property", roomMetadata },
            { "annotation_class_or_name", annotation },
            { "has_geometry", geometry },
            { "non_degenerate_3d_bounds", threeDimensionalBounds },
            { "confirmed_room_or_space", false }
        };
    }

    private static bool HasChildren(ModelItem item) { return item.Children.Any(); }

    // Some Navisworks documents expose one synthetic SDK root whose own
    // CreateIndexPath is empty. The UI uses "-" for its virtual root, so expose
    // that SDK root's immediate children instead of returning an unaddressable
    // empty-path node. Other root items keep their native non-empty paths.
    private static IEnumerable<ModelItem> TreeRoots(Document document)
    {
        foreach (ModelItem root in document.Models.RootItems)
        {
            if (PathOf(document, root).Length == 0)
            {
                foreach (ModelItem child in root.Children) yield return child;
            }
            else
            {
                yield return root;
            }
        }
    }

    private static Dictionary<string, double[]> DocumentBounds(Document document)
    {
        double scale = MetresPerSourceUnit(document);
        using (var box = document.GetBoundingBox(true))
        {
            if (box.IsEmpty) return new Dictionary<string, double[]> { { "source", null }, { "metres", null } };
            return new Dictionary<string, double[]> {
                { "source", BoxValues(box.Min.X, box.Min.Y, box.Min.Z, box.Max.X, box.Max.Y, box.Max.Z, 1.0) },
                { "metres", BoxValues(box.Min.X, box.Min.Y, box.Min.Z, box.Max.X, box.Max.Y, box.Max.Z, scale) }
            };
        }
    }

    private static Dictionary<string, double[]> ReadBounds(ModelItem item, double scale)
    {
        using (var box = item.BoundingBox(false))
        {
            if (box.IsEmpty) return new Dictionary<string, double[]> { { "source", null }, { "metres", null } };
            return new Dictionary<string, double[]> {
                { "source", BoxValues(box.Min.X, box.Min.Y, box.Min.Z, box.Max.X, box.Max.Y, box.Max.Z, 1.0) },
                { "metres", BoxValues(box.Min.X, box.Min.Y, box.Min.Z, box.Max.X, box.Max.Y, box.Max.Z, scale) }
            };
        }
    }

    private static double[] BoxValues(double minX, double minY, double minZ,
        double maxX, double maxY, double maxZ, double scale)
    {
        return new[] {
            SafeScale(minX, scale), SafeScale(minY, scale), SafeScale(minZ, scale),
            SafeScale(maxX, scale), SafeScale(maxY, scale), SafeScale(maxZ, scale)
        };
    }

    private static double SafeScale(double value, double scale)
    {
        double result = value * scale;
        if (Double.IsNaN(result) || Double.IsInfinity(result))
            throw new InvalidDataException("Navisworks returned non-finite model bounds.");
        return result;
    }

    private static int[] PathOf(Document document, ModelItem item)
    {
        return document.Models.CreateIndexPath(item).ToArray();
    }

    private static string PathKey(int[] path)
    {
        return String.Join("/", path.Select(index => index.ToString(CultureInfo.InvariantCulture)).ToArray());
    }

    private static double MetresPerSourceUnit(Document document)
    {
        double scale = UnitConversion.ScaleFactor(document.Units, Units.Meters);
        if (Double.IsNaN(scale) || Double.IsInfinity(scale) || scale <= 0)
            throw new InvalidDataException("Navisworks document units cannot be converted to metres.");
        return scale;
    }

    private static bool ContainsAny(string value, IEnumerable<string> terms)
    {
        foreach (string term in terms)
            if (value.IndexOf(term, StringComparison.OrdinalIgnoreCase) >= 0) return true;
        return false;
    }

    private static string Truncate(string value, int maxLength)
    {
        if (value == null) return null;
        return value.Length <= maxLength ? value : value.Substring(0, maxLength);
    }

    private static void ValidateQuery(string query)
    {
        if (String.IsNullOrWhiteSpace(query)) throw new ArgumentException("Search query is empty.", "query");
        if (query.Length > MaxSearchQueryLength)
            throw new ArgumentException("Search query exceeds the 128-character limit.", "query");
    }

    private static void RequireDocument(Document document)
    {
        if (document == null) throw new ArgumentNullException("document");
    }

    private sealed class RoomCandidate
    {
        internal ModelItem Item;
        internal readonly HashSet<string> Terms = new HashSet<string>(StringComparer.Ordinal);
    }

    private sealed class IsolationTarget
    {
        internal int[] Path;
        internal ModelItem Item;
    }
}
