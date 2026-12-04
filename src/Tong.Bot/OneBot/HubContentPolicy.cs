using System.Globalization;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

internal sealed class HubContentException(string code) : Exception(code)
{
    public string Code { get; } = code;
}

/// <summary>Display logs are redacted; protocol events are either preserved or explicitly rejected.</summary>
internal sealed class HubContentPolicy(int maxBytes, ClientSettings? settings, IOneBotConnectionStore? store = null)
{
    // Short configured values can be ordinary words/brand names. Only longer values are
    // eligible for free-text substring matching; keyed/credential-marker rules apply at any length.
    private const int MinimumSubstringSecretLength = 16;
    private readonly string[] substringSecrets = new[] { settings?.SignToken, settings?.OneBotToken, settings?.HttpEventSecret }
        .Where(x => x is { Length: >= MinimumSubstringSecretLength }).Select(x => x!)
        .Distinct(StringComparer.Ordinal).OrderByDescending(x => x.Length).ToArray();
    private static readonly Regex CredentialText = new(
        "(?i)(?:bearer\\s+[^\\s,;\\\"<>]+|(?:access[_-]?token|refresh[_-]?token|sign[_-]?token|onebot[_-]?token|token|password|passwd|secret|authorization|cookie|ticket|pskey|skey|a1key|d2key)\\s*[=:]\\s*(?:\\\"[^\\\"]*\\\"|'[^']*'|[^\\s,;&]+))",
        RegexOptions.CultureInvariant | RegexOptions.NonBacktracking, TimeSpan.FromMilliseconds(100));
    private static readonly Regex EmbeddedBytes = new("(?i)(?:base64://[a-z0-9+/=]+|data:[^,\\s]{1,100};base64,[a-z0-9+/=]+)",
        RegexOptions.CultureInvariant | RegexOptions.NonBacktracking, TimeSpan.FromMilliseconds(100));

    private static bool Sensitive(string key)
    {
        string k = string.Concat(key.Where(char.IsLetterOrDigit)).ToLowerInvariant();
        return k is "authorization" or "cookie" or "setcookie" or "credentials" or "tickets" or "ticket" or "keystore" or
            "a1" or "a1key" or "a2" or "a2key" or "d2" or "d2key" or "tgt" or "tgtgt" or "tgtgtkey" or "skey" or "pskey" or "sessionkey" or
            "nopicsig" or "ksid" or "superkey" or "stkey" or "stweb" or "st" or "wtsessionticket" or "wtsessionticketkey" or "randomkey" or
            "privatekey" or "passwordhash" or "qrcode" or "qrimage" or "qrurl" or "rawpacket" or "packetbody" ||
            k.EndsWith("token", StringComparison.Ordinal) || k.EndsWith("secret", StringComparison.Ordinal) ||
            k.EndsWith("password", StringComparison.Ordinal) || k.EndsWith("passwd", StringComparison.Ordinal);
    }
    private IEnumerable<string> Secrets() => substringSecrets.Concat(store?.Snapshot().SelectMany(x => new[] { x.AccessToken, x.HttpSecret })
        .Where(x => x is { Length: >= MinimumSubstringSecretLength }) ?? []).Distinct(StringComparer.Ordinal).OrderByDescending(x => x.Length);
    private bool ContainsSecret(string value) => Secrets().Any(x => value.Contains(x, StringComparison.Ordinal));

    public string Text(string value, int limit = 4096)
    {
        // Avoid allocating/regex-scanning an attacker-controlled unbounded string.
        if (value.Length > 64 * 1024) return "[oversize text omitted]";
        foreach (string secret in Secrets()) value = value.Replace(secret, "[redacted]", StringComparison.Ordinal);
        try
        {
            value = CredentialText.Replace(value, "[credential redacted]");
            value = EmbeddedBytes.Replace(value, "[binary omitted]");
        }
        catch (RegexMatchTimeoutException) { return "[unsafe text omitted]"; }
        var output = new StringBuilder(Math.Min(value.Length, limit));
        foreach (char c in value)
        {
            if (output.Length >= limit) { output.Append('…'); break; }
            // Escape C0/C1, DEL and Unicode format controls (including bidi overrides).
            // JSON escaping alone does not stop a terminal from acting on them after deserialization.
            if (char.IsControl(c) || char.GetUnicodeCategory(c) == UnicodeCategory.Format)
                output.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
            else output.Append(c);
        }
        return output.ToString();
    }

    public JsonNode Diagnostic(JsonNode data)
    {
        ValidateShape(data, false);
        return Redact(data, 0)!;
    }
    public JsonObject Business(JsonObject data)
    {
        ValidateShape(data, true);
        return (JsonObject)data.DeepClone();
    }
    private void ValidateShape(JsonNode node, bool business)
    {
        long bytes = 0;
        int nodes = 0;
        void AddText(string value)
        {
            // Every UTF-16 char consumes at least one JSON byte except surrogate pairs; use a conservative preflight.
            if (value.Length > maxBytes || (bytes += Encoding.UTF8.GetByteCount(value)) > maxBytes)
                throw new HubContentException("event_too_large");
            if (business && ContainsSecret(value)) throw new HubContentException("sensitive_event");
        }
        void Visit(JsonNode? value, int depth)
        {
            if (depth > 32 || ++nodes > 8192) throw new HubContentException("event_too_complex");
            if ((bytes += 8) > maxBytes) throw new HubContentException("event_too_large");
            if (value is JsonObject obj)
            {
                foreach (var pair in obj)
                {
                    AddText(pair.Key);
                    if (business && Sensitive(pair.Key)) throw new HubContentException("sensitive_event");
                    Visit(pair.Value, depth + 1);
                }
            }
            else if (value is JsonArray array) foreach (var item in array) Visit(item, depth + 1);
            else if (value is JsonValue scalar)
            {
                if (scalar.TryGetValue<string>(out var text)) AddText(text);
                else if (scalar.GetValueKind() is System.Text.Json.JsonValueKind.Object or System.Text.Json.JsonValueKind.Array)
                    throw new HubContentException("unsupported_event_value");
            }
        }
        Visit(node, 0);
    }
    private JsonNode? Redact(JsonNode? node, int depth)
    {
        if (node is JsonObject obj)
        {
            var output = new JsonObject();
            foreach (var pair in obj)
            {
                string key = Text(pair.Key, 128);
                if (output.ContainsKey(key)) throw new HubContentException("ambiguous_sanitized_key");
                output[key] = Sensitive(pair.Key) ? JsonValue.Create("[redacted]") : Redact(pair.Value, depth + 1);
            }
            return output;
        }
        if (node is JsonArray array) return new JsonArray(array.Select(x => Redact(x, depth + 1)).ToArray());
        if (node is JsonValue value && value.TryGetValue<string>(out var text)) return JsonValue.Create(Text(text));
        return node?.DeepClone();
    }
}
