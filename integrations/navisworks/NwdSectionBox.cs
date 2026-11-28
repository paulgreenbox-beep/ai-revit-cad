using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Web.Script.Serialization;
using Autodesk.Navisworks.Api;

// Native XYZ section-box state on an existing Navisworks View. Never saves a document.
internal sealed class NwdSectionBox
{
    internal readonly double MinX, MinY, MinZ, MaxX, MaxY, MaxZ;

    internal NwdSectionBox(double minX, double minY, double minZ, double maxX, double maxY, double maxZ)
    {
        double[] values = { minX, minY, minZ, maxX, maxY, maxZ };
        foreach (double value in values)
            if (!Finite(value)) throw new ArgumentException("Section-box coordinates must be finite.");
        if (minX >= maxX || minY >= maxY || minZ >= maxZ)
            throw new ArgumentException("Section box requires minX < maxX, minY < maxY and minZ < maxZ.");
        if (!Finite(maxX - minX) || !Finite(maxY - minY) || !Finite(maxZ - minZ))
            throw new ArgumentException("Section-box extents overflow.");
        MinX = minX; MinY = minY; MinZ = minZ; MaxX = maxX; MaxY = maxY; MaxZ = maxZ;
    }

    internal static NwdSectionBox FromMeters(Document document,
        double minX, double minY, double minZ, double maxX, double maxY, double maxZ)
    {
        if (document == null) throw new ArgumentNullException("document");
        double scale = UnitConversion.ScaleFactor(Units.Meters, document.Units);
        return new NwdSectionBox(minX * scale, minY * scale, minZ * scale,
            maxX * scale, maxY * scale, maxZ * scale);
    }

    // Constructor coordinates are already in document units. Caller disposes the returned native box.
    internal BoundingBox3D ToNativeBounds()
    {
        return new BoundingBox3D(new Point3D(MinX, MinY, MinZ), new Point3D(MaxX, MaxY, MaxZ));
    }

    // CLI integration may use either six individual invariant numeric arguments or one CSV field.
    internal static NwdSectionBox ParseArguments(string[] args, int offset)
    {
        if (args == null || offset < 0 || args.Length - offset < 6)
            throw new ArgumentException("Section box needs six values: minX minY minZ maxX maxY maxZ.");
        var values = new double[6];
        for (int i = 0; i < 6; ++i) values[i] = Number(args[offset + i]);
        return new NwdSectionBox(values[0], values[1], values[2], values[3], values[4], values[5]);
    }

    internal static NwdSectionBox Parse(string text)
    {
        if (text == null) throw new ArgumentNullException("text");
        var values = text.Split(new char[] { ',', ';', ' ', '\t', '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
        if (values.Length != 6) throw new ArgumentException("Section box needs exactly six invariant numeric values.");
        return ParseArguments(values, 0);
    }

    internal string ToJson(bool enabled)
    {
        return Serializer().Serialize(new Dictionary<string, object> {
            { "Type", "ClipPlaneSet" }, { "Version", 1 }, { "Enabled", enabled },
            { "OrientedBox", new Dictionary<string, object> {
                { "Type", "OrientedBox3D" }, { "Version", 1 },
                { "Box", new double[][] { new double[] { MinX, MinY, MinZ }, new double[] { MaxX, MaxY, MaxZ } } },
                { "Rotation", new double[] { 0, 0, 0 } }
            } }
        });
    }

    internal object Apply(View view, bool fitCamera)
    {
        if (view == null) throw new ArgumentNullException("view");
        // Apply clipping after camera updates: a subsequent CopyViewpointFrom can replace section state.
        if (fitCamera) FitCamera(view);
        string requested = ToJson(true);
        view.SetClippingPlanes(requested);
        string readback = view.GetClippingPlanes();
        var state = ReadState(readback);
        CheckEnabled(state, true);
        object orientedValue;
        if (!state.TryGetValue("OrientedBox", out orientedValue))
            throw new InvalidDataException("Native clipping readback did not retain OrientedBox; section-box verification failed.");
        var oriented = orientedValue as IDictionary<string, object>;
        if (oriented == null) throw new InvalidDataException("Invalid native OrientedBox readback.");
        IList corners = List(oriented, "Box", 2);
        IList min = Sequence(corners[0], 3, "minimum corner");
        IList max = Sequence(corners[1], 3, "maximum corner");
        IList rotation = List(oriented, "Rotation", 3);
        double[] expected = { MinX, MinY, MinZ, MaxX, MaxY, MaxZ };
        double residual = 0;
        for (int i = 0; i < 3; ++i)
        {
            residual = Math.Max(residual, Math.Abs(Convert.ToDouble(min[i], CultureInfo.InvariantCulture) - expected[i]));
            residual = Math.Max(residual, Math.Abs(Convert.ToDouble(max[i], CultureInfo.InvariantCulture) - expected[i + 3]));
            if (Math.Abs(Convert.ToDouble(rotation[i], CultureInfo.InvariantCulture)) > 1e-10)
                throw new InvalidDataException("Native section box is rotated; model-XYZ alignment verification failed.");
        }
        double largest = 1;
        foreach (double value in expected) largest = Math.Max(largest, Math.Abs(value));
        double epsilon = Math.Max(1e-7, largest * 2e-12);
        if (!Finite(residual) || residual > epsilon)
            throw new InvalidDataException("Native section-box bounds do not match requested world XYZ values.");
        view.RequestDelayedRedraw(ViewRedrawRequests.All);
        return new Dictionary<string, object> {
            { "enabled", true }, { "verified_native_readback", true }, { "mode", "model_aligned_xyz_box" },
            { "box_face_count", 6 }, { "world_min", new double[] { MinX, MinY, MinZ } },
            { "world_max", new double[] { MaxX, MaxY, MaxZ } }, { "rotation", new double[] { 0, 0, 0 } },
            { "coordinate_units", "Navisworks document units" }, { "camera_fitted", fitCamera },
            { "readback_max_residual", residual }, { "readback_epsilon", epsilon },
            { "method", "View.SetClippingPlanes(ClipPlaneSet/OrientedBox3D), followed by View.GetClippingPlanes" },
            { "native_readback", state }, { "requested_json", requested },
            { "verification_scope", "SDK section state readback; rendered-image clipping is a separate runtime check." }
        };
    }

    internal void FitCamera(View view)
    {
        if (view == null) throw new ArgumentNullException("view");
        using (var box = ToNativeBounds())
        using (var camera = view.CreateViewpointCopy())
        {
            if (view.Width > 0 && view.Height > 0) camera.AspectRatio = (double)view.Width / view.Height;
            camera.ZoomBox(box);
            view.CopyViewpointFrom(camera, ViewChange.JumpCut);
        }
    }

    internal static object Disable(View view)
    {
        if (view == null) throw new ArgumentNullException("view");
        var state = ReadState(view.GetClippingPlanes());
        state["Enabled"] = false; // Preserve the box and all other native fields.
        view.SetClippingPlanes(Serializer().Serialize(state));
        var readback = ReadState(view.GetClippingPlanes());
        CheckEnabled(readback, false);
        view.RequestDelayedRedraw(ViewRedrawRequests.All);
        return new Dictionary<string, object> {
            { "enabled", false }, { "verified_native_readback", true },
            { "method", "View.SetClippingPlanes with Enabled=false; native configuration retained" },
            { "native_readback", readback }
        };
    }

    internal bool Contains(double x, double y, double z)
    {
        return Finite(x) && Finite(y) && Finite(z) && x >= MinX && x <= MaxX
            && y >= MinY && y <= MaxY && z >= MinZ && z <= MaxZ;
    }

    private static JavaScriptSerializer Serializer()
    {
        return new JavaScriptSerializer { MaxJsonLength = 1024 * 1024, RecursionLimit = 64 };
    }
    private static IDictionary<string, object> ReadState(string json)
    {
        if (String.IsNullOrEmpty(json)) throw new InvalidDataException("Navisworks returned empty clipping-plane state.");
        var result = Serializer().DeserializeObject(json) as IDictionary<string, object>;
        if (result == null) throw new InvalidDataException("Navisworks returned invalid clipping-plane state.");
        return result;
    }
    private static void CheckEnabled(IDictionary<string, object> state, bool expected)
    {
        object value;
        if (!state.TryGetValue("Enabled", out value) || !(value is bool) || (bool)value != expected)
            throw new InvalidDataException("Native clipping Enabled state did not match request.");
    }
    private static IList List(IDictionary<string, object> parent, string key, int length)
    {
        object value;
        if (!parent.TryGetValue(key, out value)) throw new InvalidDataException("Missing native clipping field: " + key);
        return Sequence(value, length, key);
    }
    private static IList Sequence(object value, int length, string name)
    {
        var result = value as IList;
        if (result == null || result.Count != length) throw new InvalidDataException("Invalid native clipping array: " + name);
        return result;
    }
    private static double Number(string text)
    {
        double result;
        if (!Double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out result) || !Finite(result))
            throw new ArgumentException("Invalid invariant section-box coordinate: " + text);
        return result;
    }
    private static bool Finite(double value) { return !Double.IsNaN(value) && !Double.IsInfinity(value); }
}

#if NWD_SECTION_BOX_PROBE
// Optional isolated smoke executable compiled from this same source file.
namespace NwdSectionBoxRuntimeProof
{
    using System.Diagnostics;
    using System.Drawing;
    using System.Drawing.Imaging;
    using System.Reflection;
    using System.Runtime.CompilerServices;
    using System.Security.Cryptography;
    using System.Windows.Forms;
    using Autodesk.Navisworks.Api.Controls;
    using Autodesk.Navisworks.Api.Resolver;

    internal static class Probe
    {
        private const string Install = @"C:\Program Files\Autodesk\Navisworks Manage 2022";
        [STAThread]
        private static int Main(string[] args)
        {
            try
            {
                if (args.Length != 2) throw new ArgumentException("Expected NWD_PATH NEW_OUTPUT_DIRECTORY.");
                string input = Path.GetFullPath(args[0]), output = Path.GetFullPath(args[1]);
                if (!File.Exists(input) || Directory.Exists(output)) throw new ArgumentException("Input must exist and output directory must be new.");
                Directory.CreateDirectory(output);
                Console.WriteLine("pid=" + Process.GetCurrentProcess().Id + " session=" + Process.GetCurrentProcess().SessionId);
                string before = Hash(input);
                Environment.SetEnvironmentVariable("PATH", Install + ";" + Environment.GetEnvironmentVariable("PATH"));
                AppDomain.CurrentDomain.AssemblyResolve += delegate(object sender, ResolveEventArgs e) {
                    return new AssemblyName(e.Name).Name == "Autodesk.Navisworks.Resolver"
                        ? Assembly.LoadFrom(Path.Combine(Install, "Autodesk.Navisworks.Resolver.dll")) : null;
                };
                Bind();
                var evidence = Run(input, output);
                evidence.Add("source_before_sha256", before);
                evidence.Add("source_after_sha256", Hash(input));
                evidence.Add("source_unchanged", before == (string)evidence["source_after_sha256"]);
                string json = new JavaScriptSerializer { MaxJsonLength = 1024 * 1024 }.Serialize(evidence);
                using (var stream = new FileStream(Path.Combine(output, "proof.json"), FileMode.CreateNew))
                using (var writer = new StreamWriter(stream)) writer.Write(json);
                Console.WriteLine(json);
                return (bool)evidence["source_unchanged"] && (long)evidence["outside_pixel_difference"] > 0
                    && (long)evidence["restored_pixel_difference"] == 0 ? 0 : 2;
            }
            catch (Exception error) { Console.Error.WriteLine(error); return 1; }
        }
        [MethodImpl(MethodImplOptions.NoInlining)]
        private static void Bind()
        {
            if (String.IsNullOrEmpty(Resolver.TryBindToRuntime(RuntimeNames.NavisworksManage, false)))
                throw new InvalidOperationException("Could not bind installed Navisworks runtime.");
        }
        [MethodImpl(MethodImplOptions.NoInlining)]
        private static Dictionary<string, object> Run(string input, string output)
        {
            ApplicationControl.ApplicationType = ApplicationType.SingleDocument;
            ApplicationControl.Initialize();
            ApplicationControl.PreferHardwareAcceleration = false;
            try
            {
                using (var documentControl = new DocumentControl())
                using (var form = new Form { ClientSize = new Size(1024, 576), ShowInTaskbar = false })
                using (var control = new ViewControl { Dock = DockStyle.Fill, DocumentControl = documentControl })
                {
                    documentControl.SetAsMainDocument(); form.Controls.Add(control);
                    IntPtr formHandle = form.Handle, viewHandle = control.Handle;
                    control.SetActiveView();
                    Document doc = documentControl.Document;
                    Console.WriteLine("stage=open");
                    if (!doc.TryOpenFile(input)) throw new InvalidOperationException("Could not open requested NWD.");
                    var view = control.View;
                    using (var bounds = doc.GetBoundingBox(true))
                    {
                        if (bounds.IsEmpty) throw new InvalidDataException("No visible model bounds.");
                        var full = new NwdSectionBox(bounds.Min.X, bounds.Min.Y, bounds.Min.Z,
                            bounds.Max.X, bounds.Max.Y, bounds.Max.Z);
                        full.FitCamera(view);
                        NwdSectionBox.Disable(view);
                        System.Windows.Forms.Application.DoEvents();
                        Console.WriteLine("stage=baseline");
                        using (var baseline = Frame(view, output, "baseline.png"))
                        {
                            var half = new NwdSectionBox(full.MinX, full.MinY, full.MinZ,
                                full.MinX + (full.MaxX - full.MinX) / 2, full.MaxY, full.MaxZ);
                            Console.WriteLine("stage=inside_section");
                            object inside = half.Apply(view, false);
                            using (var clipped = Frame(view, output, "section-half.png"))
                            {
                                double shift = Math.Max(100, Math.Max(full.MaxX - full.MinX, Math.Max(full.MaxY - full.MinY, full.MaxZ - full.MinZ))) * 4;
                                var outside = new NwdSectionBox(full.MaxX + shift, full.MaxY + shift, full.MaxZ + shift,
                                    full.MaxX + shift + 10, full.MaxY + shift + 10, full.MaxZ + shift + 10);
                                Console.WriteLine("stage=outside_section");
                                object excluded = outside.Apply(view, false);
                                using (var empty = Frame(view, output, "section-outside.png"))
                                {
                                    Console.WriteLine("stage=disable");
                                    object disabled = NwdSectionBox.Disable(view);
                                    using (var restored = Frame(view, output, "restored.png"))
                                        return new Dictionary<string, object> {
                                            { "input", input }, { "document_units", doc.Units.ToString() },
                                            { "inside", inside }, { "outside", excluded }, { "disabled", disabled },
                                            { "inside_pixel_difference", Difference(baseline, clipped) },
                                            { "outside_pixel_difference", Difference(baseline, empty) },
                                            { "restored_pixel_difference", Difference(baseline, restored) },
                                            { "hidden_form_visible", form.Visible }, { "hardware_active", ApplicationControl.IsHardwareAccelerationActive }
                                        };
                                }
                            }
                        }
                    }
                }
            }
            finally { ApplicationControl.Terminate(); }
        }
        private static Bitmap Frame(Autodesk.Navisworks.Api.View view, string folder, string name)
        {
            System.Windows.Forms.Application.DoEvents();
            Bitmap bitmap = view.GenerateImage(ImageGenerationStyle.Scene, 1024, 576);
            if (bitmap == null) throw new InvalidOperationException("No rendered bitmap.");
            using (var stream = new FileStream(Path.Combine(folder, name), FileMode.CreateNew)) bitmap.Save(stream, ImageFormat.Png);
            return bitmap;
        }
        private static long Difference(Bitmap a, Bitmap b)
        {
            long differences = 0;
            for (int y = 0; y < a.Height; ++y)
                for (int x = 0; x < a.Width; ++x)
                    if (a.GetPixel(x, y).ToArgb() != b.GetPixel(x, y).ToArgb()) ++differences;
            return differences;
        }
        private static string Hash(string path)
        {
            using (var hash = SHA256.Create())
            using (var input = File.OpenRead(path)) return BitConverter.ToString(hash.ComputeHash(input)).Replace("-", "");
        }
    }
}
#endif
