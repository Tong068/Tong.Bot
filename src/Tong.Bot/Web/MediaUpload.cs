using Tong.Bot.Domain;

namespace Tong.Bot.Web;

public static class MediaUpload
{
    public const int Limit = 512 * 1024;
    public static async Task<IResult> Handle(HttpContext ctx)
    {
        if (!ctx.Request.HasFormContentType) throw new ClientFault("MULTIPART_REQUIRED", 415);
        var form = await ctx.Request.ReadFormAsync(ctx.RequestAborted);
        if (form.Files.Count != 1 || form.Files[0].Name != "file" || form.Keys.Count != 0) throw new ClientFault("UPLOAD_INVALID");
        var file = form.Files[0];
        if (file.Length is < 12 or > Limit) throw new ClientFault("UPLOAD_SIZE_INVALID", 413);
        using var stream = new MemoryStream((int)file.Length);
        await file.CopyToAsync(stream, ctx.RequestAborted);
        byte[] bytes = stream.ToArray();
        string? type = DetectImage(bytes);
        if (type is null) throw new ClientFault("IMAGE_TYPE_UNSUPPORTED", 415);
        // No server file paths or browser filenames enter the protocol. Uploading never sends to QQ.
        return Results.Json(new { file = "base64://" + Convert.ToBase64String(bytes), size = bytes.Length, mediaType = type });
    }
    public static string? DetectImage(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length < 12) return null;
        if (bytes[..8].SequenceEqual(new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 })) return "image/png";
        if (bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff) return "image/jpeg";
        if (bytes[..6].SequenceEqual("GIF87a"u8) || bytes[..6].SequenceEqual("GIF89a"u8)) return "image/gif";
        if (bytes[..4].SequenceEqual("RIFF"u8) && bytes[8..12].SequenceEqual("WEBP"u8)) return "image/webp";
        return null;
    }
}
