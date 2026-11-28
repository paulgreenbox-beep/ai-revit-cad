using ACadSharp;
using ACadSharp.Entities;
using ACadSharp.Objects;
using ACadSharp.Tables;
using CSMath;
using static ACadSharp.Objects.MultiLeaderObjectContextData;

internal sealed partial class CadProjection
{
    private object LeaderGeometry(Leader leader, string handle)
    {
        var style = leader.Style;
        var annotation = leader.AssociatedAnnotation;
        if (leader.CreationType != LeaderCreationType.CreatedWithoutAnnotation && annotation is null)
            losses.Add("UNSUPPORTED_LEADER_CONTENT", "The LEADER annotation reference could not be resolved.", handle);
        if (leader.PathType != LeaderPathType.StraightLineSegments)
            losses.Add("UNSUPPORTED_LEADER_GEOMETRY", "The LEADER spline is represented by its source vertices only.", handle);
        double? arrowSize = style is null ? null : Number(style.ArrowSize * style.ScaleFactor);
        return new
        {
            geometryVersion = 1,
            pathType = (int)leader.PathType,
            vertices = Collect(leader.Vertices, vertex => Point(vertex)),
            normal = Point(leader.Normal),
            horizontalDirection = Point(leader.HorizontalDirection),
            hasHookline = leader.HasHookline,
            hooklineDirection = (int)leader.HookLineDirection,
            annotationOffset = Point(leader.AnnotationOffset),
            blockOffset = Point(leader.BlockOffset),
            creationType = (int)leader.CreationType,
            annotationHandle = TableHandle(annotation),
            annotationKind = Text(annotation?.ObjectName),
            textHeight = Number(leader.TextHeight),
            textWidth = Number(leader.TextWidth),
            arrow = LeaderArrow(leader.ArrowHeadEnabled, style?.LeaderArrow, arrowSize),
            style = Text(style?.Name),
            styleHandle = TableHandle(style),
            styleSettings = style is null ? null : new
            {
                arrowSize = Number(style.ArrowSize),
                scaleFactor = Number(style.ScaleFactor),
                landingGap = Number(style.DimensionLineGap),
                lineColor = ColorValue(style.DimensionLineColor),
                lineWeight = (int)style.DimensionLineWeight,
                lineType = Text(style.LineType?.Name),
                lineTypeHandle = TableHandle(style.LineType),
                textStyle = Text(style.Style?.Name),
                textStyleHandle = TableHandle(style.Style),
                font = Text(style.Style?.Filename),
                bigFont = Text(style.Style?.BigFontFilename),
            },
        };
    }

    private object MultiLeaderGeometry(MultiLeader leader, string handle)
    {
        var context = leader.ContextData;
        var style = TableHandle(leader.Style) is null ? null : leader.Style;
        var flags = leader.PropertyOverrideFlags;
        bool landing = style is null || flags.HasFlag(MultiLeaderPropertyOverrideFlags.EnableLanding)
            ? leader.EnableLanding : style.EnableLanding;
        bool dogleg = style is null || flags.HasFlag(MultiLeaderPropertyOverrideFlags.EnableDogleg)
            ? leader.EnableDogleg : style.EnableDogleg;
        var pathType = style is null || flags.HasFlag(MultiLeaderPropertyOverrideFlags.PathType)
            ? leader.PathType : style.PathType;
        var arrowBlock = flags.HasFlag(MultiLeaderPropertyOverrideFlags.Arrowhead)
            ? leader.Arrowhead : leader.Arrowhead ?? style?.Arrowhead;
        double arrowSize = context.ArrowheadSize > 0 ? context.ArrowheadSize : leader.ArrowheadSize;
        var textStyle = TableHandle(context.TextStyle) is not null ? context.TextStyle : leader.TextStyle ?? style?.TextStyle;
        var contentBlock = context.BlockContent;
        var roots = Collect(context.LeaderRoots, root => new
        {
            leaderIndex = root.LeaderIndex,
            connectionPoint = Point(root.ConnectionPoint),
            direction = Point(root.Direction),
            landingDistance = Number(root.LandingDistance),
            contentValid = root.ContentValid,
            attachmentDirection = (int)root.TextAttachmentDirection,
            breaks = Collect(root.BreakStartEndPointsPairs, LeaderBreakPair),
            lines = Collect(root.Lines, line => new
            {
                index = line.Index,
                pathType = (int)(line.OverrideFlags.HasFlag(LeaderLinePropertOverrideFlags.PathType) ? line.PathType : pathType),
                sourcePathType = (int)line.PathType,
                points = Collect(line.Points, point => Point(point)),
                lineColor = ColorValue(line.LineColor),
                lineWeight = (int)line.LineWeight,
                lineType = Text(line.LineType?.Name),
                lineTypeHandle = TableHandle(line.LineType),
                overrideFlags = (int)line.OverrideFlags,
                arrow = LeaderArrow(true, line.OverrideFlags.HasFlag(LeaderLinePropertOverrideFlags.Arrowhead)
                    ? line.Arrowhead : arrowBlock, line.OverrideFlags.HasFlag(LeaderLinePropertOverrideFlags.ArrowheadSize)
                    ? line.ArrowheadSize : arrowSize),
                breaks = Collect(line.BreakInfoEntries, entry => new
                {
                    segmentIndex = entry.SegmentIndex,
                    points = Collect(entry.StartEndPoints, LeaderBreakPair),
                }),
            }),
        });

        if (leader.ContentType == LeaderContentType.MText && !context.HasTextContents ||
            leader.ContentType == LeaderContentType.Block && (!context.HasContentsBlock || contentBlock is null) ||
            leader.ContentType == LeaderContentType.Tolerance)
            losses.Add("UNSUPPORTED_LEADER_CONTENT", "The MULTILEADER content is incomplete in the primary provider context.", handle);

        string? label = context.HasTextContents ? Text(context.TextLabel) : null;
        return new
        {
            geometryVersion = 1,
            roots,
            enableLanding = landing,
            enableDogleg = dogleg,
            sourceEnableLanding = leader.EnableLanding,
            sourceEnableDogleg = leader.EnableDogleg,
            extendedToText = leader.ExtendedToText,
            landingDistance = Number(leader.LandingDistance),
            landingGap = Number(context.LandingGap),
            contentBasePoint = Point(context.ContentBasePoint),
            pathType = (int)pathType,
            sourcePathType = (int)leader.PathType,
            contentType = (int)leader.ContentType,
            overrideFlags = (int)flags,
            scaleFactor = Number(leader.ScaleFactor),
            contextScale = Number(context.ScaleFactor),
            annotationScaleEnabled = leader.EnableAnnotationScale,
            textFrame = leader.TextFrame,
            textAttachmentDirection = (int)leader.TextAttachmentDirection,
            textLeftAttachment = (int)context.TextLeftAttachment,
            textRightAttachment = (int)context.TextRightAttachment,
            textTopAttachment = (int)context.TextTopAttachment,
            textBottomAttachment = (int)context.TextBottomAttachment,
            lineColor = ColorValue(leader.LineColor),
            lineWeight = (int)leader.LeaderLineWeight,
            lineType = Text(leader.LeaderLineType?.Name),
            lineTypeHandle = TableHandle(leader.LeaderLineType),
            arrow = LeaderArrow(true, arrowBlock, arrowSize),
            style = Text(style?.Name),
            styleHandle = TableHandle(style),
            styleSettings = style is null ? null : new
            {
                pathType = (int)style.PathType,
                scaleFactor = Number(style.ScaleFactor),
                enableDogleg = style.EnableDogleg,
                enableLanding = style.EnableLanding,
                landingDistance = Number(style.LandingDistance),
                landingGap = Number(style.LandingGap),
                lineColor = ColorValue(style.LineColor),
                lineWeight = (int)style.LeaderLineWeight,
                lineType = Text(style.LeaderLineType?.Name),
                lineTypeHandle = TableHandle(style.LeaderLineType),
                arrow = LeaderArrow(true, style.Arrowhead, Number(style.ArrowheadSize)),
                textStyle = Text(style.TextStyle?.Name),
                textStyleHandle = TableHandle(style.TextStyle),
            },
            text = !context.HasTextContents ? null : new
            {
                position = Point(context.TextLocation),
                normal = Point(context.TextNormal),
                alignmentPoint = Point(context.Direction),
                text = label,
                plainText = label is null ? null : Text(PlainTableText(label)),
                height = Number(context.TextHeight),
                width = Number(context.BoundaryWidth * context.ScaleFactor),
                boundaryWidth = Number(context.BoundaryWidth),
                boundaryHeight = Number(context.BoundaryHeight),
                rotation = Number(context.Direction.X == 0 && context.Direction.Y == 0
                    ? context.TextRotation : Math.Atan2(context.Direction.Y, context.Direction.X)),
                sourceRotation = Number(context.TextRotation),
                attachmentPoint = (int)context.TextAttachmentPoint,
                drawingDirection = (int)context.FlowDirection,
                lineSpacing = Number(context.LineSpacingFactor),
                style = Text(textStyle?.Name),
                styleHandle = TableHandle(textStyle),
                font = Text(textStyle?.Filename),
                bigFont = Text(textStyle?.BigFontFilename),
                color = ColorValue(context.TextColor),
                backgroundFill = context.BackgroundFillEnabled,
                backgroundMask = context.BackgroundMaskFillOn,
                backgroundColor = ColorValue(context.BackgroundFillColor),
                columnType = context.ColumnType,
            },
            block = !context.HasContentsBlock ? null : new
            {
                position = Point(context.BlockContentLocation),
                normal = Point(context.BlockContentNormal),
                scales = Point(context.BlockContentScale),
                rotation = Number(context.BlockContentRotation),
                blockHandle = TableHandle(contentBlock),
                blockName = Text(contentBlock?.Name),
                sourceBlockHandle = TableHandle(leader.BlockContent),
                color = ColorValue(context.BlockContentColor),
                connection = (int)context.BlockContentConnection,
                rows = 1,
                columns = 1,
                attributes = Collect(leader.BlockAttributes, attribute => new
                {
                    index = attribute.Index,
                    width = Number(attribute.Width),
                    text = Text(attribute.Text),
                    tag = Text(attribute.AttributeDefinition?.Tag),
                    definitionHandle = TableHandle(attribute.AttributeDefinition),
                }),
            },
        };
    }

    private static object LeaderBreakPair(StartEndPointPair pair) => new
    {
        start = Point(pair.StartPoint),
        end = Point(pair.EndPoint),
    };

    private static object LeaderArrow(bool enabled, BlockRecord? block, double? size)
    {
        string? name = Text(block?.Name);
        string kind = !enabled || string.Equals(name, "_None", StringComparison.OrdinalIgnoreCase)
            ? "none" : block is null || string.Equals(name, "_ClosedFilled", StringComparison.OrdinalIgnoreCase)
                || string.Equals(name, "_CLOSED_FILLED", StringComparison.OrdinalIgnoreCase) ? "closed_filled" : "block";
        return new { kind, size = size.HasValue ? Number(size.Value) : (double?)null, blockHandle = TableHandle(block), blockName = name };
    }
}
