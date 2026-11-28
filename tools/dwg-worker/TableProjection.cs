using System.Globalization;
using System.Text;
using ACadSharp;
using ACadSharp.Entities;
using ACadSharp.Objects;
using ACadSharp.Tables;
using CSMath;
using static ACadSharp.Entities.TableEntity;

internal sealed partial class CadProjection
{
    private const string UnsupportedTableContent = "UNSUPPORTED_TABLE_CONTENT";

    private object TableGeometry(Entity entity, string handle)
    {
        var issues = new TableIssues(losses, handle);
        var table = entity as TableEntity;
        var insert = entity as Insert;
        bool legacy = entity.Document?.Header.Version < ACadVersion.AC1024;
        bool modernDwg = table is not null && !legacy && inputFormat == "dwg";
        var columns = new List<object>();
        var rows = new List<object>();
        var mergedRanges = new List<TableRange>();
        string? styleHandle = TableHandle(table?.Style);
        TableStyle? style = styleHandle is null ? null : table?.Style;
        int? flowDirection = null;
        object? tableBreak = null;
        TableFormatting? tableStyle = null;
        TableFormatting? tableStyleOverride = null;

        if (table is null || table.Rows.Count == 0 || table.Columns.Count == 0)
            issues.Add("table_grid_unavailable", "ACadSharp returned no native table grid.");
        if (insert?.SpatialFilter is not null)
            issues.Add("table_clipping_unavailable", "ACadSharp did not supply the table's spatial filter geometry.");
        if (table is not null)
        {
            if (!modernDwg)
                issues.Add("legacy_table_metadata_incomplete", "ACadSharp exposes only part of legacy DWG and DXF table formatting and merge data.");
            if (style is null)
                issues.Add("table_style_unresolved", "ACadSharp did not resolve a source table style.");

            tableStyle = ProjectTableStyle(style?.TableCellStyle, issues, modernDwg);
            tableStyleOverride = ProjectTableStyle(table.CellStyleOverride, issues, modernDwg);
            var flowFlag = TableStyle.CellStylePropertyFlags.FlowDirectionBottomToTop;
            if (table.CellStyleOverride.PropertyOverrideFlags.HasFlag(flowFlag))
                flowDirection = table.CellStyleOverride.TableCellStylePropertyFlags.HasFlag(flowFlag) ? 1 : 0;
            else if (table.CellStyleOverride.TableCellStylePropertyFlags.HasFlag(flowFlag))
                flowDirection = 1;
            else if (inputFormat == "dwg" && legacy)
                flowDirection = (table.ValueFlag & 0x10) == 0 ? 1 : 0;
            else if (style is not null)
                flowDirection = (int)style.FlowDirection;

            foreach (var column in table.Columns)
            {
                if (!issues.TakeItem())
                    break;
                columns.Add(new
                {
                    width = issues.Dimension(column.Width),
                    name = issues.Text(column.Name),
                    style = ProjectTableStyle(column.CellStyle, issues, modernDwg),
                    styleOverride = ProjectTableStyle(column.CellStyleOverride, issues, modernDwg),
                });
            }

            for (int rowIndex = 0; rowIndex < table.Rows.Count && issues.TakeItem(); rowIndex++)
            {
                var row = table.Rows[rowIndex];
                if (row.Cells.Count != table.Columns.Count)
                    issues.Add("table_grid_inconsistent", "A row's cell count differs from the column count.", rowIndex);
                var rowStyle = ProjectTableStyle(row.CellStyle, issues, modernDwg);
                var rowStyleOverride = ProjectTableStyle(row.CellStyleOverride, issues, modernDwg);
                var cells = new List<object>();
                for (int columnIndex = 0; columnIndex < row.Cells.Count && issues.TakeItem(); columnIndex++)
                {
                    var column = columnIndex < table.Columns.Count ? table.Columns[columnIndex] : null;
                    var cell = row.Cells[columnIndex];
                    cells.Add(ProjectTableCell(cell, column, row, style?.TableCellStyle, table.CellStyleOverride,
                        rowIndex, columnIndex, modernDwg, issues));
                    if (!modernDwg && table.MergedCellRanges.Count == 0 && cell.MergedValue != 0 &&
                        (cell.BorderWidth > 1 || cell.BorderHeight > 1) && issues.TakeItem())
                    {
                        long bottom = (long)rowIndex + Math.Max(1, cell.BorderHeight) - 1;
                        long right = (long)columnIndex + Math.Max(1, cell.BorderWidth) - 1;
                        if (bottom < table.Rows.Count && right < table.Columns.Count)
                            mergedRanges.Add(new(rowIndex, columnIndex, (int)bottom, (int)right));
                        else
                            issues.Add("table_merge_invalid", "A merge range exceeds the native table grid.", rowIndex, columnIndex);
                    }
                }
                rows.Add(new { height = issues.Dimension(row.Height), style = rowStyle, styleOverride = rowStyleOverride, cells });
            }

            foreach (var range in table.MergedCellRanges)
            {
                if (!issues.TakeItem())
                    break;
                if (range.TopRowIndex < 0 || range.LeftColumnIndex < 0 || range.BottomRowIndex < range.TopRowIndex ||
                    range.RightColumnIndex < range.LeftColumnIndex || range.BottomRowIndex >= table.Rows.Count ||
                    range.RightColumnIndex >= table.Columns.Count)
                {
                    issues.Add("table_merge_invalid", "A merge range exceeds the native table grid.");
                    continue;
                }
                mergedRanges.Add(new(range.TopRowIndex, range.LeftColumnIndex, range.BottomRowIndex, range.RightColumnIndex));
            }

            if (table.HasBreadData)
            {
                bool breaksEnabled = table.BreakData.Flags.HasFlag(BreakOptionFlags.EnableBreaks);
                if (breaksEnabled)
                    issues.Add("table_break_layout_unavailable", "ACadSharp exposes enabled table breaks without the segment row ranges.");
                var heights = new List<object>();
                foreach (var height in table.BreakData.Heights)
                {
                    if (!issues.TakeItem())
                        break;
                    heights.Add(new { position = issues.Point(height.Position), height = issues.Number(height.Height) });
                }
                tableBreak = new
                {
                    flags = (int)table.BreakData.Flags,
                    flowDirection = (int)table.BreakData.FlowDirection,
                    spacing = issues.Number(table.BreakData.BreakSpacing),
                    heights,
                    layoutComplete = !breaksEnabled,
                };
            }
        }

        return new
        {
            geometryVersion = 1,
            position = insert is null ? null : issues.Point(insert.InsertPoint),
            normal = insert is null ? null : issues.Point(insert.Normal),
            horizontalDirection = table is null ? null : issues.Point(table.HorizontalDirection),
            scales = insert is null ? null : issues.Point(new XYZ(insert.XScale, insert.YScale, insert.ZScale)),
            rotation = insert is null ? null : issues.Number(insert.Rotation),
            blockHandle = TableHandle(insert?.Block),
            blockName = issues.Text(insert?.Block?.Name),
            rowCount = table?.Rows.Count ?? 0,
            columnCount = table?.Columns.Count ?? 0,
            rows,
            columns,
            mergedRanges,
            flowDirection,
            styleHandle,
            styleName = issues.Text(style?.Name),
            style = tableStyle,
            styleOverride = tableStyleOverride,
            tableBreak,
            contentIssues = issues.Codes,
            contentComplete = issues.Codes.Count == 0,
        };
    }

    private static object ProjectTableCell(Cell cell, Column? column, Row row, TableStyle.CellStyle? tableStyle,
        TableStyle.CellStyle tableOverride, int rowIndex, int columnIndex, bool modernDwg, TableIssues issues)
    {
        if (cell.HasLinkedData)
            issues.Add("linked_cell_data_unavailable", "ACadSharp did not supply the cell's external data link.", rowIndex, columnIndex);
        if (cell.HasMultipleContent)
            issues.Add("multiple_content_layout_unavailable", "ACadSharp did not supply individual positions for items in a multi-content cell.", rowIndex, columnIndex);

        bool legacyBlock = !modernDwg && cell.Type == CellType.Block;
        var contents = new List<TableContentItem>();
        foreach (var content in cell.Contents)
        {
            if (!issues.TakeItem())
                break;
            contents.Add(ProjectTableContent(content, legacyBlock, modernDwg, rowIndex, columnIndex, issues));
        }
        if (contents.Count == 0 && legacyBlock)
        {
            issues.Add("cell_block_reference_unavailable", "ACadSharp exposes the cell block type without its reference.", rowIndex, columnIndex);
            contents.Add(new("block", ContentIssue: "cell_block_reference_unavailable"));
        }
        if (!modernDwg && cell.Type == CellType.Text && cell.Contents.Count == 0 && cell.MergedValue == 0)
            issues.Add("legacy_cell_text_unavailable", "ACadSharp returned no value for a legacy text cell.", rowIndex, columnIndex);

        TableStyle.ContentFormat? item = cell.Contents.Count == 1 ? cell.Contents[0].Format : null;
        var cellStyle = ProjectTableStyle(cell.Style, issues, modernDwg);
        var cellOverride = ProjectTableStyle(cell.StyleOverride, issues, modernDwg);
        var alignmentFlag = TableStyle.CellStylePropertyFlags.Alignment;
        var textHeightFlag = TableStyle.CellStylePropertyFlags.TextHeight;
        var textStyleFlag = TableStyle.CellStylePropertyFlags.TextStyle;
        TableStyle.CellStyle?[] inherited = [row.CellStyleOverride, row.CellStyle, column?.CellStyleOverride,
            column?.CellStyle, tableOverride, tableStyle];
        int? alignment = item is { HasData: true } && item.PropertyOverrideFlags.HasFlag(alignmentFlag)
            ? TableAlignment(item.Alignment, issues)
            : cellOverride?.Alignment ?? cellStyle?.Alignment ?? inherited.Select(SourceAlignment).FirstOrDefault(value => value.HasValue);
        double? itemHeight = item is { HasData: true, TextHeight: > 0 } ? issues.Number(item.TextHeight) : null;
        double? height = item is { HasData: true } && item.PropertyOverrideFlags.HasFlag(textHeightFlag)
            ? itemHeight
            : (cell.StyleOverride.PropertyOverrideFlags.HasFlag(textHeightFlag) ? cellOverride?.TextHeight : null)
                ?? cellStyle?.TextHeight ?? inherited.Select(SourceTextHeight).FirstOrDefault(value => value.HasValue)
                ?? cellOverride?.TextHeight ?? itemHeight;
        TextStyle? textStyle = SourceTextStyle(item) ?? SourceTextStyle(cell.StyleOverride) ?? SourceTextStyle(cell.Style)
            ?? inherited.Select(SourceTextStyle).FirstOrDefault(value => value is not null);
        if ((item is { HasData: true } && item.PropertyOverrideFlags.HasFlag(textStyleFlag) && SourceTextStyle(item) is null) ||
            (cell.StyleOverride.PropertyOverrideFlags.HasFlag(textStyleFlag) && SourceTextStyle(cell.StyleOverride) is null))
        {
            issues.Add("cell_text_style_unavailable", "ACadSharp did not resolve an explicit cell text-style reference.", rowIndex, columnIndex);
            textStyle = null;
        }

        return new
        {
            contents,
            style = cellStyle,
            styleOverride = cellOverride,
            alignment,
            textHeight = height,
            textStyle = issues.Text(textStyle?.Name),
            textStyleHandle = TableHandle(textStyle),
            font = issues.Text(textStyle?.Filename),
            bigFont = issues.Text(textStyle?.BigFontFilename),
            linkedData = cell.HasLinkedData,
            legacyBlockScale = legacyBlock ? issues.Number(cell.BlockScale) : null,
            legacyRotation = !modernDwg ? issues.Number(cell.Rotation) : null,
            edgeFlags = cell.EdgeFlags,
            virtualEdgeFlags = cell.VirtualEdgeFlag,
            stateFlags = (int)cell.StateFlags,
            cachedGeometry = cell.Geometry is null ? null : new
            {
                distanceTopLeft = issues.Point(cell.Geometry.DistanceTopLeft),
                distanceCenter = issues.Point(cell.Geometry.DistanceCenter),
                contentWidth = issues.Number(cell.Geometry.ContentWidth),
                contentHeight = issues.Number(cell.Geometry.ContentHeight),
                width = issues.Number(cell.Geometry.Width),
                height = issues.Number(cell.Geometry.Height),
                flags = cell.Geometry.Flags,
            },
        };
    }
    private static TableContentItem ProjectTableContent(CellContent content, bool legacyBlock, bool modernDwg,
        int row, int column, TableIssues issues)
    {
        var format = ProjectTableFormat(content.Format, issues);
        CadValue data = content.CadValue;
        string? contentIssue = null;
        string kind;
        switch (content.ContentType)
        {
            case TableCellContentType.Block:
            case TableCellContentType.Unknown when legacyBlock:
                kind = "block";
                contentIssue = "cell_block_reference_unavailable";
                issues.Add(contentIssue, "ACadSharp exposes the cell block type without its reference.", row, column);
                break;
            case TableCellContentType.Field:
                kind = "field";
                contentIssue = "cell_field_reference_unavailable";
                issues.Add(contentIssue, "ACadSharp exposes the cell field type without its reference or expression.", row, column);
                break;
            case TableCellContentType.Value:
            case TableCellContentType.Unknown when !modernDwg && (data.Value is not null || data.IsEmpty):
                kind = "value";
                break;
            default:
                kind = "unsupported";
                contentIssue = "cell_content_type_unsupported";
                issues.Add(contentIssue, "ACadSharp exposed an unrecognized table cell content type.", row, column);
                break;
        }

        object? value = data.Value switch
        {
            int integer => integer,
            double number => issues.Number(number),
            DateTime date => date.ToString("O", CultureInfo.InvariantCulture),
            IVector point => issues.Point(new XYZ(point[0], point[1], point.Dimension > 2 ? point[2] : 0)),
            CadObject obj => TableHandle(obj),
            _ => null,
        };
        if (kind == "value" && !data.IsEmpty && data.Value is not string && value is null)
        {
            contentIssue = "cell_value_unavailable";
            issues.Add(contentIssue, "ACadSharp did not expose the typed value of a nonempty cell.", row, column);
        }
        string? text = issues.Text(data.Value as string);
        string? formattedText = issues.Text(data.FormattedValue);
        string? displayText = string.IsNullOrEmpty(formattedText) ? text : formattedText;
        string? plainText = displayText is null ? null : issues.Text(PlainTableText(displayText));
        return new(kind, text, plainText, formattedText, data.ValueType.ToString(), value, (int)data.Units, data.Flags,
            issues.Text(data.Format), format, contentIssue);
    }

    private static string PlainTableText(string text)
    {
        var plain = new StringBuilder(text.Length);
        for (int index = 0; index < text.Length; index++)
        {
            char character = text[index];
            if (character is '{' or '}')
                continue;
            if (character != '\\' || index + 1 == text.Length)
            {
                plain.Append(character);
                continue;
            }

            char control = text[index + 1];
            switch (control)
            {
                case '\\':
                case '{':
                case '}':
                    plain.Append(control);
                    index++;
                    break;
                case 'P':
                case 'n':
                    plain.Append('\n');
                    index++;
                    break;
                case '~':
                    plain.Append('\u00a0');
                    index++;
                    break;
                case 'L': case 'l': case 'O': case 'o': case 'K': case 'k':
                    index++;
                    break;
                case 'A': case 'C': case 'c': case 'F': case 'f': case 'H': case 'h':
                case 'p': case 'Q': case 'q': case 'T': case 't': case 'W': case 'w': case 'S':
                    int end = index + 2;
                    while (end < text.Length && text[end] is not (';' or '\\' or '{' or '}'))
                        end++;
                    if (end < text.Length && text[end] == ';')
                    {
                        if (control == 'S')
                        {
                            for (int digit = index + 2; digit < end; digit++)
                                plain.Append(text[digit] is '#' or '^' ? '/' : text[digit]);
                        }
                        index = end;
                        break;
                    }
                    goto default;
                default:
                    plain.Append(character);
                    break;
            }
        }
        return plain.ToString();
    }

    private static TableFormatting? ProjectTableFormat(TableStyle.ContentFormat? format, TableIssues issues)
    {
        if (format is not { HasData: true })
            return null;
        var textStyle = SourceTextStyle(format);
        return new()
        {
            Alignment = TableAlignment(format.Alignment, issues),
            TextHeight = format.TextHeight == 0 ? null : issues.Number(format.TextHeight),
            TextStyle = issues.Text(textStyle?.Name),
            TextStyleHandle = TableHandle(textStyle),
            Font = issues.Text(textStyle?.Filename),
            BigFont = issues.Text(textStyle?.BigFontFilename),
            Rotation = issues.Number(format.Rotation),
            Scale = issues.Number(format.Scale),
            Color = ColorValue(format.Color),
            ValueFormat = issues.Text(format.ValueFormatString),
            ValueDataType = format.ValueDataType,
            ValueUnitType = format.ValueUnitType,
            PropertyFlags = format.PropertyFlags,
            PropertyOverrideFlags = (int)format.PropertyOverrideFlags,
        };
    }

    private static TableFormatting? ProjectTableStyle(TableStyle.CellStyle? style, TableIssues issues, bool modernDwg)
    {
        if (style is null)
            return null;
        var borders = new List<object>();
        AddBorder("top", style.TopBorder);
        AddBorder("right", style.RightBorder);
        AddBorder("bottom", style.BottomBorder);
        AddBorder("left", style.LeftBorder);
        AddBorder("insideHorizontal", style.HorizontalInsideBorder);
        AddBorder("insideVertical", style.VerticalInsideBorder);

        if (!style.HasData && (modernDwg || (style.CellAlignment == 0 && style.TextHeight == 0 &&
            style.BackgroundColor.IsByBlock && style.ContentColor.IsByBlock && !style.IsFillColorOn && borders.Count == 0)))
            return null;
        var format = ProjectTableFormat(style, issues) ?? new();
        bool hasFillColor = modernDwg || style.IsFillColorOn || !style.BackgroundColor.IsByBlock;
        bool? fillEnabled = modernDwg ? (style.IsFillColorOn ? true : null) : style.IsFillColorOn;
        return format with
        {
            Name = issues.Text(style.Name),
            Alignment = TableAlignment(style.Alignment == 0 ? (int)style.CellAlignment : style.Alignment, issues),
            TextHeight = style.TextHeight == 0 ? null : issues.Number(style.TextHeight),
            Color = style.HasData ? ColorValue(style.Color) : ColorValue(style.ContentColor),
            FillEnabled = fillEnabled,
            FillColor = hasFillColor ? ColorValue(style.BackgroundColor) : null,
            Borders = borders.Count == 0 ? null : borders,
            HorizontalMargin = style.HasData ? issues.Number(style.HorizontalMargin) : null,
            VerticalMargin = style.HasData ? issues.Number(style.VerticalMargin) : null,
            BottomMargin = style.HasData ? issues.Number(style.BottomMargin) : null,
            RightMargin = style.HasData ? issues.Number(style.RightMargin) : null,
            MarginOverrideFlags = (int)style.MarginOverrideFlags,
            CellStylePropertyFlags = (int)style.TableCellStylePropertyFlags,
            ContentLayoutFlags = (int)style.ContentLayoutFlags,
        };

        void AddBorder(string edge, TableStyle.CellBorder? border)
        {
            if (border is null || (!border.ApplyBorder && (modernDwg || (!border.IsInvisible && border.Color.IsByBlock &&
                border.LineWeight == LineWeightType.ByBlock))))
                return;
            if (border.PropertyOverrideFlags.HasFlag(TableStyle.BorderPropertyFlags.LineType))
                issues.Add("cell_border_linetype_unavailable", "ACadSharp did not expose the cell border's linetype reference.");
            borders.Add(new
            {
                edge,
                apply = border.ApplyBorder,
                type = (int)border.Type,
                color = ColorValue(border.Color),
                lineWeight = (int)border.LineWeight,
                invisible = border.IsInvisible,
                doubleLineSpacing = issues.Number(border.DoubleLineSpacing),
                propertyOverrideFlags = (int)border.PropertyOverrideFlags,
            });
        }
    }

    private static int? TableAlignment(int alignment, TableIssues issues)
    {
        if (alignment == 0)
            return null;
        if (alignment is >= 1 and <= 9)
            return alignment;
        issues.Add("cell_alignment_unsupported", "ACadSharp returned an unrecognized table alignment code.");
        return null;
    }

    private static int? SourceAlignment(TableStyle.CellStyle? style) => style switch
    {
        { HasData: true, Alignment: >= 1 and <= 9 } => style.Alignment,
        { HasData: true, CellAlignment: >= TableStyle.CellAlignmentType.TopLeft and <= TableStyle.CellAlignmentType.BottomRight } => (int)style.CellAlignment,
        _ => null,
    };

    private static double? SourceTextHeight(TableStyle.CellStyle? style) =>
        style is { HasData: true, TextHeight: > 0 } && double.IsFinite(style.TextHeight) ? style.TextHeight : null;

    private static TextStyle? SourceTextStyle(TableStyle.ContentFormat? format) =>
        format?.TextStyle is { Document: not null, Handle: > 0 } textStyle ? textStyle : null;

    private sealed record TableRange(int TopRow, int LeftColumn, int BottomRow, int RightColumn);

    private sealed record TableContentItem(string Kind, string? Text = null, string? PlainText = null,
        string? FormattedText = null, string? ValueType = null, object? Value = null, int? ValueUnit = null,
        int? ValueFlags = null, string? ValueFormat = null, TableFormatting? Format = null, string? ContentIssue = null);

    private sealed record TableFormatting
    {
        public int? Alignment { get; init; }
        public double? TextHeight { get; init; }
        public string? TextStyle { get; init; }
        public string? TextStyleHandle { get; init; }
        public string? Font { get; init; }
        public string? BigFont { get; init; }
        public double? Rotation { get; init; }
        public double? Scale { get; init; }
        public object? Color { get; init; }
        public string? ValueFormat { get; init; }
        public int? ValueDataType { get; init; }
        public int? ValueUnitType { get; init; }
        public int? PropertyFlags { get; init; }
        public int? PropertyOverrideFlags { get; init; }
        public string? Name { get; init; }
        public bool? FillEnabled { get; init; }
        public object? FillColor { get; init; }
        public List<object>? Borders { get; init; }
        public double? HorizontalMargin { get; init; }
        public double? VerticalMargin { get; init; }
        public double? BottomMargin { get; init; }
        public double? RightMargin { get; init; }
        public int? MarginOverrideFlags { get; init; }
        public int? CellStylePropertyFlags { get; init; }
        public int? ContentLayoutFlags { get; init; }
    }

    private sealed class TableIssues(LossReport report, string handle)
    {
        private const int MaxTableText = 4 * 1024 * 1024;
        private readonly HashSet<string> seen = [];
        private int items;
        private int characters;
        public List<string> Codes { get; } = [];

        public void Add(string code, string message, int? row = null, int? column = null)
        {
            if (!seen.Add(code))
                return;
            Codes.Add(code);
            string location = row is null ? "" : column is null ? $" at row {row}" : $" at row {row}, column {column}";
            report.Add(UnsupportedTableContent, $"{code}{location}: {message}", handle);
        }

        public bool TakeItem()
        {
            if (items < Program.MaxCollectionItems)
            {
                items++;
                return true;
            }
            Add("table_item_limit", "Native table items exceed the worker limit.");
            return false;
        }

        public string? Text(string? value)
        {
            if (value is null)
                return null;
            if (value.Length <= Program.MaxTextLength && value.Length <= MaxTableText - characters)
            {
                characters += value.Length;
                return value;
            }
            Add("table_text_limit", "Native table text exceeds the worker limit.");
            return null;
        }

        public double? Number(double value)
        {
            if (double.IsFinite(value))
                return value;
            Add("table_number_invalid", "ACadSharp returned a nonfinite table value.");
            return null;
        }

        public double? Dimension(double value)
        {
            if (double.IsFinite(value) && value > 0)
                return value;
            Add("table_dimension_invalid", "A row height or column width is missing or nonpositive.");
            return null;
        }

        public double[]? Point(XYZ value)
        {
            if (double.IsFinite(value.X) && double.IsFinite(value.Y) && double.IsFinite(value.Z))
                return [value.X, value.Y, value.Z];
            Add("table_number_invalid", "ACadSharp returned a nonfinite table coordinate.");
            return null;
        }
    }
}
