using System.Text.Json;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.Web;

public static class JsonInput
{
    public static async Task<JsonObject> ReadAsync(HttpRequest request, params string[] fields)
    {
        if (!request.HasJsonContentType()) throw new ClientFault("JSON_REQUIRED", 415);
        using var doc = await JsonDocument.ParseAsync(request.Body, new JsonDocumentOptions { MaxDepth = 32 }, request.HttpContext.RequestAborted);
        if (doc.RootElement.ValueKind != JsonValueKind.Object) throw new ClientFault("JSON_OBJECT_REQUIRED");
        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var prop in doc.RootElement.EnumerateObject())
            if (!names.Add(prop.Name) || !fields.Contains(prop.Name, StringComparer.Ordinal)) throw new ClientFault("JSON_FIELD_INVALID");
        return JsonNode.Parse(doc.RootElement.GetRawText())!.AsObject();
    }
    public static string Text(this JsonObject obj, string name, int max = 256, bool optional = false)
    {
        if (obj[name] is null && optional) return "";
        if (obj[name] is not JsonValue v || !v.TryGetValue<string>(out var text) || text.Length > max || (!optional && text.Length == 0))
            throw new ClientFault("INVALID_" + name.ToUpperInvariant());
        return text;
    }
    public static bool Flag(this JsonObject obj, string name, bool fallback = false)
    {
        if (!obj.ContainsKey(name)) return fallback;
        if (obj[name] is JsonValue value && value.TryGetValue<bool>(out bool flag)) return flag;
        throw new ClientFault("INVALID_" + name.ToUpperInvariant());
    }
}
