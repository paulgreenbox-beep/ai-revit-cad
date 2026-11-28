using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using Autodesk.Navisworks.Api;

// Native exact-name lookup and bounded target-only census; never saves a model.
internal sealed class NwdTrayData
{
    private const int MaxTargetNodes = 30000;
    private const int MaxBranches = 64;
    private const int MaxExamples = 6;
    private const int MaxAncestors = 512;
    private readonly Document owner;
    private readonly List<string> diagnostics = new List<string>();
    private readonly Layer[] layers = {
        new Layer("control", "Cable Tray Control", 1),
        new Layer("power", "Cable Tray Power", 2)
    };
    private object isolation;
    private bool searchComplete;

    private sealed class Sample
    {
        internal ModelItem Item;
        internal bool OriginallyHidden;
    }

    private sealed class Layer
    {
        internal readonly string Key;
        internal readonly string Name;
        internal readonly int Mask;
        internal readonly List<ModelItem> Branches = new List<ModelItem>();
        internal readonly List<Sample> Examples = new List<Sample>();
        internal long TreeNodes, SemanticNodes, GeometryNodes, InitiallyVisibleGeometry;
        internal bool CensusComplete = true;
        internal Layer(string key, string name, int mask) { Key = key; Name = name; Mask = mask; }
    }

    private NwdTrayData(Document document) { owner = document; }

    internal static NwdTrayData Inspect(Document document)
    {
        if (document == null) throw new ArgumentNullException("document");
        var result = new NwdTrayData(document);
        var elapsed = Stopwatch.StartNew();
        Progress("inspect_begin", 0);
        foreach (var layer in result.layers)
        {
            Progress("native_search_" + layer.Key, 0);
            using (var search = new Search())
            {
                search.Selection.SelectAll();
                search.PruneBelowMatch = false;
                search.SearchConditions.Add(SearchCondition.HasPropertyByName(
                    PropertyCategoryNames.Item, DataPropertyNames.ItemName)
                    .EqualValue(VariantData.FromDisplayString(layer.Name)).IgnoreStringValueCase());
                foreach (ModelItem item in search.FindAll(document, false))
                {
                    if (!String.Equals(item.DisplayName, layer.Name, StringComparison.OrdinalIgnoreCase)) continue;
                    if (layer.Branches.Count >= MaxBranches)
                        throw new InvalidDataException("Exact lookup exceeds 64-branch safety limit: " + layer.Name);
                    layer.Branches.Add(item);
                }
            }
            Progress("native_search_complete_" + layer.Key, layer.Branches.Count);
            if (layer.Branches.Count == 0) result.diagnostics.Add("Exact branch name not found: " + layer.Name);
            foreach (var branch in layer.Branches)
                if (!branch.IsLayer) result.diagnostics.Add("Exact named branch has IsLayer=false: " + layer.Name);
        }
        result.searchComplete = true;
        foreach (var layer in result.layers) result.Census(layer);
        Progress("inspect_complete", result.layers[0].TreeNodes + result.layers[1].TreeNodes);
        Console.WriteLine("tray_inspect_ms=" + elapsed.ElapsedMilliseconds);
        Console.Out.Flush();
        return result;
    }

    private void Census(Layer layer)
    {
        Progress("target_census_begin_" + layer.Key, 0);
        var elapsed = Stopwatch.StartNew();
        foreach (var branch in MinimalRoots(layer.Branches))
        {
            foreach (ModelItem item in branch.DescendantsAndSelf)
            {
                if (layer.TreeNodes >= MaxTargetNodes || elapsed.ElapsedMilliseconds >= 10000)
                {
                    layer.CensusComplete = false;
                    diagnostics.Add("Partial target census (30000-node / 10-second limit): " + layer.Name);
                    Progress("target_census_partial_" + layer.Key, layer.TreeNodes);
                    return;
                }
                bool geometry = item.HasGeometry;
                ++layer.TreeNodes;
                if (geometry)
                {
                    ++layer.GeometryNodes;
                    bool hidden = item.IsHidden;
                    if (!hidden) ++layer.InitiallyVisibleGeometry;
                    if (layer.Examples.Count < MaxExamples)
                        layer.Examples.Add(new Sample { Item = item, OriginallyHidden = hidden });
                }
                else ++layer.SemanticNodes;
                if (layer.TreeNodes % 5000 == 0) Progress("target_census_nodes_" + layer.Key, layer.TreeNodes);
            }
        }
        Progress("target_census_complete_" + layer.Key, layer.TreeNodes);
    }

    internal string LayerFor(ModelItem item)
    {
        if (item == null) return null;
        int mask = 0, count = 0;
        foreach (ModelItem ancestor in item.AncestorsAndSelf)
        {
            if (++count > MaxAncestors) throw new InvalidDataException("Picked ancestry exceeds safety limit.");
            foreach (var layer in layers)
                if (String.Equals(ancestor.DisplayName, layer.Name, StringComparison.OrdinalIgnoreCase)) mask |= layer.Mask;
        }
        return mask == 1 ? "control" : mask == 2 ? "power" : mask == 3 ? "both" : null;
    }

    // Only the named source branches; never a global managed document traversal.
    // The caller owns its time/node budget while enumerating this lazy sequence.
    internal IEnumerable<ModelItem> GeometryItems(string filter)
    {
        if (filter != "all" && filter != "both" && filter != "control" && filter != "power")
            throw new ArgumentException("Expected all, control, power or both.", "filter");
        int mask = filter == "control" ? 1 : filter == "power" ? 2 : 3;
        var selected = new List<ModelItem>();
        foreach (var layer in layers)
        {
            if ((layer.Mask & mask) == 0) continue;
            if (layer.Branches.Count == 0) throw new InvalidDataException("Requested branch missing: " + layer.Name);
            selected.AddRange(layer.Branches);
        }
        var elapsed = Stopwatch.StartNew();
        int nodes = 0;
        foreach (var branch in MinimalRoots(selected))
            foreach (ModelItem item in branch.DescendantsAndSelf)
            {
                if (++nodes > 60000 || elapsed.ElapsedMilliseconds > 20000)
                    throw new InvalidDataException("Target primitive-pick traversal limit exceeded; partial selection rejected.");
                if (item.HasGeometry) yield return item;
            }
    }

    internal void Isolate(Document document, string filter)
    {
        Progress("isolate_begin", 0);
        if (document == null || !document.Equals(owner)) throw new ArgumentException("Use inventoried document.", "document");
        if (filter != "all" && filter != "control" && filter != "power" && filter != "both")
            throw new ArgumentException("Expected all, control, power or both.", "filter");
        if (filter == "all")
        {
            isolation = new Dictionary<string, object> { { "filter", filter }, { "visibility_changed", false } };
            Progress("isolate_all_unchanged", 0);
            return;
        }
        int mask = filter == "control" ? 1 : filter == "power" ? 2 : 3;
        var selected = new List<ModelItem>();
        foreach (var layer in layers)
        {
            if ((mask & layer.Mask) == 0) continue;
            if (layer.Branches.Count == 0) throw new InvalidDataException("Requested branch missing: " + layer.Name);
            selected.AddRange(layer.Branches);
        }
        var roots = MinimalRoots(selected);
        var rootSet = new HashSet<ModelItem>(roots);
        var paths = new HashSet<ModelItem>();
        foreach (var root in roots)
        {
            int depth = 0;
            foreach (ModelItem ancestor in root.AncestorsAndSelf)
            {
                if (++depth > MaxAncestors) throw new InvalidDataException("Target ancestry exceeds safety limit.");
                paths.Add(ancestor);
            }
            if (root.FindFirstGeometry() == null) throw new InvalidDataException("Requested branch has no native geometry: " + root.DisplayName);
        }
        var hiddenSet = new HashSet<ModelItem>();
        foreach (ModelItem root in document.Models.RootItems)
            if (!paths.Contains(root)) hiddenSet.Add(root);
        foreach (var ancestor in paths)
        {
            if (rootSet.Contains(ancestor)) continue;
            if (ancestor.HasGeometry) throw new InvalidDataException("Target ancestor has own geometry; strict isolation unsupported.");
            foreach (ModelItem sibling in ancestor.Children)
            {
                if (!paths.Contains(sibling)) hiddenSet.Add(sibling);
                if (hiddenSet.Count > 100000) throw new InvalidDataException("Immediate-sibling safety limit exceeded.");
            }
        }
        var hidden = new ModelItemCollection();
        hidden.AddRange(hiddenSet);
        Progress("isolate_reset_hidden", paths.Count);
        document.Models.ResetAllHidden();
        Progress("isolate_hide_siblings", hidden.Count);
        document.Models.SetHidden(hidden, true);
        long visibleSamples = 0, hiddenSamples = 0;
        int hiddenTargets = 0, visibleExcludedRoots = 0;
        foreach (var root in roots) if (root.IsHidden) ++hiddenTargets;
        foreach (var root in hiddenSet) if (!root.IsHidden) ++visibleExcludedRoots;
        foreach (var layer in layers)
            if ((mask & layer.Mask) != 0)
                foreach (var sample in layer.Examples)
                    if (sample.Item.IsHidden) ++hiddenSamples; else ++visibleSamples;
        bool verified = hiddenTargets == 0 && visibleExcludedRoots == 0 && hiddenSamples == 0;
        isolation = new Dictionary<string, object> {
            { "filter", filter }, { "visibility_changed", true }, { "hidden_branch_count", hidden.Count },
            { "matched_root_count", roots.Count }, { "hidden_target_branch_count", hiddenTargets },
            { "visible_excluded_branch_count", visibleExcludedRoots },
            { "retained_visible_geometry_sample_count", visibleSamples }, { "hidden_target_geometry_sample_count", hiddenSamples },
            { "unwanted_visible_geometry_node_count", null }, { "verified", verified },
            { "verification_scope", "Matched roots, excluded immediate sibling roots and bounded target geometry samples. No global geometry census." }
        };
        if (!verified) throw new InvalidDataException("Native branch/sample visibility verification failed; possible shared instance conflict.");
        Progress("isolate_complete", hidden.Count);
    }

    private static List<ModelItem> MinimalRoots(List<ModelItem> branches)
    {
        var source = new HashSet<ModelItem>(branches);
        var result = new List<ModelItem>();
        foreach (var branch in source)
        {
            bool nested = false;
            int depth = 0;
            foreach (ModelItem ancestor in branch.Ancestors)
            {
                if (++depth > MaxAncestors) throw new InvalidDataException("Branch ancestry exceeds safety limit.");
                if (source.Contains(ancestor)) { nested = true; break; }
            }
            if (!nested) result.Add(branch);
        }
        return result;
    }

    internal object ToReport()
    {
        Progress("report_begin", 0);
        var reports = new List<object>();
        foreach (var layer in layers)
        {
            var branches = new List<object>();
            foreach (var branch in layer.Branches)
            {
                Progress("report_branch_" + layer.Key, branches.Count);
                branches.Add(Describe(branch, false));
            }
            var examples = new List<object>();
            foreach (var example in layer.Examples)
            {
                Progress("report_example_" + layer.Key, examples.Count);
                var description = Describe(example.Item, true);
                description.Add("originally_hidden", example.OriginallyHidden);
                examples.Add(description);
            }
            reports.Add(new Dictionary<string, object> {
                { "key", layer.Key }, { "requested_name", layer.Name }, { "found", layer.Branches.Count != 0 },
                { "match_count", layer.Branches.Count }, { "tree_node_count", layer.TreeNodes },
                { "semantic_node_count", layer.SemanticNodes }, { "geometry_node_count", layer.GeometryNodes },
                { "initially_visible_geometry_node_count", layer.InitiallyVisibleGeometry },
                { "census_complete", layer.CensusComplete }, { "count_status", layer.CensusComplete ? "complete target-subtree census" : "partial observed target-subtree census" },
                { "census_node_limit", MaxTargetNodes }, { "census_time_limit_ms", 10000 },
                { "primitive_count", null }, { "fragment_count", null }, { "composite_node_count", null }, { "insert_node_count", null },
                { "aggregate_geometry_detail_status", "not_collected; primitive/fragment data queried only for bounded examples" },
                { "branches", branches }, { "examples", examples }, { "examples_limit", MaxExamples }
            });
        }
        Progress("report_complete", reports.Count);
        return new Dictionary<string, object> {
            { "schema", "ai-cad.nwd-trays.inventory.v1" }, { "document_units", owner.Units.ToString() },
            { "model_count", owner.Models.Count }, { "scan_complete", searchComplete },
            { "scan_scope", "Two exact native Item.Name searches over all descendants; no managed global census." },
            { "global_node_count", null }, { "global_scan_status", "not_collected" }, { "scanned_node_count", null },
            { "diagnostics", diagnostics }, { "layers", reports }, { "isolation", isolation },
            { "count_definitions", new Dictionary<string, object> {
                { "scan_complete", "Both native exact-name searches completed; check separate per-target census_complete." },
                { "tree_node_count", "Observed hierarchy nodes in disjoint target subtrees, including roots; check census_complete." },
                { "semantic_node_count", "Observed nodes without directly attached geometry; not physical BIM quantities." },
                { "geometry_node_count", "Observed HasGeometry nodes; not extracted meshes or physical element quantities." },
                { "primitive_count", "Aggregate not collected (null); example values count native triangles, lines and points." }
            } }
        };
    }

    private Dictionary<string, object> Describe(ModelItem item, bool includeProperties)
    {
        var names = new List<string>();
        int depth = 0;
        foreach (ModelItem ancestor in item.AncestorsAndSelf)
        {
            if (++depth > MaxAncestors) throw new InvalidDataException("Report ancestry exceeds safety limit.");
            names.Add(ancestor.DisplayName ?? "");
        }
        names.Reverse();
        Model model = item.Model;
        bool hasGeometry = item.HasGeometry;
        var report = new Dictionary<string, object> {
            { "index_path", new List<int>(owner.Models.CreateIndexPath(item)) },
            { "index_path_basis", "Document.Models.CreateIndexPath" }, { "hierarchy_names", names },
            { "display_name", item.DisplayName }, { "class_name", item.ClassName }, { "class_display_name", item.ClassDisplayName },
            { "instance_guid", item.InstanceGuid.ToString() }, { "is_layer", item.IsLayer },
            { "is_composite", item.IsComposite }, { "is_insert", item.IsInsert }, { "has_geometry", hasGeometry },
            { "currently_hidden", item.IsHidden }, { "layer", LayerFor(item) },
            { "model_guid", model == null ? null : model.Guid.ToString() },
            { "model_source_guid", model == null ? null : model.SourceGuid.ToString() },
            { "model_file", model == null ? null : model.FileName }, { "model_source_file", model == null ? null : model.SourceFileName }
        };
        using (var box = item.BoundingBox(false))
            report.Add("world_bounds", box.IsEmpty ? null : new Dictionary<string, object> {
                { "min", new double[] { box.Min.X, box.Min.Y, box.Min.Z } },
                { "max", new double[] { box.Max.X, box.Max.Y, box.Max.Z } }
            });
        if (hasGeometry)
        {
            var geometry = item.Geometry;
            report.Add("primitive_count", geometry.PrimitiveCount);
            report.Add("fragment_count", geometry.FragmentCount);
            report.Add("primitive_types", geometry.PrimitiveTypes.ToString());
            report.Add("geometry_basis", "Native geometry metadata; world_bounds is not an extracted mesh.");
        }
        if (includeProperties)
        {
            var properties = new List<object>();
            foreach (var category in item.PropertyCategories)
            {
                foreach (var property in category.Properties)
                {
                    if (properties.Count >= 8) break;
                    properties.Add(new Dictionary<string, object> {
                        { "category_name", category.Name }, { "category_display_name", category.DisplayName },
                        { "name", property.Name }, { "display_name", property.DisplayName },
                        { "data_type", property.Value.DataType.ToString() }, { "value_text", property.Value.ToString() }
                    });
                }
                if (properties.Count >= 8) break;
            }
            report.Add("property_samples", properties);
            report.Add("property_samples_limit", 8);
        }
        return report;
    }

    private static void Progress(string stage, long count)
    {
        Console.WriteLine("stage=tray_" + stage + " count=" + count);
        Console.Out.Flush();
    }
}
