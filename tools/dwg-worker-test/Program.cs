using System.Text;
using ACadSharp;
using ACadSharp.Entities;
using ACadSharp.IO;
using ACadSharp.Objects;
using ACadSharp.Tables;
using ACadSharp.Types.Units;
using CSMath;

if (args.Length is < 1 or > 2 || !Path.IsPathFullyQualified(args[0]) || !Directory.Exists(args[0]) ||
    (args.Length == 2 && args[1] is not ("viewport-dwg" or "viewport-dxf")))
{
    Console.Error.WriteLine("Pass an existing absolute output directory and optionally viewport-dwg or viewport-dxf.");
    return 2;
}

Encoding.RegisterProvider(CodePagesEncodingProvider.Instance);
var document = new CadDocument(ACadVersion.AC1032);
document.Header.InsUnits = UnitsType.Millimeters;
document.Entities.Add(new Line(new XYZ(12, 34, 0), new XYZ(130, 150, 0)));
document.Entities.Add(new Circle(new XYZ(245, 85, 0), 17));
document.Entities.Add(new Arc(new XYZ(311, 120, 0), 23, Math.PI / 6, Math.PI * 5 / 6));
var polyline = new LwPolyline(new IVector[] { new XY(400, 100), new XY(450, 100), new XY(420, 130) });
polyline.IsClosed = true;
polyline.Vertices[1].Bulge = 0.25;
document.Entities.Add(polyline);
document.Entities.Add(new TextEntity("CAD MIT FIXTURE") { InsertPoint = new XYZ(75, 230, 0), Height = 8 });

var block = new BlockRecord("AICAD_FASTENER");
block.BlockEntity.BasePoint = new XYZ(3, 7, 0);
block.Entities.Add(new Circle(new XYZ(8, 9, 0), 2));
block.Entities.Add(new AttributeDefinition
{
    Tag = "PART_NO", Value = "DEFAULT", Height = 3, InsertPoint = new XYZ(8, 12, 0),
});
var insert = new Insert(block)
{
    InsertPoint = new XYZ(500, 600, 0),
    XScale = 2,
    YScale = 3,
    Rotation = Math.PI / 4,
};
insert.Attributes.Single().Value = "FASTENER-017";
document.BlockRecords.Add(block);
document.Entities.Add(insert);

var dimension = new DimensionAligned(new XYZ(30, 70, 0), new XYZ(130, 70, 0))
{
    DefinitionPoint = new XYZ(80, 95, 0),
    Text = "M<>mm",
};
document.Entities.Add(dimension);
dimension.UpdateBlock();

var hatch = new Hatch { IsSolid = true };
hatch.Paths.Add(new Hatch.BoundaryPath(new Hatch.BoundaryPath.Edge[]
{
    new Hatch.BoundaryPath.Line { Start = new XY(650, 700), End = new XY(670, 700) },
    new Hatch.BoundaryPath.Line { Start = new XY(670, 700), End = new XY(670, 720) },
    new Hatch.BoundaryPath.Line { Start = new XY(670, 720), End = new XY(650, 720) },
    new Hatch.BoundaryPath.Line { Start = new XY(650, 720), End = new XY(650, 700) },
}));
document.Entities.Add(hatch);
var layout = new Layout("Fixture Sheet");
document.Layouts.Add(layout);
layout.AssociatedBlock.Entities.Add(new Line(new XYZ(21, 26, 0), new XYZ(93, 106, 0)));

string fileName = "synthetic-mit-export.dwg";
bool writeDxf = args.Length == 2 && args[1] == "viewport-dxf";
if (args.Length == 2)
{
    AddViewportFixtures(document, layout);
    fileName = writeDxf ? "synthetic-viewport.dxf" : "synthetic-viewport.dwg";
}
string path = Path.Combine(args[0], fileName);
using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
NotificationEventHandler notify = (_, notice) => Console.Error.WriteLine($"{notice.NotificationType}: {notice.Message}");
if (writeDxf)
    DxfWriter.Write(output, document, false, new DxfWriterConfiguration(), notify);
else
    DwgWriter.Write(output, document, new DwgWriterConfiguration(), notify);
Console.WriteLine(path);
return 0;

static void AddViewportFixtures(CadDocument document, Layout layout)
{
    layout.PaperUnits = PlotPaperUnits.Millimeters;
    layout.PaperWidth = 210;
    layout.PaperHeight = 297;
    layout.PlotType = PlotType.LayoutInformation;
    layout.PaperViewport.Center = new XYZ(105, 148.5, 0);
    layout.PaperViewport.Width = 210;
    layout.PaperViewport.Height = 297;

    var frozenLayer = new Layer("VP_FROZEN");
    document.Layers.Add(frozenLayer);
    document.Entities.Add(new Line(new XYZ(1000, 2000, 0), new XYZ(1500, 2300, 0)));
    document.Entities.Add(new Line(new XYZ(1000, 2000, 0), new XYZ(1300, 2500, 0)) { Layer = frozenLayer });

    var rectangular = new Viewport
    {
        Center = new XYZ(100, 120, 0), Width = 80, Height = 60,
        ViewCenter = new XY(75, -25), ViewTarget = new XYZ(1000, 2000, 0), ViewDirection = XYZ.AxisZ,
        ViewHeight = 6000, TwistAngle = Math.PI / 6, ActiveStatus = 2,
        Status = ViewportStatusFlags.ViewportZoomLocking,
    };
    rectangular.FrozenLayers.Add(frozenLayer);
    layout.AssociatedBlock.Entities.Add(rectangular);

    var boundary = new LwPolyline(new IVector[] { new XY(120, 190), new XY(170, 190), new XY(155, 220) }) { IsClosed = true };
    layout.AssociatedBlock.Entities.Add(boundary);
    layout.AssociatedBlock.Entities.Add(new Viewport
    {
        Center = new XYZ(145, 205, 0), Width = 50, Height = 30,
        ViewCenter = new XY(-7, 15), ViewTarget = new XYZ(400, 800, 2), ViewDirection = new XYZ(0, 1, 1),
        ViewHeight = 2700, TwistAngle = -Math.PI / 12, ActiveStatus = 0,
        FrontClipPlane = 12, BackClipPlane = -17, Boundary = boundary,
        Status = ViewportStatusFlags.PerspectiveMode | ViewportStatusFlags.FrontClipping | ViewportStatusFlags.BackClipping |
            ViewportStatusFlags.NonRectangularClipping | ViewportStatusFlags.ViewportOff,
    });
}
