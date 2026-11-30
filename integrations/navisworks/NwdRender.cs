using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Autodesk.Navisworks.Api;
using Autodesk.Navisworks.Api.Controls;
using Autodesk.Navisworks.Api.Resolver;
using NavisView = Autodesk.Navisworks.Api.View;

internal static class NwdRender
{
    private const string RuntimeFolder = @"C:\Program Files\Autodesk\Navisworks Manage 2022";
    private const string ResolverName = "Autodesk.Navisworks.Resolver";
    private const int SupportedApiMajor = 19;
    private static readonly string[] ApiAssemblyNames = {
        "Autodesk.Navisworks.Api.dll",
        "Autodesk.Navisworks.Controls.dll",
        "Autodesk.Navisworks.ComApi.dll",
        "Autodesk.Navisworks.Interop.ComApi.dll",
        ResolverName + ".dll",
    };

    private sealed class RuntimeUnavailableException : Exception
    {
        internal readonly string Status;

        internal RuntimeUnavailableException(string status, string detail) : base(detail)
        {
            Status = status;
        }
    }
    private const int Width = 1280;
    private const int Height = 720;

    private static readonly Dictionary<string, ViewOrientation> Orientations =
        new Dictionary<string, ViewOrientation>(StringComparer.Ordinal)
        {
            {"fit", new ViewOrientation(-1, 1, -0.8, 0, 0, 1)},
            {"top", new ViewOrientation(0, 0, -1, 0, 1, 0)},
            {"bottom", new ViewOrientation(0, 0, 1, 0, -1, 0)},
            {"front", new ViewOrientation(0, 1, 0, 0, 0, 1)},
            {"back", new ViewOrientation(0, -1, 0, 0, 0, 1)},
            {"left", new ViewOrientation(1, 0, 0, 0, 0, 1)},
            {"right", new ViewOrientation(-1, 0, 0, 0, 0, 1)},
            {"front-left-top", new ViewOrientation(1, 1, -1, 0, 0, 1)},
            {"front-right-top", new ViewOrientation(-1, 1, -1, 0, 0, 1)},
            {"back-left-top", new ViewOrientation(1, -1, -1, 0, 0, 1)},
            {"back-right-top", new ViewOrientation(-1, -1, -1, 0, 0, 1)},
            {"front-left-bottom", new ViewOrientation(1, 1, 1, 0, 0, 1)},
            {"front-right-bottom", new ViewOrientation(-1, 1, 1, 0, 0, 1)},
            {"back-left-bottom", new ViewOrientation(1, -1, 1, 0, 0, 1)},
            {"back-right-bottom", new ViewOrientation(-1, -1, 1, 0, 0, 1)},
        };

    [STAThread]
    private static int Main(string[] args)
    {
        try
        {
            string treeOperation = args.Length > 0 ? args[0] : "";
            bool tree = treeOperation == "--tree" || treeOperation == "--search" || treeOperation == "--rooms";
            if (tree && args.Length != (treeOperation == "--tree" ? 5 : treeOperation == "--search" ? 4 : 3))
                throw new ArgumentException("Expected --tree NWD JSON PATH OFFSET, --search NWD JSON QUERY or --rooms NWD JSON.");
            bool namesOnly = args.Length == 3 && args[0] == "--names";
            bool catalog = namesOnly || (args.Length == 3 && args[0] == "--catalog");
            bool metadata = catalog || tree;
            if (!metadata && (args.Length < 5 || args[2] != "hidden-view"
                || (args[3] != "default" && !Orientations.ContainsKey(args[3]))
                || Array.IndexOf(new[] { "all", "control", "power", "both" }, args[4]) < 0))
            {
                throw new ArgumentException("Usage: NwdRender --catalog NWD_PATH JSON_PATH or NwdRender NWD_PATH PNG_PATH hidden-view CAMERA FILTER [X Y]");
            }

            string input = Path.GetFullPath(args[metadata ? 1 : 0]);
            string output = Path.GetFullPath(args[metadata ? 2 : 1]);
            if (!File.Exists(input) || !String.Equals(Path.GetExtension(input), ".nwd", StringComparison.OrdinalIgnoreCase)
                || !String.Equals(Path.GetExtension(output), metadata ? ".json" : ".png", StringComparison.OrdinalIgnoreCase)
                || File.Exists(output))
            {
                throw new ArgumentException("Expected an existing local NWD and a new output path.");
            }

            int x = -1, y = -1;
            int option = 5;
            if (!metadata && args.Length > option && !args[option].StartsWith("--", StringComparison.Ordinal))
            {
                if (args.Length < 7 || !Int32.TryParse(args[5], out x) || !Int32.TryParse(args[6], out y)
                    || x < 0 || y < 0 || x >= Width || y >= Height)
                    throw new ArgumentException("Pick is outside the frame.");
                option += 2;
            }
            double[] section = null;
            int[][] isolate = null;
            for (; !metadata && option < args.Length; option += 2)
            {
                if (option + 1 >= args.Length) throw new ArgumentException("Missing NWD view option value.");
                if (args[option] == "--section" && section == null)
                {
                    section = args[option + 1].Split(',').Select(part => Double.Parse(part, NumberStyles.Float, CultureInfo.InvariantCulture)).ToArray();
                    if (section.Length != 6) throw new ArgumentException("A section box needs six metre coordinates.");
                }
                else if (args[option] == "--isolate" && isolate == null)
                {
                    isolate = args[option + 1].Split(',').Select(ParsePath).ToArray();
                    if (isolate.Length > 64 || isolate.Any(path => path.Length == 0))
                        throw new ArgumentException("Isolate requires between 1 and 64 non-root model paths.");
                }
                else throw new ArgumentException("Unexpected or repeated NWD view option.");
            }
            if (section != null && x >= 0 && args[3] != "top")
                throw new ArgumentException("Section surface picking requires a calibrated TOP view.");

            Console.OutputEncoding = new UTF8Encoding(false);
            string sourceHash = SourceHash(input);
            Console.WriteLine("pid=" + Process.GetCurrentProcess().Id);
            Console.WriteLine("session=" + Process.GetCurrentProcess().SessionId);
            Console.WriteLine("host_mode=" + (tree ? treeOperation : catalog ? "catalog" : args[2]));
            if (!metadata) Console.WriteLine("camera=" + args[3]);
            Console.WriteLine("stage=bind");
            ValidateLocalRuntime();
            Environment.SetEnvironmentVariable("PATH", RuntimeFolder + ";" + Environment.GetEnvironmentVariable("PATH"));
            AppDomain.CurrentDomain.AssemblyResolve += ResolveBootstrap;
            BindInstalledRuntime();
            return Render(input, sourceHash, output, catalog, namesOnly, tree ? args : null,
                metadata ? null : args[3], metadata ? "all" : args[4], x, y, section, isolate);
        }
        catch (Exception exception)
        {
            var runtimeFailure = exception as RuntimeUnavailableException;
            string detail = exception.ToString();
            string status = runtimeFailure != null ? runtimeFailure.Status :
                detail.IndexOf("Navisworks Api not licensed", StringComparison.OrdinalIgnoreCase) >= 0
                    ? "LICENSE_UNAVAILABLE" : "API_UNAVAILABLE";
            Console.Error.WriteLine("NWD_STATUS=" + status);
            Console.Error.WriteLine(detail);
            return 1;
        }
    }

    private static void ValidateLocalRuntime()
    {
        if (!Directory.Exists(RuntimeFolder))
        {
            string autodeskRoot = Path.GetDirectoryName(RuntimeFolder);
            bool anotherRelease = Directory.Exists(autodeskRoot) &&
                Directory.EnumerateDirectories(autodeskRoot, "Navisworks Manage *").Any(path =>
                    File.Exists(Path.Combine(path, ApiAssemblyNames[0])));
            throw new RuntimeUnavailableException(anotherRelease ? "UNSUPPORTED_VERSION" : "NOT_INSTALLED",
                "The supported Navisworks Manage 2022 installation was not found at " + RuntimeFolder);
        }
        foreach (string name in ApiAssemblyNames)
        {
            if (!File.Exists(Path.Combine(RuntimeFolder, name)))
                throw new RuntimeUnavailableException("API_UNAVAILABLE", "Required local Autodesk component is missing: " + name);
        }
        RequireSupportedApiAssembly(Path.Combine(RuntimeFolder, ApiAssemblyNames[0]));
    }

    private static void RequireSupportedApiAssembly(string assemblyPath)
    {
        int major = FileVersionInfo.GetVersionInfo(assemblyPath).FileMajorPart;
        if (major != SupportedApiMajor)
            throw new RuntimeUnavailableException("UNSUPPORTED_VERSION",
                "Expected Navisworks Manage 2022 API major 19, got " + major.ToString(CultureInfo.InvariantCulture));
    }

    private static int[] ParsePath(string value)
    {
        if (value == "-") return new int[0];
        var parts = value.Split('/');
        if (parts.Length > 128) throw new ArgumentException("NWD path depth limit reached.");
        return parts.Select(part => Int32.Parse(part, NumberStyles.None, CultureInfo.InvariantCulture)).ToArray();
    }

    private static Assembly ResolveBootstrap(object sender, ResolveEventArgs eventArgs)
    {
        return new AssemblyName(eventArgs.Name).Name == ResolverName
            ? Assembly.LoadFrom(Path.Combine(RuntimeFolder, ResolverName + ".dll"))
            : null;
    }

    // Bootstrap Autodesk's resolver before JIT loads the Api or Controls assemblies.
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void BindInstalledRuntime()
    {
        string runtime = Resolver.TryBindToRuntime(RuntimeNames.NavisworksManage, false);
        if (runtime == null)
        {
            throw new InvalidOperationException("Autodesk Resolver could not bind to Navisworks Manage.");
        }

        Console.WriteLine("runtime=" + runtime);
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static int Render(string input, string sourceHash, string output, bool catalog, bool namesOnly,
        string[] tree, string camera, string filter, int x, int y, double[] section, int[][] isolate)
    {
        string apiFile = typeof(Document).Assembly.Location;
        RequireSupportedApiAssembly(apiFile);
        if (!String.Equals(Path.GetDirectoryName(apiFile), RuntimeFolder, StringComparison.OrdinalIgnoreCase))
            throw new RuntimeUnavailableException("API_UNAVAILABLE",
                "Autodesk Resolver selected an API outside the supported Manage 2022 installation.");
        using (var visibility = new WindowVisibility())
        {
            Console.WriteLine("stage=initialize");
            ControlApi(ApplicationType.SingleDocument);
            try
            {
                Console.WriteLine("api_file=" + apiFile);
                Console.WriteLine("hardware_available=" + ApplicationControl.IsHardwareAccelerationAvailable);
                using (var documentControl = new DocumentControl())
                {
                    documentControl.SetAsMainDocument();
                    Document document = documentControl.Document;
                    if (tree != null)
                    {
                        Open(document, input, visibility);
                        object details;
                        switch (tree[0])
                        {
                            case "--tree":
                                details = NwdModelTree.ReadChildren(document, ParsePath(tree[3]),
                                    Int32.Parse(tree[4], NumberStyles.None, CultureInfo.InvariantCulture), 160);
                                break;
                            case "--search": details = NwdModelTree.Search(document, tree[3], 120); break;
                            default: details = NwdModelTree.DiscoverRooms(document, 120); break;
                        }
                        CheckSource(input, sourceHash);
                        WriteJson(output, new { input_sha256 = sourceHash, tree = details });
                    }
                    else if (catalog)
                    {
                        Open(document, input, visibility);
                        var details = namesOnly ? SearchLayerNames(document) : NwdTrayData.Inspect(document).ToReport();
                        CheckSource(input, sourceHash);
                        WriteJson(output, new { input_sha256 = sourceHash, catalog = details });
                    }
                    else
                    {
                        using (var host = new Form { ClientSize = new Size(Width, Height), ShowInTaskbar = false })
                        using (var viewport = new ViewControl { Dock = DockStyle.Fill, DocumentControl = documentControl })
                        {
                            host.Controls.Add(viewport);
                            // Create a Win32 render surface without ever showing the form.
                            IntPtr hostHandle = host.Handle;
                            IntPtr viewHandle = viewport.Handle;
                            viewport.SetActiveView();
                            Console.WriteLine("hidden_handles=" + (hostHandle != IntPtr.Zero && viewHandle != IntPtr.Zero));
                            Open(document, input, visibility);
                            var tray = NwdTrayData.Inspect(document);
                            tray.Isolate(document, filter);
                            object isolation = isolate == null ? null : NwdModelTree.Isolate(document, isolate);
                            Console.WriteLine("isolated_path_count=" + (isolate == null ? 0 : isolate.Length));
                            var box = section == null ? null : NwdSectionBox.FromMeters(document, section[0], section[1], section[2], section[3], section[4], section[5]);
                            SaveFrame(document, viewport.View, output, input, sourceHash, camera, filter, x, y, tray, visibility, box, section, isolate, isolation);
                        }
                    }
                }
            }
            finally
            {
                Console.WriteLine("stage=terminate");
                ApplicationControl.Terminate();
                visibility.Observe();
                Console.WriteLine("visible_top_level_seen=" + visibility.VisibleTopLevelSeen);
                Console.WriteLine("show_events_top_level=" + visibility.ShowEvents);
            }
        }

        Console.WriteLine("stage=complete");
        return 0;
    }

    private static void ControlApi(ApplicationType type)
    {
        ApplicationControl.ApplicationType = type;
        ApplicationControl.Initialize();
        System.Windows.Forms.Application.EnableVisualStyles();
    }

    private static void Open(Document document, string input, WindowVisibility visibility)
    {
        var elapsed = Stopwatch.StartNew();
        Console.WriteLine("stage=open");
        if (!document.TryOpenFile(input) || document.Models.Count == 0
            || !String.Equals(Path.GetFullPath(document.FileName), input, StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidDataException("Navisworks did not open the requested model.");
        }

        Console.WriteLine("open_ms=" + elapsed.ElapsedMilliseconds);
        Console.WriteLine("model_count=" + document.Models.Count);
        Console.WriteLine("saved_view_count=" + document.SavedViewpoints.Value.Count);
        visibility.Observe();
    }

    private static void SaveFrame(Document document, NavisView view, string output, string input, string sourceHash,
        string cameraName, string filter, int x, int y, NwdTrayData tray, WindowVisibility visibility,
        NwdSectionBox box, double[] section, int[][] isolate, object isolation)
    {
        Console.WriteLine("stage=render");
        PlanCalibration calibration = null;
        object selection = null;
        object clipping = null;
        double[][][] sectionOutline = null;
        double[] modelBounds;
        using (var documentBounds = document.GetBoundingBox(false))
              modelBounds = BoundsMetres(document, documentBounds);
        using (var bounds = box == null ? document.GetBoundingBox(true) : box.ToNativeBounds())
        {
            if (bounds.IsEmpty)
            {
                throw new InvalidDataException("Navisworks has no visible model bounds.");
            }

            ViewOrientation orientation;
            if (Orientations.TryGetValue(cameraName, out orientation))
            {
                using (var camera = view.CreateViewpointCopy())
                {
                    camera.Projection = ViewpointProjection.Orthographic;
                    camera.AspectRatio = (double)Width / Height;
                    camera.ImageFit = ViewpointImageFit.Vertical;
                    camera.RightOffsetFactor = 0;
                    camera.UpOffsetFactor = 0;
                    if (cameraName == "top")
                    {
                        ConfigureXyCamera(camera, bounds);
                    }
                    else
                    {
                        orientation.Apply(camera);
                        camera.ZoomBox(bounds);
                    }
                    view.CopyViewpointFrom(camera, ViewChange.JumpCut);
                }
            }

            // Set the native clipping box after the camera copy, which may restore clipping from the saved view.
            clipping = box == null ? NwdSectionBox.Disable(view) : box.Apply(view, false);
            Console.WriteLine("section_native_readback=" + (box == null ? "disabled" : "enabled_6_faces"));
            visibility.Observe();
            var elapsed = Stopwatch.StartNew();
            using (var bitmap = view.GenerateImage(ImageGenerationStyle.Scene, Width, Height))
            {
                if (bitmap == null || bitmap.Width != Width || bitmap.Height != Height)
                {
                    throw new InvalidOperationException("Navisworks did not return a 1280×720 bitmap.");
                }
                if (cameraName == "top")
                {
                    calibration = CalibratePlan(document, view, bounds, bitmap, box != null);
                    if (calibration == null && box != null)
                        calibration = CalibrateSectionRaster(document, view, box, out clipping);
                }
                if (box != null)
                {
                    sectionOutline = ProjectSectionOutline(view, box);
                    Console.WriteLine("section_overlay_edges=" + sectionOutline.Length);
                }
                using (var destination = new FileStream(output, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                {
                    bitmap.Save(destination, ImageFormat.Png);
                }
            }
            Console.WriteLine("render_ms=" + elapsed.ElapsedMilliseconds);
            Console.WriteLine("view_size=" + view.Width + "x" + view.Height);

            if (x >= 0)
            {
                if (calibration != null)
                {
                    double worldX = calibration.CameraX + (x + 0.5 - Width * 0.5) * calibration.UnitsPerPixel;
                    double worldY = calibration.CameraY - (y + 0.5 - Height * 0.5) * calibration.UnitsPerPixel;
                    selection = NwdTrayPicker.PickTop(document, tray, filter, worldX, worldY,
                        box == null ? 3 * calibration.UnitsPerPixel : 0, box, isolate);
                }
                else if (box != null)
                    throw new InvalidDataException("Section surface picking refused because TOP calibration could not be verified.");
                else
                {
                    selection = Pick(document, view, x, y, tray);
                }
            }
        }

        CheckSource(input, sourceHash);
        WriteJson(Path.ChangeExtension(output, ".json"), new {
            input_sha256 = sourceHash, width = Width, height = Height, camera = cameraName,
            filter, catalog = tray.ToReport(), plan = calibration, pick = selection,
            section_m = section, section_readback = clipping, section_segments_uv = sectionOutline,
            isolated_path = isolate != null && isolate.Length == 1 ? isolate[0] : null,
            isolated_paths = isolate ?? new int[0][], isolation_readback = isolation, document_bounds_m = modelBounds
        });
        Console.WriteLine("hardware_active=" + ApplicationControl.IsHardwareAccelerationActive);
        Console.WriteLine("private_bytes=" + Process.GetCurrentProcess().PrivateMemorySize64.ToString(CultureInfo.InvariantCulture));
        visibility.Observe();
    }

    private static double[][][] ProjectSectionOutline(NavisView view, NwdSectionBox box)
    {
        var corners = new double[8][];
        using (var camera = view.CreateViewpointCopy())
        using (var rotation = camera.Rotation)
        {
            if (camera.Projection != ViewpointProjection.Orthographic || !Finite(camera.HeightField) || camera.HeightField <= 0)
                return new double[0][][];
            var position = camera.Position;
            double a = rotation.A, b = rotation.B, c = rotation.C, d = rotation.D;
            // Columns of the camera-to-world quaternion matrix are the screen right and up axes.
            var right = new Vector3D(1 - 2 * (b * b + c * c), 2 * (a * b + c * d), 2 * (a * c - b * d));
            var up = new Vector3D(2 * (a * b - c * d), 1 - 2 * (a * a + c * c), 2 * (b * c + a * d));
            for (int corner = 0; corner < 8; corner++)
            {
                var world = new Point3D((corner & 1) == 0 ? box.MinX : box.MaxX,
                    (corner & 2) == 0 ? box.MinY : box.MaxY, (corner & 4) == 0 ? box.MinZ : box.MaxZ);
                var pixel = view.ProjectPoint(world, false, false);
                if (pixel != null && Finite(pixel.Depth))
                {
                    corners[corner] = new[] { (double)pixel.X / Width, (double)pixel.Y / Height };
                    continue;
                }
                var delta = world - position;
                corners[corner] = new[] {
                    0.5 + right.Dot(delta) / (camera.HeightField * camera.AspectRatio),
                    0.5 - up.Dot(delta) / camera.HeightField
                };
            }
        }
        var edges = new List<double[][]>(12);
        for (int corner = 0; corner < 8; corner++)
        {
            foreach (int bit in new[] { 1, 2, 4 })
            {
                int neighbor = corner | bit;
                if (neighbor != corner && corners[corner] != null && corners[neighbor] != null)
                    edges.Add(new[] { corners[corner], corners[neighbor] });
            }
        }
        return edges.ToArray();
    }

    private static double[] BoundsMetres(Document document, BoundingBox3D bounds)
    {
        if (bounds.IsEmpty) return null;
        double scale = UnitConversion.ScaleFactor(document.Units, Units.Meters);
        return new[] { bounds.Min.X, bounds.Min.Y, bounds.Min.Z, bounds.Max.X, bounds.Max.Y, bounds.Max.Z }
            .Select(value => value * scale).ToArray();
    }

    private static void ConfigureXyCamera(Viewpoint camera, BoundingBox3D bounds)
    {
        double spanX = bounds.Max.X - bounds.Min.X;
        double spanY = bounds.Max.Y - bounds.Min.Y;
        double spanZ = bounds.Max.Z - bounds.Min.Z;
        double heightField = Math.Max(Math.Max(spanX / camera.AspectRatio, spanY) * 1.18, 1e-6);
        var center = bounds.Center;
        double cameraZ = bounds.Max.Z + Math.Max(heightField, spanZ);
        camera.Rotation = Rotation3D.Identity;
        camera.Position = new Point3D(center.X, center.Y, cameraZ);
        camera.FocalDistance = cameraZ - center.Z;
        camera.ImageFit = ViewpointImageFit.Vertical;
        camera.HeightField = heightField;
    }

    private static double[] ReadTopCameraSignature(NavisView view)
    {
        using (var camera = view.CreateViewpointCopy())
        using (var rotation = camera.Rotation)
        {
            if (camera.Projection != ViewpointProjection.Orthographic
                || camera.ImageFit != ViewpointImageFit.Vertical)
                return null;
            var position = camera.Position;
            return new[] { position.X, position.Y, position.Z, camera.HeightField, camera.AspectRatio,
                camera.FocalDistance, camera.RightOffsetFactor, camera.UpOffsetFactor,
                rotation.A, rotation.B, rotation.C, rotation.D };
        }
    }

    private static PlanCalibration CalibrateSectionRaster(Document document, NavisView view,
        NwdSectionBox box, out object restoredSection)
    {
        // Some hidden native views cannot ProjectPoint even though GenerateImage works.
        // A second frame verifies the unchanged TOP camera against the full uncut outline.
        // A clipped silhouette cannot verify this transform against model bounds.
        double[] originalCamera = ReadTopCameraSignature(view);
        PlanCalibration calibrated = null;
        try
        {
            NwdSectionBox.Disable(view);
            using (var bounds = document.GetBoundingBox(true))
            {
                if (originalCamera != null && !bounds.IsEmpty)
                {
                    using (var witness = view.GenerateImage(ImageGenerationStyle.Scene, Width, Height))
                    {
                        if (witness != null && witness.Width == Width && witness.Height == Height
                            && originalCamera.SequenceEqual(ReadTopCameraSignature(view) ?? new double[0]))
                            calibrated = CalibratePlan(document, view, bounds, witness, false, true);
                    }
                }
            }
        }
        finally
        {
            restoredSection = box.Apply(view, false);
        }
        if (calibrated == null || !originalCamera.SequenceEqual(ReadTopCameraSignature(view) ?? new double[0]))
            return null;
        return calibrated;
    }

    private static PlanCalibration CalibratePlan(Document document, NavisView view, BoundingBox3D bounds,
        Bitmap bitmap, bool clipped, bool sectionWitness = false)
    {
        double unitToMetres = UnitConversion.ScaleFactor(document.Units, Units.Meters);
        using (var camera = view.CreateViewpointCopy())
        {
            using (var rotation = camera.Rotation)
            {
                if (camera.Projection != ViewpointProjection.Orthographic || view.Width != Width || view.Height != Height
                    || camera.ImageFit != ViewpointImageFit.Vertical
                    || Math.Abs(camera.AspectRatio - (double)Width / Height) > 1e-8
                    || Math.Abs(camera.RightOffsetFactor) + Math.Abs(camera.UpOffsetFactor) > 1e-8
                    || !Finite(unitToMetres) || unitToMetres <= 0 || !Finite(camera.HeightField) || camera.HeightField <= 0
                    || Math.Abs(rotation.A) + Math.Abs(rotation.B) + Math.Abs(rotation.C) > 1e-8
                    || Math.Abs(Math.Abs(rotation.D) - 1) > 1e-8)
                {
                    Console.WriteLine("plan_calibration=invalid_camera");
                    return null;
                }
            }

            var position = camera.Position;
            double pxPerUnit = Height / camera.HeightField;
            double[] expected = {
                Width * 0.5 + (bounds.Min.X - position.X) * pxPerUnit,
                Height * 0.5 - (bounds.Max.Y - position.Y) * pxPerUnit,
                Width * 0.5 + (bounds.Max.X - position.X) * pxPerUnit,
                Height * 0.5 - (bounds.Min.Y - position.Y) * pxPerUnit
            };
            double step = 0.15 * camera.HeightField;
            var errors = new List<double>();
            if (!sectionWitness)
            {
                foreach (var offset in new[] { new[] { 0.0, 0.0 }, new[] { step, 0.0 }, new[] { 0.0, step }, new[] { -step, -step } })
                {
                    var actual = view.ProjectPoint(new Point3D(position.X + offset[0], position.Y + offset[1], bounds.Center.Z), false, false);
                    if (actual == null) break;
                    errors.Add(Math.Max(Math.Abs(actual.X - (Width * 0.5 + offset[0] * pxPerUnit)),
                        Math.Abs(actual.Y - (Height * 0.5 - offset[1] * pxPerUnit))));
                }
            }
            int[] pixelBounds = null;
            double error = errors.Count == 4 ? errors.Max() : Double.PositiveInfinity;
            string method = "orthographic_XY_verified_against_Navisworks_ProjectPoint";
            if ((!Finite(error) || error > 2.0) && !clipped)
            {
                if (sectionWitness && (expected[0] < 2 || expected[1] < 2
                    || expected[2] >= Width - 2 || expected[3] >= Height - 2))
                {
                    Console.WriteLine("plan_calibration=section_witness_out_of_frame");
                    return null;
                }
                pixelBounds = ObserveRenderedBounds(bitmap);
                if (pixelBounds == null) return null;
                error = pixelBounds.Zip(expected, (actual, target) => Math.Abs(actual - target)).Max();
                method = sectionWitness
                    ? "orthographic_XY_camera_verified_against_unclipped_witness_extent"
                    : "orthographic_XY_camera_verified_against_rendered_extent";
            }
            Console.WriteLine("plan_calibration=" + method + " error_px=" + error.ToString(CultureInfo.InvariantCulture));
            if (!Finite(error) || error > (clipped || sectionWitness ? 2.0 : 6.0)) return null;
            return new PlanCalibration {
                origin_m = new[] { position.X * unitToMetres, position.Y * unitToMetres },
                origin_px = new[] { Width * 0.5, Height * 0.5 },
                x_px = new[] { 36.0, 0.0 }, y_px = new[] { 0.0, -36.0 },
                step_m = 36.0 / pxPerUnit * unitToMetres, projection_error_px = error,
                projected_bounds_px = expected, raster_bounds_px = pixelBounds, method = method,
                CameraX = position.X, CameraY = position.Y, UnitsPerPixel = 1.0 / pxPerUnit
            };
        }
    }

    private sealed class PlanCalibration
    {
        public double[] origin_m { get; set; }
        public double[] origin_px { get; set; }
        public double[] x_px { get; set; }
        public double[] y_px { get; set; }
        public double step_m { get; set; }
        public double projection_error_px { get; set; }
        public double[] projected_bounds_px { get; set; }
        public int[] raster_bounds_px { get; set; }
        public string method { get; set; }
        internal double CameraX;
        internal double CameraY;
        internal double UnitsPerPixel;
    }

    private static int[] ObserveRenderedBounds(Bitmap frame)
    {
        int minX = Width, minY = Height, maxX = -1, maxY = -1, count = 0;
        for (int y = 0; y < Height; y++)
        {
            var background = frame.GetPixel(0, y);
            for (int x = 1; x < Width - 1; x++)
            {
                var pixel = frame.GetPixel(x, y);
                if (Math.Abs(pixel.R - background.R) + Math.Abs(pixel.G - background.G)
                    + Math.Abs(pixel.B - background.B) <= 36) continue;
                minX = Math.Min(minX, x); minY = Math.Min(minY, y);
                maxX = Math.Max(maxX, x); maxY = Math.Max(maxY, y);
                count++;
            }
        }
        return count < 100 ? null : new[] { minX, minY, maxX, maxY };
    }

    private static object Pick(Document document, NavisView view, int x, int y, NwdTrayData tray)
    {
        if (view.Width != Width || view.Height != Height)
        {
            throw new InvalidOperationException("The model view does not match the captured frame dimensions.");
        }

        var result = view.PickItemFromPoint(x, y, 3, false);
        if (result == null || result.ModelItem == null)
        {
            return null;
        }

        var item = result.ModelItem;
        for (var ancestor = item; ancestor != null; ancestor = ancestor.Parent)
        {
            if (ancestor.IsHidden) return null;
        }
        var point = result.Point;
        double unitToMetres = UnitConversion.ScaleFactor(document.Units, Units.Meters);
        return new {
            layer = tray.LayerFor(item), display_name = item.DisplayName,
            class_name = item.ClassName, instance_guid = item.InstanceGuid.ToString(),
            index_path = document.Models.CreateIndexPath(item).ToArray(),
            point_m = new[] { point.X * unitToMetres, point.Y * unitToMetres, point.Z * unitToMetres }
        };
    }

    private static bool Finite(double value)
    {
        return !Double.IsNaN(value) && !Double.IsInfinity(value);
    }

    private static object SearchLayerNames(Document document)
    {
        var reports = new List<object>();
        foreach (string name in new[] { "Cable Tray Control", "Cable Tray Power" })
        {
            using (var search = new Search())
            {
                search.Selection.SelectAll();
                search.SearchConditions.Add(SearchCondition
                    .HasPropertyByName(PropertyCategoryNames.Item, DataPropertyNames.ItemName)
                    .EqualValue(VariantData.FromDisplayString(name)));
                var elapsed = Stopwatch.StartNew();
                using (var items = search.FindAll(document, false))
                {
                    Console.WriteLine("native_search_ms=" + elapsed.ElapsedMilliseconds + " result_count=" + items.Count);
                    reports.Add(new {
                        name, count = items.Count,
                        items = items.Take(20).Select(item => new {
                            name = item.DisplayName, item.IsLayer, item.ClassName,
                            index_path = document.Models.CreateIndexPath(item).ToArray()
                        }).ToArray()
                    });
                }
            }
        }
        return reports;
    }

    private static string SourceHash(string input)
    {
        using (var file = new FileStream(input, FileMode.Open, FileAccess.Read, FileShare.Read))
        using (var algorithm = SHA256.Create())
        {
            return BitConverter.ToString(algorithm.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
        }
    }

    private static void CheckSource(string input, string sourceHash)
    {
        if (SourceHash(input) != sourceHash) throw new IOException("The NWD changed during the operation.");
    }

    private static void WriteJson(string path, object value)
    {
        var serializer = new JavaScriptSerializer { MaxJsonLength = 8 * 1024 * 1024 };
        using (var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        using (var writer = new StreamWriter(file, new UTF8Encoding(false)))
        {
            writer.Write(serializer.Serialize(value));
        }
    }

    private sealed class ViewOrientation
    {
        private readonly double dx, dy, dz, ux, uy, uz;
        internal ViewOrientation(double dx, double dy, double dz, double ux, double uy, double uz)
        {
            this.dx = dx; this.dy = dy; this.dz = dz;
            this.ux = ux; this.uy = uy; this.uz = uz;
        }
        internal void Apply(Viewpoint camera)
        {
            camera.AlignDirection(new Vector3D(dx, dy, dz));
            camera.AlignUp(new Vector3D(ux, uy, uz));
        }
    }

    private sealed class WindowVisibility : IDisposable
    {
        private readonly uint pid = (uint)Process.GetCurrentProcess().Id;
        private readonly WinEventCallback callback;
        private readonly IntPtr hook;
        public bool VisibleTopLevelSeen { get; private set; }
        public int ShowEvents { get; private set; }

        public WindowVisibility()
        {
            callback = ObserveShow;
            hook = SetWinEventHook(0x8002, 0x8002, IntPtr.Zero, callback, pid, 0, 0);
            if (hook == IntPtr.Zero)
            {
                throw new InvalidOperationException("Could not install the renderer's window visibility observer.");
            }
        }

        public void Observe()
        {
            System.Windows.Forms.Application.DoEvents();
            EnumWindows(delegate(IntPtr window, IntPtr context)
            {
                uint owner;
                GetWindowThreadProcessId(window, out owner);
                VisibleTopLevelSeen |= owner == pid && IsWindowVisible(window);
                return true;
            }, IntPtr.Zero);
        }

        private void ObserveShow(IntPtr sender, uint eventType, IntPtr window, int objectId, int childId,
            uint thread, uint eventTime)
        {
            if (window != IntPtr.Zero && objectId == 0 && childId == 0 && GetAncestor(window, 2) == window)
            {
                ShowEvents++;
            }
        }

        public void Dispose()
        {
            UnhookWinEvent(hook);
            GC.KeepAlive(callback);
        }

        private delegate bool EnumWindowsCallback(IntPtr window, IntPtr context);
        private delegate void WinEventCallback(IntPtr sender, uint eventType, IntPtr window, int objectId,
            int childId, uint thread, uint eventTime);

        [DllImport("user32.dll")]
        private static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr module, WinEventCallback callback,
            uint process, uint thread, uint flags);
        [DllImport("user32.dll")]
        private static extern bool UnhookWinEvent(IntPtr hook);
        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr context);
        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
        [DllImport("user32.dll")]
        private static extern IntPtr GetAncestor(IntPtr window, uint flags);
        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr window);
    }
}
