using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using ACadSharp;
using ACadSharp.IO;

internal static class Program
{
    internal const int Protocol = 1;
    internal const string BackendVersion = "3.8.35";
    internal const int MaxObjects = 1_000_000;
    internal const int MaxCollectionItems = 32_768;
    internal const int MaxTextLength = 65_536;
    private const int MaxRequestBytes = 2_048;
    private const int MaxSourceBytes = 96 * 1024 * 1024;
    private const int MaxResultBytes = 128 * 1024 * 1024;

    internal static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web)
    {
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        PropertyNameCaseInsensitive = false,
        MaxDepth = 16,
    };

    private static int Main(string[] args)
    {
        try
        {
            Encoding.RegisterProvider(CodePagesEncodingProvider.Instance);
            if (args is ["edit-anchor"])
                return EditAnchor();
            if (args.Length != 0)
                throw new InvalidDataException("The CAD worker accepts a JSON request on stdin and no arguments.");

            Request request = ReadRequest<Request>();
            if (request.Protocol != Protocol || request.Format is not ("dwg" or "dxf"))
                throw new InvalidDataException("Invalid protocol version or format.");
            using var source = OpenVerifiedInput(request.Format, request.SourceBytes, request.SourceSha256, out var sourceSha256);
            var losses = new LossReport();
            CadDocument document = ReadDocument(source, request.Format, losses);
            using var output = new FileStream(Path.Combine("out", "result.json"), FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            using var bounded = new BoundedOutput(output, MaxResultBytes);
            using var writer = new Utf8JsonWriter(bounded);
            new CadProjection(losses).Write(writer, document, request.Format, sourceSha256, request.SourceBytes);
            writer.Flush();
            return 0;
        }
        catch (Exception error) when (error is not OutOfMemoryException and not StackOverflowException)
        {
            string message = error.Message.Length <= 512 ? error.Message : error.Message[..512];
            Console.Error.WriteLine($"{error.GetType().Name}: {message}");
            return 1;
        }
    }

    private static int EditAnchor()
    {
        AnchorEditRequest request = ReadRequest<AnchorEditRequest>();
        if (request.Protocol != Protocol || request.Format != "dwg" || request.SourceBytes > AnchorDwgEdit.MaximumBytes)
            throw new InvalidDataException("Unsupported anchor edit source or protocol.");
        using var source = OpenVerifiedInput(request.Format, request.SourceBytes, request.SourceSha256, out var hash);
        AnchorDwgEdit.Run(request, hash, ReadDocument(source, request.Format, new LossReport()));
        return 0;
    }

    private static FileStream OpenVerifiedInput(string format, int bytes, string hash, out string verifiedHash)
    {
        if (bytes is <= 0 or > MaxSourceBytes || hash is not { Length: 64 } || !hash.All(Uri.IsHexDigit))
            throw new InvalidDataException("Invalid source size or SHA-256.");
        RejectReparsePoint("input");
        RejectReparsePoint("out");
        string sourcePath = Path.Combine("input", $"source.{format}");
        RejectReparsePoint(sourcePath);
        var source = new FileStream(sourcePath, FileMode.Open, FileAccess.Read, FileShare.Read);
        try
        {
            if (source.Length != bytes)
                throw new InvalidDataException("Source length differs from the request.");
            verifiedHash = Convert.ToHexStringLower(SHA256.HashData(source));
            if (!string.Equals(hash, verifiedHash, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Source SHA-256 differs from the request.");
            source.Position = 0;
            return source;
        }
        catch
        {
            source.Dispose();
            throw;
        }
    }

    private static T ReadRequest<T>() where T : class
    {
        using Stream input = Console.OpenStandardInput();
        var bytes = new byte[MaxRequestBytes + 1];
        int length = input.ReadAtLeast(bytes, bytes.Length, false);
        if (length is 0 or > MaxRequestBytes)
            throw new InvalidDataException("Request is empty or exceeds the byte limit.");

        return JsonSerializer.Deserialize<T>(bytes.AsSpan(0, length), JsonOptions)
            ?? throw new InvalidDataException("Missing CAD worker request.");
    }

    private static void RejectReparsePoint(string path)
    {
        if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
            throw new InvalidDataException("Reparse points are disallowed within the staged job.");
    }

    internal static CadDocument ReadDocument(Stream source, string format, LossReport losses)
    {
        NotificationEventHandler onNotification = (_, args) =>
        {
            if (args.NotificationType != NotificationType.None)
                losses.AddReaderNotice(args.NotificationType, args.Message);
        };
        if (format == "dwg")
        {
            return DwgReader.Read(source, Configure(new DwgReaderConfiguration()), onNotification);
        }

        return DxfReader.Read(source, Configure(new DxfReaderConfiguration()), onNotification);
    }

    private static T Configure<T>(T settings) where T : CadReaderConfiguration
    {
        settings.Failsafe = true;
        settings.KeepUnknownEntities = true;
        // ACadSharp 3.8.35 still exposes this switch for unprojected proxy graphics.
#pragma warning disable CS0618
        settings.IgnoreProxyGraphics = true;
#pragma warning restore CS0618
        return settings;
    }

    internal static string Handle(ulong value) => value.ToString("X", CultureInfo.InvariantCulture);

    private sealed record Request(int Protocol, string Format, string SourceSha256, int SourceBytes);
}

internal sealed class LossReport
{
    private const int MaxDetails = 4_096;
    private const int MaxMessage = 512;
    private readonly List<Loss> entries = [];
    private readonly Dictionary<ulong, List<ulong>> unresolvedFrozenLayers = [];
    private readonly Dictionary<ulong, ulong> unresolvedBoundaries = [];
    private int unresolvedReferenceCount;
    public IReadOnlyList<Loss> Entries => entries;
    public int Count { get; private set; }

    public IReadOnlyList<ulong> UnresolvedFrozenLayers(ulong viewport) =>
        unresolvedFrozenLayers.TryGetValue(viewport, out var layers) ? layers : [];

    public ulong? UnresolvedBoundary(ulong viewport) =>
        unresolvedBoundaries.TryGetValue(viewport, out ulong boundary) ? boundary : null;

    public void AddReaderNotice(NotificationType type, string? message)
    {
        string code = $"reader_{type.ToString().ToLowerInvariant()}";
        // ACadSharp 3.8.35 reports unresolved references here before it discards them
        // from the public Viewport object. Both handles in these warnings are decimal.
        const string separator = " not found for viewport ";
        if (type == NotificationType.Warning && message is not null)
        {
            const string frozen = "Frozen layer ";
            const string boundary = "Boundary ";
            bool isFrozen = message.StartsWith(frozen, StringComparison.Ordinal);
            int separatorAt = message.IndexOf(separator, StringComparison.Ordinal);
            int referenceAt = isFrozen ? frozen.Length : boundary.Length;
            if ((isFrozen || message.StartsWith(boundary, StringComparison.Ordinal)) &&
                separatorAt > referenceAt &&
                ulong.TryParse(message.AsSpan(referenceAt, separatorAt - referenceAt), NumberStyles.None, CultureInfo.InvariantCulture, out ulong reference) &&
                ulong.TryParse(message.AsSpan(separatorAt + separator.Length), NumberStyles.None, CultureInfo.InvariantCulture, out ulong viewport))
            {
                if (++unresolvedReferenceCount > Program.MaxObjects)
                    throw new InvalidDataException("Unresolved viewport references exceed the item limit.");
                if (isFrozen)
                {
                    if (!unresolvedFrozenLayers.TryGetValue(viewport, out var layers))
                        unresolvedFrozenLayers.Add(viewport, layers = []);
                    if (layers.Count == Program.MaxCollectionItems)
                        throw new InvalidDataException("Unresolved frozen-layer references exceed the viewport item limit.");
                    layers.Add(reference);
                }
                else
                {
                    unresolvedBoundaries[viewport] = reference;
                }
                Add(code, message, Program.Handle(viewport));
                return;
            }
        }
        Add(code, message);
    }

    public void Add(string code, string? message, string? handle = null)
    {
        Count++;
        if (entries.Count < MaxDetails)
        {
            message ??= "No details returned by the reader.";
            entries.Add(new Loss(code, message.Length <= MaxMessage ? message : message[..MaxMessage], handle));
        }
    }

    public sealed record Loss(string Code, string Message, string? Handle);
}

internal sealed class BoundedOutput(Stream inner, long limit) : Stream
{
    public override bool CanRead => false;
    public override bool CanSeek => false;
    public override bool CanWrite => true;
    public override long Length => inner.Length;
    public override long Position { get => inner.Position; set => throw new NotSupportedException(); }

    public override void Flush() => inner.Flush();
    public override int Read(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
    public override void SetLength(long value) => throw new NotSupportedException();
    public override void Write(byte[] buffer, int offset, int count) => Write(buffer.AsSpan(offset, count));

    public override void Write(ReadOnlySpan<byte> buffer)
    {
        if (buffer.Length > limit - inner.Position)
            throw new IOException("The CAD result exceeds the byte limit.");
        inner.Write(buffer);
    }
}
