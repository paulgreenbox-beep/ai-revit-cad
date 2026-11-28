using System.Text.Json;
using ACadSharp;
using ACadSharp.Blocks;
using ACadSharp.Entities;
using ACadSharp.Objects;
using CSMath;

internal sealed partial class CadProjection(LossReport losses)
{
    private int objectCount;
    private string? inputFormat;

    public void Write(Utf8JsonWriter writer, CadDocument document, string format, string sourceSha256, int sourceBytes)
    {
        inputFormat = format;
        writer.WriteStartObject();
        writer.WriteNumber("protocol", Program.Protocol);
        writer.WriteString("backend", "acadsharp");
        writer.WriteString("backendVersion", Program.BackendVersion);
        writer.WriteString("sourceSha256", sourceSha256);
        writer.WriteNumber("sourceBytes", sourceBytes);
        writer.WriteString("format", format);
        writer.WriteString("version", document.Header.Version.ToString());
        writer.WriteNumber("units", (int)document.Header.InsUnits);

        writer.WriteStartArray("layers");
        foreach (var layer in document.Layers)
        {
            CountObject();
            WriteValue(writer, new
            {
                handle = Program.Handle(layer.Handle),
                name = Text(layer.Name),
                isOn = layer.IsOn,
                flags = (int)layer.Flags,
                lineType = Text(layer.LineType?.Name),
                lineWeight = (int)layer.LineWeight,
                plot = layer.PlotFlag,
                color = ColorValue(layer.Color),
            });
            FlushPeriodically(writer);
        }
        writer.WriteEndArray();

        var layoutByBlock = new Dictionary<ulong, Layout>();
        if (document.Layouts is not null)
        {
            foreach (var layout in document.Layouts)
            {
                CountObject();
                if (layout.AssociatedBlock is null || !layoutByBlock.TryAdd(layout.AssociatedBlock.Handle, layout))
                    losses.Add("layout_block_unresolved", "The layout has no unique associated block.", Program.Handle(layout.Handle));
            }
        }

        writer.WriteStartArray("spaces");
        foreach (var block in document.BlockRecords)
        {
            CountObject();
            string handle = Program.Handle(block.Handle);
            layoutByBlock.Remove(block.Handle, out var layout);
            layout ??= block.Layout;
            bool isModel = block.Name.Equals(ACadSharp.Tables.BlockRecord.ModelSpaceName, StringComparison.OrdinalIgnoreCase);
            bool isLayout = !isModel && (layout is not null || block.Name.StartsWith("*Paper_Space", StringComparison.OrdinalIgnoreCase));
            var flags = block.BlockEntity?.Flags ?? BlockTypeFlags.None;
            bool isExternal = (flags & (BlockTypeFlags.XRef | BlockTypeFlags.XRefOverlay | BlockTypeFlags.XRefDependent)) != 0;
            writer.WriteStartObject();
            writer.WriteString("handle", handle);
            writer.WriteString("name", Text(layout?.Name ?? block.Name));
            writer.WriteString("kind", isModel ? "model" : isLayout ? "layout" : "block");
            writer.WritePropertyName("basePoint");
            WriteValue(writer, Point(block.BlockEntity?.BasePoint ?? XYZ.Zero));
            writer.WriteNumber("blockUnits", (int)block.Units);
            writer.WriteNumber("flags", (int)flags);
            writer.WriteBoolean("externalReference", isExternal);
            writer.WriteBoolean("isAnonymous", block.IsAnonymous);
            writer.WriteBoolean("dynamic", block.IsDynamic);
            WriteDynamicBlockMetadata(writer, block);
            if (layout is not null)
            {
                writer.WriteString("layoutHandle", Program.Handle(layout.Handle));
                writer.WriteNumber("tabOrder", layout.TabOrder);
                if (layout.PaperViewport is { } paperViewport)
                    writer.WriteString("paperViewportHandle", Program.Handle(paperViewport.Handle));
                if (layout.LastActiveViewport is { } lastActiveViewport)
                    writer.WriteString("lastActiveViewportHandle", Program.Handle(lastActiveViewport.Handle));
                writer.WritePropertyName("plot");
                WriteValue(writer, new
                {
                    paperUnits = (int)layout.PaperUnits,
                    paperWidth = Number(layout.PaperWidth),
                    paperHeight = Number(layout.PaperHeight),
                    paperRotation = (int)layout.PaperRotation,
                    paperSize = Text(layout.PaperSize),
                    plotOrigin = new[] { Number(layout.PlotOriginX), Number(layout.PlotOriginY) },
                    scaleNumerator = Number(layout.NumeratorScale),
                    scaleDenominator = Number(layout.DenominatorScale),
                });
            }
            if (isExternal)
                losses.Add("external_reference_not_loaded", "External references are reported without opening linked files.", handle);
            if (block.IsDynamic)
                losses.Add("dynamic_block_metadata_only", "Block contents are present, but its dynamic actions are not projected.", handle);

            writer.WriteStartArray("entities");
            var entities = block.SortEntitiesTable is null ? block.Entities : block.GetSortedEntities();
            foreach (var entity in entities)
            {
                WriteValue(writer, ProjectEntity(entity));
                FlushPeriodically(writer);
            }
            writer.WriteEndArray();
            writer.WriteEndObject();
            FlushPeriodically(writer);
        }
        writer.WriteEndArray();
        foreach (var unbound in layoutByBlock.Values)
            losses.Add("layout_block_missing", "The layout's associated block is absent from the block table.", Program.Handle(unbound.Handle));

        writer.WritePropertyName("losses");
        WriteValue(writer, losses.Entries);
        writer.WriteNumber("lossCount", losses.Count);
        writer.WriteEndObject();
    }

    private EntityProjection ProjectEntity(Entity entity)
    {
        CountObject();
        string handle = Program.Handle(entity.Handle);
        string kind = Text(entity.ObjectName)?.ToUpperInvariant() ?? "UNKNOWN";
        if (entity.Handle == 0)
            losses.Add("source_handle_missing", $"No original handle is available for {kind}.", handle);
        object? geometry;
        try
        {
            geometry = kind is "ACAD_TABLE" or "TABLE" || entity is TableEntity
                ? TableGeometry(entity, handle)
                : Geometry(entity, handle);
        }
        catch (Exception error) when (error is InvalidDataException or ArithmeticException or ArgumentException or InvalidOperationException or NotSupportedException)
        {
            if (kind is "ACAD_TABLE" or "TABLE" || entity is TableEntity)
                losses.Add(UnsupportedTableContent, $"Table geometry could not be projected: {error.Message}", handle);
            losses.Add("entity_projection_failed", $"{kind}: {error.Message}", handle);
            geometry = null;
        }
        if (geometry is null)
            losses.Add("entity_geometry_unavailable", $"No geometry projected for {kind}.", handle);
        return new EntityProjection(handle, kind, Text(entity.Layer?.Name) ?? "0", geometry,
            entity.IsInvisible, Text(entity.LineType?.Name), (int)entity.LineWeight, ColorValue(entity.Color));
    }

    private object? Geometry(Entity entity, string handle) => entity switch
    {
        Arc arc => new
        {
            center = Point(arc.Center), normal = Point(arc.Normal),
            radius = Number(arc.Radius), thickness = Number(arc.Thickness),
            startAngle = Number(arc.StartAngle), endAngle = Number(arc.EndAngle),
        },
        Circle circle => new
        {
            center = Point(circle.Center), normal = Point(circle.Normal),
            radius = Number(circle.Radius), thickness = Number(circle.Thickness),
        },
        Line line => new
        {
            start = Point(line.StartPoint), end = Point(line.EndPoint), normal = Point(line.Normal),
            thickness = Number(line.Thickness),
        },
        LwPolyline polyline => Polyline(polyline.Vertices,
            vertex => Point(vertex.Location, polyline.Elevation), vertex => vertex.Bulge,
            vertex => (vertex.StartWidth, vertex.EndWidth),
            polyline.IsClosed, false, polyline.Normal, polyline.Elevation, polyline.Thickness,
            polyline.ConstantWidth, (int)polyline.Flags),
        Polyline2D polyline => Polyline(polyline.Vertices,
            vertex => Point(vertex.Location.X, vertex.Location.Y, polyline.Elevation), vertex => vertex.Bulge,
            vertex => (vertex.StartWidth, vertex.EndWidth),
            polyline.IsClosed, false, polyline.Normal, polyline.Elevation, polyline.Thickness,
            null, (int)polyline.Flags),
        Polyline3D polyline => Polyline(polyline.Vertices,
            vertex => Point(vertex.Location), vertex => vertex.Bulge, vertex => (vertex.StartWidth, vertex.EndWidth),
            polyline.IsClosed, true, polyline.Normal, polyline.Elevation, polyline.Thickness,
            null, (int)polyline.Flags),
        Insert insert => InsertGeometry(insert, handle),
        AttributeDefinition attribute => AttributeGeometry(attribute, Text(attribute.Prompt)),
        AttributeEntity attribute => AttributeGeometry(attribute, null),
        TextEntity text => TextGeometry(text),
        MText text => MTextGeometry(text),
        Leader leader => LeaderGeometry(leader, handle),
        MultiLeader leader => MultiLeaderGeometry(leader, handle),
        Dimension dimension => DimensionGeometry(dimension, handle),
        Hatch hatch => HatchGeometry(hatch, handle),
        Spline spline => SplineGeometry(spline),
        Ole2Frame frame => OleBitmapGeometry(frame, handle),
        Wipeout wipeout => WipeoutGeometry(wipeout),
        RasterImage image => RasterImageGeometry(image),
        Viewport viewport => ViewportGeometry(viewport),
        Mesh mesh => MeshGeometry(mesh),
        Ellipse ellipse => new
        {
            center = Point(ellipse.Center), majorAxisEndPoint = Point(ellipse.MajorAxisEndPoint),
            normal = Point(ellipse.Normal), radiusRatio = Number(ellipse.RadiusRatio),
            startAngle = Number(ellipse.StartParameter), endAngle = Number(ellipse.EndParameter),
        },
        ACadSharp.Entities.Point point => new { position = Point(point.Location), normal = Point(point.Normal) },
        Solid solid => new
        {
            vertices = new[] { Point(solid.FirstCorner), Point(solid.SecondCorner), Point(solid.ThirdCorner), Point(solid.FourthCorner) },
            normal = Point(solid.Normal), thickness = Number(solid.Thickness),
        },
        _ => null,
    };

    private static object WipeoutGeometry(Wipeout wipeout)
    {
        if (!wipeout.ShowImage)
            return new { enabled = false, boundary = Array.Empty<double[]>() };

        var size = wipeout.Size;
        if (Number(size.X) <= 0 || Number(size.Y) <= 0)
            throw new InvalidDataException("The WIPEOUT virtual image size must be positive.");

        bool clipped = wipeout.ClippingState || wipeout.Flags.HasFlag(ImageDisplayFlags.UseClippingBoundary);
        if (clipped && wipeout.ClipMode != ClipMode.Outside)
            throw new NotSupportedException("An inverted WIPEOUT clipping boundary is not supported.");

        var vertices = wipeout.ClipBoundaryVertices;
        if (vertices.Count > 129)
            throw new InvalidDataException("The WIPEOUT clipping boundary has too many vertices.");

        if (!clipped || vertices.Count == 0)
            vertices = [new XY(-0.5, -0.5), new XY(size.X - 0.5, size.Y - 0.5)];
        if (vertices.Count == 2)
        {
            var a = vertices[0];
            var b = vertices[1];
            vertices = [a, new XY(b.X, a.Y), b, new XY(a.X, b.Y)];
        }

        int count = vertices.Count;
        if (count > 2 && vertices[0].Equals(vertices[^1]))
            count--;
        if (count < 3 || count > 128)
            throw new InvalidDataException("The WIPEOUT needs three to 128 boundary vertices.");

        var origin = wipeout.InsertPoint;
        var u = wipeout.UVector;
        var v = wipeout.VVector;
        var boundary = new double[count][];
        for (int i = 0; i < count; i++)
        {
            var pixel = vertices[i];
            // Clip points use pixel centers with the vertical axis down from the top.
            double x = pixel.X + 0.5;
            double y = size.Y - pixel.Y - 0.5;
            boundary[i] = Point(origin.X + u.X * x + v.X * y,
                                origin.Y + u.Y * x + v.Y * y,
                                origin.Z + u.Z * x + v.Z * y);
        }
        return new { enabled = true, boundary };
    }

    private static object RasterImageGeometry(RasterImage image)
    {
        const int maxImageDimension = 8192;
        const long maxImagePixels = 16L * 1024 * 1024;
        const int maxClipVertices = 128;
        const int maxReferenceLength = 1024;

        var definition = image.Definition;
        string? path = definition?.FileName;
        if (string.IsNullOrWhiteSpace(path) || path.Length > maxReferenceLength || path.Any(char.IsControl))
            throw new InvalidDataException("The IMAGE definition has no valid bounded file reference.");

        static int ImageDimension(double dimension)
        {
            if (!double.IsFinite(dimension) || dimension < 1 || dimension > maxImageDimension ||
                dimension != Math.Truncate(dimension))
                throw new InvalidDataException("An IMAGE dimension is not a supported positive integer pixel count.");
            return (int)dimension;
        }

        int pixelWidth = ImageDimension(image.Size.X);
        int pixelHeight = ImageDimension(image.Size.Y);
        if ((long)pixelWidth * pixelHeight > maxImagePixels)
            throw new InvalidDataException("The IMAGE pixel dimensions exceed the preview reference limit.");

        bool clipEnabled = image.ClippingState || image.Flags.HasFlag(ImageDisplayFlags.UseClippingBoundary);
        if (clipEnabled && image.ClipBoundaryVertices.Count > maxClipVertices)
            throw new InvalidDataException("The IMAGE has too many clipping boundary vertices.");
        var clipBoundary = clipEnabled ? Collect(image.ClipBoundaryVertices, p => new[] { Number(p.X), Number(p.Y) }) : null;

        return new
        {
            kind = "raster_image_ref",
            path,
            insertion = Point(image.InsertPoint),
            u = Point(image.UVector),
            v = Point(image.VVector),
            pixelWidth,
            pixelHeight,
            displayFlags = (int)image.Flags,
            showImage = image.ShowImage,
            definitionLoaded = definition!.IsLoaded,
            clipEnabled,
            clipMode = (int)image.ClipMode,
            clipBoundary,
        };
    }

    private static object MeshGeometry(Mesh mesh)
    {
        int vertexCount = mesh.Vertices.Count;
        if (vertexCount < 3 || vertexCount > Program.MaxCollectionItems ||
            mesh.Faces.Count == 0 || mesh.Faces.Count > Program.MaxCollectionItems)
            throw new InvalidDataException("A MESH vertex or face count is outside the supported limits.");
        foreach (int[] face in mesh.Faces)
        {
            if (face.Length is not (3 or 4))
                throw new InvalidDataException("MESH preview requires triangular or quadrilateral faces.");
            for (int i = 0; i < face.Length; i++)
            {
                if (face[i] < 0 || face[i] >= vertexCount)
                    throw new InvalidDataException("A MESH face index is outside the vertex table.");
                for (int j = 0; j < i; j++)
                    if (face[j] == face[i])
                        throw new InvalidDataException("A MESH face repeats a vertex index.");
            }
        }

        return new
        {
            vertices = Collect(mesh.Vertices, Point),
            faces = mesh.Faces,
            subdivisionLevel = mesh.SubdivisionLevel,
        };
    }

    private object ViewportGeometry(Viewport viewport)
    {
        var status = viewport.Status;
        bool nonRectangularClip = status.HasFlag(ViewportStatusFlags.NonRectangularClipping);
        ulong? boundaryHandle = viewport.Boundary?.Handle ?? losses.UnresolvedBoundary(viewport.Handle);
        bool? boundaryReferenceResolved = nonRectangularClip || boundaryHandle.HasValue
            ? viewport.Boundary is not null
            : null;
        var frozenLayers = Collect(viewport.FrozenLayers, layer => (Handle: Program.Handle(layer.Handle), Name: Text(layer.Name)));
        var unresolvedFrozenLayers = losses.UnresolvedFrozenLayers(viewport.Handle);
        return new
        {
            center = Point(viewport.Center), width = Number(viewport.Width), height = Number(viewport.Height),
            viewCenter = Point(viewport.ViewCenter), viewTarget = Point(viewport.ViewTarget),
            viewDirection = Point(viewport.ViewDirection), viewHeight = Number(viewport.ViewHeight),
            twistAngle = Number(viewport.TwistAngle), viewportId = viewport.Id,
            // Both pinned readers leave this property at its model default. The source's
            // group 90 ViewportOff flag is reported independently below.
            activeStatus = viewport.ActiveStatus, activeStatusFromSource = false,
            status = (int)status, representsPaper = viewport.RepresentsPaper,
            perspective = status.HasFlag(ViewportStatusFlags.PerspectiveMode),
            frontClip = status.HasFlag(ViewportStatusFlags.FrontClipping),
            backClip = status.HasFlag(ViewportStatusFlags.BackClipping),
            frontClipPlane = Number(viewport.FrontClipPlane), backClipPlane = Number(viewport.BackClipPlane),
            nonRectangularClip,
            viewportOff = status.HasFlag(ViewportStatusFlags.ViewportOff),
            scaleLocked = status.HasFlag(ViewportStatusFlags.ViewportZoomLocking),
            boundaryHandle = boundaryHandle.HasValue ? Program.Handle(boundaryHandle.Value) : null,
            boundaryKind = Text(viewport.Boundary?.ObjectName), boundaryReferenceResolved,
            frozenLayerHandles = frozenLayers.Select(layer => layer.Handle).ToArray(),
            frozenLayerNames = frozenLayers.Select(layer => layer.Name).ToArray(),
            frozenLayerReferencesComplete = unresolvedFrozenLayers.Count == 0,
            unresolvedFrozenLayerHandles = unresolvedFrozenLayers.Count == 0
                ? null : Collect(unresolvedFrozenLayers, Program.Handle),
        };
    }

    private object InsertGeometry(Insert insert, string handle)
    {
        if (insert.Block is null)
            losses.Add("insert_block_unresolved", "The INSERT target could not be resolved.", handle);
        bool hasSpatialFilter = insert.SpatialFilter is not null;
        if (hasSpatialFilter)
            losses.Add("insert_clipping_not_projected", "The INSERT has a spatial filter. Its clipping geometry is not projected.", handle);
        var dynamic = ReadDynamicInsertMetadata(insert, handle);
        return new
        {
            position = Point(insert.InsertPoint), normal = Point(insert.Normal),
            blockHandle = insert.Block is null ? null : Program.Handle(insert.Block.Handle),
            blockName = Text(insert.Block?.Name),
            scales = Point(insert.XScale, insert.YScale, insert.ZScale),
            rotation = Number(insert.Rotation), rows = insert.RowCount, columns = insert.ColumnCount,
            rowSpacing = Number(insert.RowSpacing), columnSpacing = Number(insert.ColumnSpacing),
            hasSpatialFilter,
            attributes = Collect(insert.Attributes, ProjectEntity),
            dynamicSourceHandle = dynamic?.SourceHandle,
            dynamicRepresentationHandle = dynamic?.RepresentationHandle,
            dynamicPropertyCacheHandle = dynamic?.CacheHandle,
            dynamicProperties = dynamic?.Properties,
            dynamicPropertyLabels = dynamic?.Labels,
            dynamicPropertyKinds = dynamic?.Kinds,
            dynamicPropertyRecordHandles = dynamic?.RecordHandles,
            dynamicVisibilityPropertyIds = dynamic?.VisibilityPropertyIds,
            dynamicVisibilityContextHashes = dynamic?.VisibilityContextHashes,
        };
    }

    private static object Polyline<T>(IEnumerable<T> source, Func<T, double[]> point,
        Func<T, double> bulge, Func<T, (double Start, double End)> width,
        bool closed, bool is3d, XYZ normal, double elevation, double thickness, double? constantWidth, int flags)
    {
        var vertices = Collect(source, vertex =>
        {
            var widths = width(vertex);
            return (Point: point(vertex), Bulge: Number(bulge(vertex)), Start: Number(widths.Start), End: Number(widths.End));
        });
        return new
        {
            vertices = vertices.Select(vertex => vertex.Point).ToArray(),
            bulges = vertices.Select(vertex => vertex.Bulge).ToArray(),
            startWidths = vertices.Select(vertex => vertex.Start).ToArray(),
            endWidths = vertices.Select(vertex => vertex.End).ToArray(),
            closed, is3d, normal = Point(normal), elevation = Number(elevation), thickness = Number(thickness),
            constantWidth = constantWidth.HasValue ? Number(constantWidth.Value) : (double?)null,
            flags,
        };
    }

    private static object TextGeometry(TextEntity text) => new
    {
        position = Point(text.InsertPoint), alignmentPoint = Point(text.AlignmentPoint), normal = Point(text.Normal),
        text = Text(text.Value), height = Number(text.Height), rotation = Number(text.Rotation),
        widthFactor = Number(text.WidthFactor), obliqueAngle = Number(text.ObliqueAngle),
        horizontalAlignment = (int)text.HorizontalAlignment, verticalAlignment = (int)text.VerticalAlignment,
        mirror = (int)text.Mirror, style = Text(text.Style?.Name), font = Text(text.Style?.Filename),
        styleHandle = TableHandle(text.Style), bigFont = Text(text.Style?.BigFontFilename),
    };

    private static object MTextGeometry(MText text) => new
    {
        position = Point(text.InsertPoint), alignmentPoint = Point(text.AlignmentPoint), normal = Point(text.Normal),
        text = Text(text.Value), plainText = Text(text.PlainText), height = Number(text.Height),
        rotation = Number(text.Rotation), width = Number(text.RectangleWidth),
        attachmentPoint = (int)text.AttachmentPoint, drawingDirection = (int)text.DrawingDirection,
        lineSpacing = Number(text.LineSpacing), style = Text(text.Style?.Name), font = Text(text.Style?.Filename),
        styleHandle = TableHandle(text.Style), bigFont = Text(text.Style?.BigFontFilename),
    };

    private static object AttributeGeometry(AttributeBase attribute, string? prompt) => new
    {
        position = Point(attribute.InsertPoint), alignmentPoint = Point(attribute.AlignmentPoint), normal = Point(attribute.Normal),
        text = Text(attribute.Value), height = Number(attribute.Height), rotation = Number(attribute.Rotation),
        tag = Text(attribute.Tag), flags = (int)attribute.Flags, attributeType = (int)attribute.AttributeType,
        widthFactor = Number(attribute.WidthFactor), obliqueAngle = Number(attribute.ObliqueAngle),
        horizontalAlignment = (int)attribute.HorizontalAlignment, verticalAlignment = (int)attribute.VerticalAlignment,
        mirror = (int)attribute.Mirror, locked = attribute.IsLocked, prompt,
        style = Text(attribute.Style?.Name), styleHandle = TableHandle(attribute.Style),
        font = Text(attribute.Style?.Filename), bigFont = Text(attribute.Style?.BigFontFilename),
        multiline = attribute.MText is null ? null : MTextGeometry(attribute.MText),
    };

    private object DimensionGeometry(Dimension dimension, string handle)
    {
        var points = new Dictionary<string, double[]>
        {
            ["definitionPoint"] = Point(dimension.DefinitionPoint),
            ["textMiddlePoint"] = Point(dimension.TextMiddlePoint),
            ["insertionPoint"] = Point(dimension.InsertionPoint),
        };
        double? rotation = null;
        switch (dimension)
        {
            case DimensionAligned aligned:
                points["firstPoint"] = Point(aligned.FirstPoint);
                points["secondPoint"] = Point(aligned.SecondPoint);
                if (aligned is DimensionLinear linear)
                    rotation = Number(linear.Rotation);
                break;
            case DimensionAngular2Line angular:
                points["firstPoint"] = Point(angular.FirstPoint);
                points["secondPoint"] = Point(angular.SecondPoint);
                points["center"] = Point(angular.Center);
                points["angleVertex"] = Point(angular.AngleVertex);
                break;
            case DimensionAngular3Pt angular:
                points["firstPoint"] = Point(angular.FirstPoint);
                points["secondPoint"] = Point(angular.SecondPoint);
                points["angleVertex"] = Point(angular.AngleVertex);
                break;
            case DimensionArc arc:
                points["firstPoint"] = Point(arc.FirstPoint);
                points["secondPoint"] = Point(arc.SecondPoint);
                points["center"] = Point(arc.Center);
                points["leaderPoint1"] = Point(arc.LeaderPoint1);
                points["leaderPoint2"] = Point(arc.LeaderPoint2);
                break;
            case DimensionDiameter diameter:
                points["angleVertex"] = Point(diameter.AngleVertex);
                points["center"] = Point(diameter.Center);
                break;
            case DimensionRadius radius:
                points["angleVertex"] = Point(radius.AngleVertex);
                break;
            case DimensionOrdinate ordinate:
                points["featureLocation"] = Point(ordinate.FeatureLocation);
                points["leaderEndpoint"] = Point(ordinate.LeaderEndpoint);
                break;
        }
        double value = dimension.Measurement;
        double? measurement = double.IsFinite(value) ? value : null;
        if (measurement is null)
            losses.Add("dimension_measurement_unavailable", "The dimension has no finite measurement.", handle);
        var style = dimension.Style;
        string? styleHandle = TableHandle(style);
        return new
        {
            subtype = dimension.GetType().Name,
            measurement,
            measurementKind = dimension.IsAngular ? "radians" : "drawing_units",
            text = Text(dimension.Text),
            points,
            normal = Point(dimension.Normal), rotation, textRotation = Number(dimension.TextRotation),
            flags = (int)dimension.Flags,
            blockHandle = dimension.Block is null ? null : Program.Handle(dimension.Block.Handle),
            style = Text(style?.Name),
            styleHasOverrides = dimension.HasStyleOverride,
            styleSettings = styleHandle is null || style is null ? null : new
            {
                handle = styleHandle,
                linearScaleFactor = Number(style.LinearScaleFactor), linearUnitFormat = (int)style.LinearUnitFormat,
                decimalPlaces = style.DecimalPlaces, decimalSeparator = style.DecimalSeparator,
                angularUnitFormat = (int)style.AngularUnit, angularDecimalPlaces = style.AngularDecimalPlaces,
                rounding = Number(style.Rounding), postFix = Text(style.PostFix),
                textStyle = Text(style.Style?.Name), textStyleHandle = TableHandle(style.Style),
                font = Text(style.Style?.Filename), bigFont = Text(style.Style?.BigFontFilename),
            },
        };
    }

    private static string? TableHandle(CadObject? record) =>
        record is { Document: not null, Handle: > 0 } ? Program.Handle(record.Handle) : null;

    private object SplineGeometry(Spline spline)
    {
        // The reader can expose a native FIT spline without its control data.
        // The bound signature block may include the exact source DXF controls.
        const string SourceControls = "AI_CAD_SPLINE_PREVIEW";
        if (spline.ControlPoints.Count == 0 && spline.ExtendedData.ContainsKeyName(SourceControls))
        {
            var records = spline.ExtendedData.Get(SourceControls).Records.Take(512).ToArray();
            var controls = new List<double[]>();
            var knots = new List<double>();
            bool valid = records.Length is > 2 and < 512 && (int)records[0].Code == 1070 &&
                records[0].RawValue is short degree && degree == spline.Degree;
            foreach (var value in records.Skip(1))
            {
                if ((int)value.Code == 1010 && knots.Count == 0 && value.RawValue is XYZ coordinate)
                    controls.Add(Point(coordinate));
                else if ((int)value.Code == 1040 && value.RawValue is double knot && double.IsFinite(knot))
                    knots.Add(knot);
                else
                    valid = false;
            }
            if (valid && controls.Count > spline.Degree && knots.Count == controls.Count + spline.Degree + 1)
            {
                return new
                {
                    degree = spline.Degree, closed = spline.IsClosed, periodic = spline.IsPeriodic,
                    controlPoints = controls, knots, weights = Array.Empty<double>(), sourceDxfControls = true,
                };
            }
        }
        return new
        {
            degree = spline.Degree, closed = spline.IsClosed, periodic = spline.IsPeriodic,
            controlPoints = Collect(spline.ControlPoints, point => Point(point)),
            knots = Collect(spline.Knots, Number), weights = Collect(spline.Weights, Number),
        };
    }

    private object HatchGeometry(Hatch hatch, string handle) => new
    {
        elevation = Number(hatch.Elevation), normal = Point(hatch.Normal), solid = hatch.IsSolid,
        associative = hatch.IsAssociative, style = (int)hatch.Style, pattern = Text(hatch.Pattern?.Name),
        patternType = (int)hatch.PatternType, patternScale = Number(hatch.PatternScale),
        patternAngle = Number(hatch.PatternAngle), doublePattern = hatch.IsDouble,
        seedPoints = Collect(hatch.SeedPoints, point => Point(point)),
        patternLines = hatch.Pattern is null ? null : Collect(hatch.Pattern.Lines, line => new
        {
            angle = Number(line.Angle), basePoint = Point(line.BasePoint), offset = Point(line.Offset),
            dashes = Collect(line.DashLengths, Number),
        }),
        paths = Collect(hatch.Paths, path => new
        {
            flags = (int)path.Flags, polyline = path.IsPolyline,
            entityHandles = Collect(path.Entities, entity => Program.Handle(entity.Handle)),
            edges = Collect(path.Edges, edge => HatchEdge(edge, handle)),
        }),
    };

    private object HatchEdge(Hatch.BoundaryPath.Edge edge, string handle)
    {
        switch (edge)
        {
            case Hatch.BoundaryPath.Line line:
                return new { kind = "LINE", start = Point(line.Start), end = Point(line.End) };
            case Hatch.BoundaryPath.Arc arc:
                return new
                {
                    kind = "ARC", center = Point(arc.Center), radius = Number(arc.Radius),
                    startAngle = Number(arc.StartAngle), endAngle = Number(arc.EndAngle), counterClockwise = arc.CounterClockWise,
                };
            case Hatch.BoundaryPath.Ellipse ellipse:
                return new
                {
                    kind = "ELLIPSE", center = Point(ellipse.Center), majorAxisEndPoint = Point(ellipse.MajorAxisEndPoint),
                    radiusRatio = Number(ellipse.RadiusRatio), startAngle = Number(ellipse.StartAngle),
                    endAngle = Number(ellipse.EndAngle), counterClockwise = ellipse.CounterClockWise,
                };
            case Hatch.BoundaryPath.Polyline polyline:
                return new
                {
                    kind = "POLYLINE", closed = polyline.IsClosed,
                    vertices = Collect(polyline.Vertices, point => Point(point)),
                    bulges = Collect(polyline.Bulges, Number),
                };
            case Hatch.BoundaryPath.Spline spline:
                return new
                {
                    kind = "SPLINE", degree = spline.Degree, rational = spline.IsRational, periodic = spline.IsPeriodic,
                    controlPoints = Collect(spline.ControlPoints, point => Point(point)),
                    fitPoints = Collect(spline.FitPoints, point => Point(point)),
                    knots = Collect(spline.Knots, Number), weights = Collect(spline.Weights, Number),
                    startTangent = Point(spline.StartTangent), endTangent = Point(spline.EndTangent),
                };
            default:
                losses.Add("hatch_edge_unsupported", $"Unsupported hatch boundary edge {edge.Type}.", handle);
                return new { kind = edge.Type.ToString() };
        }
    }

    private static object ColorValue(ACadSharp.Color color) => new
    {
        index = color.IsTrueColor ? (int?)null : color.Index,
        trueColor = color.IsTrueColor ? new[] { (int)color.R, color.G, color.B } : null,
    };

    private void CountObject()
    {
        if (++objectCount > Program.MaxObjects)
            throw new IOException("The CAD object count exceeds the limit.");
    }

    private static TOut[] Collect<TIn, TOut>(IEnumerable<TIn> input, Func<TIn, TOut> project)
    {
        var items = new List<TOut>();
        foreach (var item in input)
        {
            if (items.Count == Program.MaxCollectionItems)
                throw new InvalidDataException("An entity collection exceeds the item limit.");
            items.Add(project(item));
        }
        return items.ToArray();
    }

    private static void FlushPeriodically(Utf8JsonWriter writer)
    {
        if (writer.BytesPending >= 64 * 1024)
            writer.Flush();
    }

    private static void WriteValue<T>(Utf8JsonWriter writer, T value) =>
        JsonSerializer.Serialize(writer, value, Program.JsonOptions);

    private static double[] Point(IVector value) => Point(value[0], value[1], value.Dimension > 2 ? value[2] : 0);
    private static double[] Point(XYZ value) => Point(value.X, value.Y, value.Z);
    private static double[] Point(XY value, double z = 0) => Point(value.X, value.Y, z);
    private static double[] Point(double x, double y, double z) => [Number(x), Number(y), Number(z)];

    private static double Number(double value) => double.IsFinite(value) ? value : throw new InvalidDataException("A geometry number is not finite.");

    private static string? Text(string? value)
    {
        if (value?.Length > Program.MaxTextLength)
            throw new InvalidDataException("A CAD text value exceeds the character limit.");
        return value;
    }

    private sealed record EntityProjection(string Handle, string Kind, string Layer, object? Geometry,
        bool Invisible, string? LineType, int LineWeight, object Color);
}
