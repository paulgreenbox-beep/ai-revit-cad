using System.Buffers.Binary;
using ACadSharp.Entities;

internal sealed partial class CadProjection
{
    private const int MaxOleBitmapBytes = 2 * 1024 * 1024;
    private const int MaxOlePreviewPixels = 384 * 384;
    private const int MaxOleDrawingPixels = 8 * MaxOlePreviewPixels;
    private const uint EndOfChain = 0xfffffffe;
    private int olePreviewPixels;

    private object? OleBitmapGeometry(Ole2Frame frame, string handle)
    {
        if (frame.IsInvisible)
            return new { };
        var upperLeft = frame.UpperLeftCorner;
        var lowerRight = frame.LowerRightCorner;
        if (!double.IsFinite(upperLeft.X) || !double.IsFinite(upperLeft.Y) || !double.IsFinite(upperLeft.Z) ||
            !double.IsFinite(lowerRight.X) || !double.IsFinite(lowerRight.Y) || !double.IsFinite(lowerRight.Z) ||
            upperLeft.X >= lowerRight.X || upperLeft.Y <= lowerRight.Y || upperLeft.Z != lowerRight.Z)
        {
            losses.Add("ole_bitmap_frame_unsupported", "OLE bitmap requires an axis-aligned visible planar frame.", handle);
            return null;
        }
        if (frame.OleObjectType == OleObjectType.Link || olePreviewPixels >= MaxOleDrawingPixels ||
            frame.BinaryData is not { Length: >= 640 and <= MaxOleBitmapBytes } data ||
            !TryReadOleContents(data, out var contents) || !TryReadBitmap(contents, out var width, out var height, out var rgba))
        {
            losses.Add("ole_bitmap_unsupported", "OLE preview requires a bounded embedded, uncompressed 32-bit bitmap CONTENTS stream.", handle);
            return null;
        }
        if (width * height > MaxOleDrawingPixels - olePreviewPixels)
        {
            losses.Add("ole_bitmap_preview_limit", "The OLE bitmap drawing preview budget has been reached.", handle);
            return null;
        }
        olePreviewPixels += width * height;
        return new
        {
            lowerLeft = Point(upperLeft.X, lowerRight.Y, lowerRight.Z),
            upperRight = Point(lowerRight.X, upperLeft.Y, upperLeft.Z),
            width, height, rgba,
        };
    }

    private static bool TryReadOleContents(byte[] ole, out byte[] contents)
    {
        contents = [];
        // CAD's OLE2FRAME places the compound file after its own 128-byte header.
        const int compoundOffset = 128;
        const int sectorSize = 512;
        ReadOnlySpan<byte> body = ole.AsSpan(compoundOffset);
        if (!body.StartsWith(new byte[] { 0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1 }) ||
            U16(body, 26) != 3 || U16(body, 28) != 0xfffe || U16(body, 30) != 9 ||
            U32(body, 72) != 0 || U32(body, 56) != 4096)
            return false;

        int sectorCount = body.Length / sectorSize - 1;
        uint fatCount = U32(body, 44);
        if (fatCount is < 1 or > 109 || fatCount > sectorCount)
            return false;
        var fat = new uint[checked((int)fatCount * (sectorSize / 4))];
        var seenFat = new HashSet<uint>();
        for (int page = 0; page < fatCount; page++)
        {
            uint sector = U32(body, 76 + page * 4);
            if (sector >= sectorCount || !seenFat.Add(sector))
                return false;
            ReadOnlySpan<byte> block = body.Slice((checked((int)sector) + 1) * sectorSize, sectorSize);
            for (var offset = 0; offset < sectorSize; offset += 4)
                fat[page * (sectorSize / 4) + offset / 4] = U32(block, offset);
        }

        const string streamName = "C\0O\0N\0T\0E\0N\0T\0S\0\0\0";
        var seenDirectory = new HashSet<uint>();
        uint start = EndOfChain;
        int length = 0;
        for (uint directory = U32(body, 48); directory != EndOfChain; directory = fat[directory])
        {
            if (directory >= sectorCount || directory >= fat.Length || !seenDirectory.Add(directory))
                return false;
            ReadOnlySpan<byte> block = body.Slice((checked((int)directory) + 1) * sectorSize, sectorSize);
            for (int offset = 0; offset < sectorSize; offset += 128)
            {
                var node = block.Slice(offset, 128);
                if (node[66] != 2 || U16(node, 64) != streamName.Length ||
                    !node[..streamName.Length].SequenceEqual("C\0O\0N\0T\0E\0N\0T\0S\0\0\0"u8))
                    continue;
                ulong size = BinaryPrimitives.ReadUInt64LittleEndian(node[120..]);
                if (length != 0 || size < 4096 || size > (ulong)body.Length)
                    return false;
                start = U32(node, 116);
                length = (int)size;
            }
        }
        if (length == 0)
            return false;

        var bytes = new byte[length];
        var seenData = new HashSet<uint>();
        int position = 0;
        while (position < bytes.Length)
        {
            if (start >= sectorCount || start >= fat.Length || seenDirectory.Contains(start) ||
                seenFat.Contains(start) || !seenData.Add(start))
                return false;
            int take = Math.Min(bytes.Length - position, sectorSize);
            body.Slice((checked((int)start) + 1) * sectorSize, take).CopyTo(bytes.AsSpan(position));
            start = fat[start];
            position += take;
        }
        if (start != EndOfChain)
            return false;
        contents = bytes;
        return true;
    }

    private static bool TryReadBitmap(ReadOnlySpan<byte> bmp, out int width, out int height, out byte[] rgba)
    {
        width = height = 0;
        rgba = [];
        if (bmp.Length < 54 || !bmp.StartsWith("BM"u8) || U32(bmp, 14) != 40 ||
            U16(bmp, 26) != 1 || U16(bmp, 28) != 32 || U32(bmp, 30) != 0)
            return false;
        int sourceWidth = BinaryPrimitives.ReadInt32LittleEndian(bmp[18..]);
        int signedHeight = BinaryPrimitives.ReadInt32LittleEndian(bmp[22..]);
        uint start = U32(bmp, 10), size = U32(bmp, 2);
        if (sourceWidth is <= 0 or > 4096 || signedHeight is < -4096 or 0 or > 4096 ||
            start < 54 || size > bmp.Length)
            return false;
        int sourceHeight = Math.Abs(signedHeight);
        if ((long)start + (long)sourceWidth * sourceHeight * 4 > size)
            return false;

        double scale = Math.Min(1, 384.0 / Math.Max(sourceWidth, sourceHeight));
        width = Math.Max(1, (int)Math.Round(sourceWidth * scale));
        height = Math.Max(1, (int)Math.Round(sourceHeight * scale));
        rgba = new byte[width * height * 4];
        for (var y = 0; y < height; y++)
        {
            int firstRow = y * sourceHeight / height, lastRow = (y + 1) * sourceHeight / height;
            for (var x = 0; x < width; x++)
            {
                int firstColumn = x * sourceWidth / width, lastColumn = (x + 1) * sourceWidth / width;
                int red = 0, green = 0, blue = 0;
                for (int sourceY = firstRow; sourceY < lastRow; sourceY++)
                {
                    int row = signedHeight > 0 ? sourceHeight - 1 - sourceY : sourceY;
                    int offset = (int)start + (row * sourceWidth + firstColumn) * 4;
                    for (int sourceX = firstColumn; sourceX < lastColumn; sourceX++, offset += 4)
                    {
                        blue += bmp[offset];
                        green += bmp[offset + 1];
                        red += bmp[offset + 2];
                    }
                }
                int count = (lastRow - firstRow) * (lastColumn - firstColumn);
                int output = (y * width + x) * 4;
                rgba[output] = (byte)(red / count);
                rgba[output + 1] = (byte)(green / count);
                rgba[output + 2] = (byte)(blue / count);
                rgba[output + 3] = 255;
            }
        }
        return true;
    }

    private static uint U32(ReadOnlySpan<byte> bytes, int index) => BinaryPrimitives.ReadUInt32LittleEndian(bytes[index..]);
    private static ushort U16(ReadOnlySpan<byte> bytes, int index) => BinaryPrimitives.ReadUInt16LittleEndian(bytes[index..]);
}
