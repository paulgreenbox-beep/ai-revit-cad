using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using Autodesk.Navisworks.Api;
using Com = Autodesk.Navisworks.Api.Interop.ComApi;
using Bridge = Autodesk.Navisworks.Api.ComApi.ComApiBridge;

// Streaming TOP-only picking of actual COM primitives. No mesh/scene is exported.
internal static class NwdTrayPicker
{
    private const int MaxGeometryNodes = 60000;
    private const int MaxCandidates = 128;
    private const int MaxFragments = 512;
    private const int MaxPrimitives = 250000;
    private const int MaxMilliseconds = 20000;
    private const double SectionPadding = 1e-7;

    internal static object PickTop(Document document, NwdTrayData tray, string filter,
        double worldX, double worldY, double tolerance, NwdSectionBox section, int[][] isolated)
    {
        if (document == null || tray == null) throw new ArgumentNullException("document/tray");
        if (!Finite(worldX) || !Finite(worldY) || !Finite(tolerance) || tolerance < 0 || tolerance > 1)
            throw new ArgumentException("TOP picking needs finite XY and tolerance between zero and one document unit.");
        // COM unit equivalence is accepted only for the currently verified metre document case.
        if (document.Units != Units.Meters)
            throw new NotSupportedException("COM TOP picking is verified only for document.Units=Meters.");
        var budget = new Budget();
        bool scopedSection = section != null && filter == "all" && isolated != null && isolated.Length > 0;
        var sourceItems = scopedSection
            ? IsolatedGeometryItems(document, isolated, budget)
            : tray.GeometryItems(filter);
        ModelItem winner = null;
        Hit best = null;
        double maximumBoundsResidual = 0, maximumBoundsEpsilon = 0;
        int geometryNodes = 0, candidates = 0, fragments = 0, testedFragments = 0;
        Console.WriteLine("stage=tray_pick_top_begin");
        Console.Out.Flush();
        foreach (ModelItem item in sourceItems)
        {
            budget.Check();
            if (++geometryNodes > MaxGeometryNodes) throw new InvalidDataException("TOP geometry scan limit exceeded; partial winner rejected.");
            if (item.IsHidden || (section != null && !VisibleAncestry(item))) continue;
            Box itemBox;
            using (var native = item.Geometry.BoundingBox)
            {
                if (native.IsEmpty) continue;
                itemBox = Box.Native(native);
            }
            if (!itemBox.NearXY(worldX, worldY, tolerance)
                || (section != null && !itemBox.Intersects(section, SectionPadding))) continue;
            if (best != null && itemBox.Max.Z < best.Point.Z - 1e-9) continue;
            if (++candidates > MaxCandidates) throw new InvalidDataException("TOP candidate geometry limit exceeded; partial winner rejected.");
            var path = (Com.InwOaPath3)(object)Bridge.ToInwOaPath(item);
            foreach (Com.InwOaFragment3 fragment in path.Fragments())
            {
                budget.Check();
                if (++fragments > MaxFragments) throw new InvalidDataException("TOP fragment limit exceeded; partial winner rejected.");
                var nativeFragmentBox = (Com.InwLBox3f)(object)fragment.GetWorldBox();
                if (nativeFragmentBox.IsEmpty) continue;
                Box fragmentBox = Box.ComBox(nativeFragmentBox);
                double epsilon = Math.Max(0.0001, fragmentBox.MaxAbsolute() * 2.5e-7);
                if (!itemBox.Contains(fragmentBox.Min, epsilon) || !itemBox.Contains(fragmentBox.Max, epsilon))
                    throw new InvalidDataException("COM fragment world bounds disagree with native ModelGeometry world bounds; picking refused.");
                if (!fragmentBox.NearXY(worldX, worldY, section == null ? tolerance : epsilon)
                    || (section != null && !fragmentBox.Intersects(section, epsilon))) continue;
                if (best != null && fragmentBox.Max.Z < best.Point.Z - 1e-9) continue;
                var transform = (Com.InwLTransform3f3)(object)fragment.GetLocalToWorldMatrix();
                var callback = new PrimitiveVisitor(Matrix(transform.Matrix), fragmentBox,
                    epsilon, worldX, worldY, tolerance, section, budget);
                ++testedFragments;
                fragment.GenerateSimplePrimitives(Com.nwEVertexProperty.eNONE, callback);
                budget.Check();
                if (callback.Failure != null) throw new InvalidDataException(callback.Failure);
                if (callback.VertexCount == 0) throw new NotSupportedException("Candidate fragment produced no supported actual primitives.");
                double residual = callback.Observed.Residual(fragmentBox);
                if (residual > epsilon)
                    throw new InvalidDataException("Transformed primitive bounds disagree with native fragment world bounds (residual=" + residual + "); picking refused.");
                maximumBoundsResidual = Math.Max(maximumBoundsResidual, residual);
                maximumBoundsEpsilon = Math.Max(maximumBoundsEpsilon, epsilon);
                if (Better(callback.Best, best)) { best = callback.Best; winner = item; }
            }
        }
        Console.WriteLine("stage=tray_pick_top_complete geometry=" + geometryNodes + " candidates=" + candidates
            + " fragments=" + testedFragments + " primitives=" + budget.Primitives);
        Console.Out.Flush();
        if (winner == null || best == null) return null;
        return new Dictionary<string, object> {
            { "layer", tray.LayerFor(winner) }, { "display_name", winner.DisplayName },
            { "class_name", winner.ClassName }, { "instance_guid", winner.InstanceGuid.ToString() },
            { "index_path", new List<int>(document.Models.CreateIndexPath(winner)) },
            { "point_m", new double[] { best.Point.X, best.Point.Y, best.Point.Z } },
            { "method", best.Method }, { "distance_xy_m", best.Distance },
            { "normal_world", best.Normal },
            { "verified", true }, { "verification_scope", section == null
                ? "Highest actual supported primitive in visible requested tray branches within XY tolerance; TOP orthographic only."
                : "Highest actual source triangle on the calibrated TOP ray inside the verified clipping box. No clipping caps or engineering approval." },
            { "geometry_scope", scopedSection ? "isolated_visible_branches" : "visible_tray_branches" },
            { "transform", "Fragment.GetLocalToWorldMatrix; full column-vector 4x4 affine transform, checked against native world bounds." },
            { "bounds_validation_max_residual_m", maximumBoundsResidual }, { "bounds_validation_max_epsilon_m", maximumBoundsEpsilon },
            { "geometry_nodes_scanned", geometryNodes }, { "candidate_geometry_count", candidates },
            { "fragments_tested", testedFragments }, { "primitives_tested", budget.Primitives },
            { "scan_complete", true }, { "elapsed_ms", budget.Elapsed.ElapsedMilliseconds }
        };
    }

    private static IEnumerable<ModelItem> IsolatedGeometryItems(Document document, int[][] paths, Budget budget)
    {
        var seen = new HashSet<ModelItem>();
        int nodes = 0;
        foreach (int[] path in paths)
        {
            ModelItem root = NwdModelTree.Resolve(document, path);
            if (root == null) throw new InvalidDataException("Surface-pick isolation path no longer resolves.");
            foreach (ModelItem item in root.DescendantsAndSelf)
            {
                budget.Check();
                if (++nodes > MaxGeometryNodes)
                    throw new InvalidDataException("Section surface-pick traversal limit exceeded; partial winner rejected.");
                if (seen.Add(item) && item.HasGeometry) yield return item;
            }
        }
    }

    private static bool VisibleAncestry(ModelItem item)
    {
        for (var parent = item.Parent; parent != null; parent = parent.Parent)
            if (parent.IsHidden) return false;
        return true;
    }

    private static double[] Matrix(object value)
    {
        var source = value as Array;
        if (source == null || source.Rank != 1 || source.Length != 16) throw new NotSupportedException("Expected full 16-value fragment transform.");
        var result = new double[16];
        int first = source.GetLowerBound(0);
        for (int i = 0; i < 16; ++i)
        {
            result[i] = Convert.ToDouble(source.GetValue(first + i));
            if (!Finite(result[i])) throw new InvalidDataException("Non-finite fragment transform.");
        }
        if (Math.Abs(result[3]) > 1e-12 || Math.Abs(result[7]) > 1e-12 || Math.Abs(result[11]) > 1e-12 || Math.Abs(result[15] - 1) > 1e-12)
            throw new NotSupportedException("Non-affine fragment transforms are unsupported.");
        return result;
    }

    private static bool Finite(double v) { return !Double.IsNaN(v) && !Double.IsInfinity(v); }
    private static bool Better(Hit candidate, Hit current)
    {
        return candidate != null && (current == null || candidate.Point.Z > current.Point.Z + 1e-9
            || (Math.Abs(candidate.Point.Z - current.Point.Z) <= 1e-9 && candidate.Distance < current.Distance));
    }

    private static Hit MakeHit(V p, double x, double y, double tolerance,
        NwdSectionBox section, string method, double[] normal = null)
    {
        double dx = p.X - x, dy = p.Y - y;
        double distance = Math.Sqrt(dx * dx + dy * dy);
        if (distance > tolerance + 1e-8) return null;
        if (section != null && (normal == null
            || p.X < section.MinX - SectionPadding || p.X > section.MaxX + SectionPadding
            || p.Y < section.MinY - SectionPadding || p.Y > section.MaxY + SectionPadding
            || p.Z < section.MinZ - SectionPadding || p.Z > section.MaxZ + SectionPadding)) return null;
        return new Hit { Point = p, Distance = distance, Method = method, Normal = normal };
    }

    private static Hit IntersectTopTriangle(V a, V b, V c, double x, double y,
        double tolerance, NwdSectionBox section)
    {
        double bx = b.X - a.X, by = b.Y - a.Y, cx = c.X - a.X, cy = c.Y - a.Y;
        double determinant = bx * cy - by * cx;
        if (Math.Abs(determinant) <= 1e-18) return null;
        double u = ((x - a.X) * cy - (y - a.Y) * cx) / determinant;
        double v = (bx * (y - a.Y) - by * (x - a.X)) / determinant;
        double w = 1 - u - v;
        if (u < -1e-10 || v < -1e-10 || w < -1e-10) return null;
        u = Math.Max(0, u); v = Math.Max(0, v); w = Math.Max(0, w);
        double sum = u + v + w;
        u /= sum; v /= sum;
        double bz = b.Z - a.Z, cz = c.Z - a.Z;
        double nx = by * cz - bz * cy, ny = bz * cx - bx * cz;
        double length = Math.Sqrt(nx * nx + ny * ny + determinant * determinant);
        if (!Finite(length) || length <= 0) return null;
        return MakeHit(new V(a.X + u * bx + v * cx, a.Y + u * by + v * cy, a.Z + u * bz + v * cz),
            x, y, tolerance, section, section == null ? "top-com-actual-triangle" : "top-com-section-triangle",
            new[] { nx / length, ny / length, determinant / length });
    }

    private struct V
    {
        internal double X, Y, Z;
        internal V(double x, double y, double z) { X = x; Y = y; Z = z; }
    }
    private sealed class Hit
    {
        internal V Point;
        internal double Distance;
        internal string Method;
        internal double[] Normal;
    }
    private sealed class Budget
    {
        internal readonly Stopwatch Elapsed = Stopwatch.StartNew();
        internal long Primitives;
        internal void Check()
        {
            if (Elapsed.ElapsedMilliseconds > MaxMilliseconds || Primitives > MaxPrimitives)
                throw new COMException("TOP primitive work limit exceeded; partial winner rejected.", unchecked((int)0x80004004));
        }
    }
    private struct Box
    {
        internal V Min, Max;
        internal bool Set;
        internal static Box Native(BoundingBox3D box)
        {
            return new Box { Min = new V(box.Min.X, box.Min.Y, box.Min.Z), Max = new V(box.Max.X, box.Max.Y, box.Max.Z), Set = true };
        }
        internal static Box ComBox(Com.InwLBox3f box)
        {
            var min = (Com.InwLPos3f)(object)box.min_pos;
            var max = (Com.InwLPos3f)(object)box.max_pos;
            return new Box { Min = new V(min.data1, min.data2, min.data3), Max = new V(max.data1, max.data2, max.data3), Set = true };
        }
        internal bool NearXY(double x, double y, double t)
        {
            return x >= Min.X - t && x <= Max.X + t && y >= Min.Y - t && y <= Max.Y + t;
        }
        internal bool Intersects(NwdSectionBox s, double e)
        {
            return Max.X >= s.MinX - e && Min.X <= s.MaxX + e
                && Max.Y >= s.MinY - e && Min.Y <= s.MaxY + e
                && Max.Z >= s.MinZ - e && Min.Z <= s.MaxZ + e;
        }
        internal bool Contains(V p, double e)
        {
            return Finite(p.X) && Finite(p.Y) && Finite(p.Z) && p.X >= Min.X - e && p.X <= Max.X + e
                && p.Y >= Min.Y - e && p.Y <= Max.Y + e && p.Z >= Min.Z - e && p.Z <= Max.Z + e;
        }
        internal double MaxAbsolute()
        {
            return Math.Max(Math.Max(Math.Max(Math.Abs(Min.X), Math.Abs(Max.X)), Math.Max(Math.Abs(Min.Y), Math.Abs(Max.Y))), Math.Max(Math.Abs(Min.Z), Math.Abs(Max.Z)));
        }
        internal void Add(V p)
        {
            if (!Set) { Min = Max = p; Set = true; return; }
            Min = new V(Math.Min(Min.X, p.X), Math.Min(Min.Y, p.Y), Math.Min(Min.Z, p.Z));
            Max = new V(Math.Max(Max.X, p.X), Math.Max(Max.Y, p.Y), Math.Max(Max.Z, p.Z));
        }
        internal double Residual(Box other)
        {
            return Math.Max(Math.Max(Math.Max(Math.Abs(Min.X - other.Min.X), Math.Abs(Max.X - other.Max.X)),
                Math.Max(Math.Abs(Min.Y - other.Min.Y), Math.Abs(Max.Y - other.Max.Y))), Math.Max(Math.Abs(Min.Z - other.Min.Z), Math.Abs(Max.Z - other.Max.Z)));
        }
    }

    [ComVisible(true)]
    [ClassInterface(ClassInterfaceType.None)]
    private sealed class PrimitiveVisitor : Com.InwSimplePrimitivesCB
    {
        private readonly double[] matrix;
        private readonly Box bounds;
        private readonly double epsilon, x, y, tolerance;
        private readonly NwdSectionBox section;
        private readonly Budget budget;
        internal Box Observed;
        internal Hit Best;
        internal int VertexCount;
        internal string Failure;
        internal PrimitiveVisitor(double[] transform, Box nativeBounds, double validationEpsilon,
            double worldX, double worldY, double tol, NwdSectionBox clip, Budget work)
        {
            matrix = transform; bounds = nativeBounds; epsilon = validationEpsilon;
            x = worldX; y = worldY; tolerance = tol; section = clip; budget = work;
        }
        private V World(Com.InwSimpleVertex vertex)
        {
            var source = vertex.coord as Array;
            if (source == null || source.Rank != 1 || source.Length < 3) throw new InvalidDataException("Invalid primitive vertex array.");
            int first = source.GetLowerBound(0);
            double a = Convert.ToDouble(source.GetValue(first)), b = Convert.ToDouble(source.GetValue(first + 1)), c = Convert.ToDouble(source.GetValue(first + 2));
            var p = new V(matrix[0] * a + matrix[4] * b + matrix[8] * c + matrix[12],
                matrix[1] * a + matrix[5] * b + matrix[9] * c + matrix[13],
                matrix[2] * a + matrix[6] * b + matrix[10] * c + matrix[14]);
            if (!bounds.Contains(p, epsilon)) Failure = "Transformed primitive escapes native fragment world bounds; picking refused.";
            Observed.Add(p); ++VertexCount;
            return p;
        }
        private void Begin() { ++budget.Primitives; budget.Check(); }
        private void Add(V p, string method)
        {
            var hit = MakeHit(p, x, y, tolerance, section, method);
            if (Better(hit, Best)) Best = hit;
        }
        private void Segment(V a, V b, string method)
        {
            double dx = b.X - a.X, dy = b.Y - a.Y;
            double length = dx * dx + dy * dy;
            double t = length <= 1e-24 ? (a.Z >= b.Z ? 0 : 1) : Math.Max(0, Math.Min(1, ((x - a.X) * dx + (y - a.Y) * dy) / length));
            Add(new V(a.X + t * dx, a.Y + t * dy, a.Z + t * (b.Z - a.Z)), method);
        }
        public void Triangle(Com.InwSimpleVertex v1, Com.InwSimpleVertex v2, Com.InwSimpleVertex v3)
        {
            Begin(); V a = World(v1), b = World(v2), c = World(v3);
            var hit = IntersectTopTriangle(a, b, c, x, y, tolerance, section);
            if (Better(hit, Best)) Best = hit;
            if (section != null) return;
            Segment(a, b, "top-com-triangle-edge-tolerance");
            Segment(b, c, "top-com-triangle-edge-tolerance");
            Segment(c, a, "top-com-triangle-edge-tolerance");
        }
        public void Line(Com.InwSimpleVertex v1, Com.InwSimpleVertex v2)
        {
            Begin(); V a = World(v1), b = World(v2);
            if (section == null) Segment(a, b, "top-com-actual-line-tolerance");
        }
        public void Point(Com.InwSimpleVertex vertex)
        {
            Begin(); V point = World(vertex);
            if (section == null) Add(point, "top-com-actual-point-tolerance");
        }
        public void SnapPoint(Com.InwSimpleVertex vertex) { /* Native snap hints are not source primitives. */ }
    }
}
