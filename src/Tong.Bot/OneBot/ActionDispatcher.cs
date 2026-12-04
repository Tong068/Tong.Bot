using System.Globalization;
using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

public sealed class ActionDispatcher(IRuntimeManager runtime, IEventSink events) : IActionDispatcher
{
    public TimeSpan ActionTimeout { get; init; } = TimeSpan.FromSeconds(30);
    private static readonly Dictionary<string, string[]> Parameters = new(StringComparer.Ordinal)
    {
        ["get_login_info"] = [], ["get_status"] = [], ["get_version_info"] = [],
        ["get_friend_list"] = [], ["get_group_list"] = [],
        ["get_group_info"] = ["group_id", "no_cache"],
        ["get_group_member_list"] = ["group_id"],
        ["get_group_member_info"] = ["group_id", "user_id", "no_cache"],
        ["send_private_msg"] = ["user_id", "message", "auto_escape"],
        ["send_group_msg"] = ["group_id", "message", "auto_escape"],
        ["send_msg"] = ["message_type", "user_id", "group_id", "message", "auto_escape"]
    };
    public IReadOnlyList<ActionDescriptor> Catalog => OneBotCatalog.Create();

    public async Task<JsonObject> DispatchAsync(string instanceId, string action, JsonObject parameters,
        JsonNode? echo = null, CancellationToken ct = default)
    {
        long started = Stopwatch.GetTimestamp();
        var result = await ExecuteAsync(instanceId, action, parameters, echo, ct);
        events.Publish("activity", instanceId, new JsonObject
        {
            ["action"] = Parameters.ContainsKey(action) ? action : "unsupported",
            ["retcode"] = result["retcode"]!.GetValue<int>(),
            ["duration"] = (long)Stopwatch.GetElapsedTime(started).TotalMilliseconds,
            ["duration_ms"] = (long)Stopwatch.GetElapsedTime(started).TotalMilliseconds
        });
        return result;
    }

    private async Task<JsonObject> ExecuteAsync(string instanceId, string action, JsonObject parameters,
        JsonNode? echo, CancellationToken ct)
    {
        bool invoked = false;
        bool sending = action.StartsWith("send_", StringComparison.Ordinal);
        try
        {
            if (string.IsNullOrWhiteSpace(instanceId)) throw new ClientFault("invalid_instance_id");
            if (!Parameters.TryGetValue(action, out var allowed)) return Failure(1404, "unsupported", echo);
            ProtocolValue.Only(parameters, allowed);
            var normalized = Normalize(action, parameters);
            ct.ThrowIfCancellationRequested();
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
            deadline.CancelAfter(ActionTimeout);
            invoked = true;
            // Even runtimes that fail to observe cancellation cannot hold a caller forever.
            var invocation = runtime.InvokeAsync(instanceId, action, normalized, deadline.Token);
            JsonNode? data;
            try { data = await invocation.WaitAsync(deadline.Token); }
            catch
            {
                _ = invocation.ContinueWith(t => { _ = t.Exception; }, CancellationToken.None,
                    TaskContinuationOptions.OnlyOnFaulted | TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
                throw;
            }
            if (sending && (data is not JsonObject obj || !ProtocolValue.TryInteger(obj["message_id"], out long messageId)
                || messageId is < int.MinValue or > int.MaxValue))
                return Failure(1500, "invalid_runtime_result_outcome_unknown", echo);
            if (data is null) return Failure(1500, sending ? "outcome_unknown" : "invalid_runtime_result", echo);
            return new JsonObject { ["status"] = "ok", ["retcode"] = 0, ["data"] = data.DeepClone(), ["echo"] = echo?.DeepClone() };
        }
        catch (ClientFault fault)
        {
            int code = (fault.Code != "unsupported_field" && fault.Code.Contains("unsupported", StringComparison.OrdinalIgnoreCase)) || fault.Status == 501 ? 1404 :
                fault.Status == 404 ? 1404 : fault.Status is >= 400 and < 500 ? 1400 : 1500;
            string reason = code == 1404 && (fault.Status == 501 || fault.Code.Contains("unsupported", StringComparison.OrdinalIgnoreCase)) ? "unsupported" : fault.Code;
            if (invoked && sending && code == 1500) reason = "runtime_error_outcome_unknown";
            return Failure(code, reason, echo);
        }
        catch (Exception e) when (e is NotSupportedException or NotImplementedException)
        { return Failure(1404, "unsupported", echo); }
        catch (Exception e) when (e is OperationCanceledException or TimeoutException)
        {
            string reason = invoked && sending ? "timeout_or_cancelled_outcome_unknown" : invoked ? "runtime_timeout_or_cancelled" : "cancelled_before_dispatch";
            events.Publish("onebot.action.error", instanceId, new JsonObject { ["action"] = action, ["code"] = reason });
            return Failure(1504, reason, echo);
        }
        catch (Exception)
        {
            // Exception messages can contain transport credentials. Only stable codes cross this boundary.
            string reason = invoked && sending ? "runtime_error_outcome_unknown" : "runtime_error";
            events.Publish("onebot.action.error", instanceId, new JsonObject { ["action"] = action, ["code"] = reason });
            return Failure(1500, reason, echo);
        }
    }

    private static JsonObject Normalize(string action, JsonObject input)
    {
        var p = (JsonObject)input.DeepClone();
        if (action is "get_group_info" or "get_group_member_list" or "get_group_member_info")
            p["group_id"] = ProtocolValue.PositiveId(input["group_id"]);
        if (action == "get_group_member_info") p["user_id"] = ProtocolValue.PositiveId(input["user_id"]);
        if (input.ContainsKey("no_cache")) p["no_cache"] = ProtocolValue.Boolean(input["no_cache"]);
        if (!action.StartsWith("send_", StringComparison.Ordinal)) return p;
        string type = action == "send_private_msg" ? "private" : action == "send_group_msg" ? "group" :
            input.ContainsKey("message_type") ? ProtocolValue.String(input["message_type"]) :
            input.ContainsKey("user_id") && !input.ContainsKey("group_id") ? "private" :
            input.ContainsKey("group_id") && !input.ContainsKey("user_id") ? "group" : throw new ClientFault("ambiguous_message_target");
        if (type is not ("private" or "group")) throw new ClientFault("invalid_message_type");
        string id = type == "private" ? "user_id" : "group_id";
        string otherId = type == "private" ? "group_id" : "user_id";
        if (input.ContainsKey(otherId)) throw new ClientFault("conflicting_message_target");
        p[id] = ProtocolValue.PositiveId(input[id]);
        if (action == "send_msg") p["message_type"] = type;
        bool escape = input.ContainsKey("auto_escape") && ProtocolValue.Boolean(input["auto_escape"]);
        p["message"] = OneBotMessage.Normalize(input["message"], escape);
        // CQ parsing was performed exactly once; runtime always receives an array of validated segments.
        p.Remove("auto_escape");
        return p;
    }

    public static JsonObject Failure(int retcode, string code, JsonNode? echo = null) => new()
    { ["status"] = "failed", ["retcode"] = retcode, ["data"] = null, ["message"] = code, ["wording"] = code, ["echo"] = echo?.DeepClone() };
}

internal static class ProtocolValue
{
    public static void Only(JsonObject obj, params string[] allowed)
    {
        if (obj.Any(p => !allowed.Contains(p.Key, StringComparer.Ordinal))) throw new ClientFault("unsupported_field");
    }
    public static string String(JsonNode? node) => node is JsonValue value && value.TryGetValue<string>(out var s)
        ? s : throw new ClientFault("expected_string");
    public static bool TryInteger(JsonNode? node, out long number)
    {
        number = 0;
        if (node is not JsonValue value) return false;
        if (value.TryGetValue<long>(out number)) return true;
        // JsonValue.Create(int) doesn't support TryGetValue<long>.
        if (value.TryGetValue<int>(out var i)) { number = i; return true; }
        return value.TryGetValue<string>(out var s) && s.Length > 0 && s.All(c => c is >= '0' and <= '9') &&
            long.TryParse(s, NumberStyles.None, CultureInfo.InvariantCulture, out number);
    }
    public static long PositiveId(JsonNode? node) => TryInteger(node, out long n) && n > 0
        ? n : throw new ClientFault("invalid_id");
    public static bool Boolean(JsonNode? node)
    {
        if (node is JsonValue value && value.TryGetValue<bool>(out bool b)) return b;
        if (TryInteger(node, out var n) && n is 0 or 1) return n == 1;
        return String(node) switch
        {
            "true" or "yes" => true, "false" or "no" => false,
            _ => throw new ClientFault("invalid_boolean")
        };
    }
    public static JsonObject ParseObject(ReadOnlySpan<byte> utf8)
    {
        using var doc = JsonDocument.Parse(utf8.ToArray(), new JsonDocumentOptions { MaxDepth = 32 });
        CheckDuplicateKeys(doc.RootElement);
        return JsonNode.Parse(doc.RootElement.GetRawText()) as JsonObject ?? throw new ClientFault("expected_object");
    }
    private static void CheckDuplicateKeys(JsonElement node)
    {
        if (node.ValueKind == JsonValueKind.Object)
        {
            var keys = new HashSet<string>(StringComparer.Ordinal);
            foreach (var prop in node.EnumerateObject())
            {
                if (!keys.Add(prop.Name)) throw new ClientFault("duplicate_field");
                CheckDuplicateKeys(prop.Value);
            }
        }
        else if (node.ValueKind == JsonValueKind.Array)
            foreach (var item in node.EnumerateArray()) CheckDuplicateKeys(item);
    }
}

public static class OneBotMessage
{
    public const int MaxCharacters = 65536;
    public const int MaxSegments = 100;
    public const int MaxTextBytes = 32768;
    public const int MaxImageBytes = 512 * 1024;
    public const int MaxWireCharacters = 900 * 1024;
    public static JsonArray Normalize(JsonNode? input, bool autoEscape = false)
    {
        JsonArray result;
        if (input is JsonValue value && value.TryGetValue<string>(out var text))
        {
            if (text.Length > MaxWireCharacters) throw new ClientFault("message_too_large");
            result = autoEscape ? new JsonArray(Segment("text", "text", text)) : ParseCq(text);
        }
        else
        {
            if (autoEscape) throw new ClientFault("auto_escape_requires_string");
            result = input switch
            {
                JsonObject segment => new JsonArray(segment.DeepClone()),
                JsonArray segments => (JsonArray)segments.DeepClone(),
                _ => throw new ClientFault("invalid_message")
            };
        }
        if (result.Count is 0 or > MaxSegments || result.ToJsonString().Length > MaxWireCharacters)
            throw new ClientFault("invalid_message_size");
        int textBytes = 0;
        foreach (var item in result)
        {
            if (item is not JsonObject segment) throw new ClientFault("invalid_segment");
            ProtocolValue.Only(segment, "type", "data");
            string type = ProtocolValue.String(segment["type"]);
            if (segment["data"] is not JsonObject data) throw new ClientFault("invalid_segment_data");
            switch (type)
            {
                case "text":
                    ProtocolValue.Only(data, "text");
                    var segmentText = ProtocolValue.String(data["text"]);
                    if (segmentText.Length == 0 || segmentText.Length > MaxCharacters) throw new ClientFault("invalid_text");
                    textBytes += Encoding.UTF8.GetByteCount(segmentText);
                    if (textBytes > MaxTextBytes) throw new ClientFault("message_too_large");
                    break;
                case "at":
                    ProtocolValue.Only(data, "qq");
                    if (data["qq"] is JsonValue v && v.TryGetValue<string>(out var qq) && qq == "all") break;
                    data["qq"] = ProtocolValue.PositiveId(data["qq"]).ToString(CultureInfo.InvariantCulture);
                    break;
                case "face":
                    ProtocolValue.Only(data, "id");
                    if (!ProtocolValue.TryInteger(data["id"], out var face) || face is < 0 or > 65535)
                        throw new ClientFault("invalid_face");
                    data["id"] = face.ToString(CultureInfo.InvariantCulture);
                    break;
                case "image":
                    ProtocolValue.Only(data, "file");
                    ValidateImage(ProtocolValue.String(data["file"]));
                    break;
                case "reply":
                    ProtocolValue.Only(data, "id");
                    string replyId = data["id"] is JsonValue idValue && idValue.TryGetValue<string>(out var idText)
                        ? idText : data["id"]?.ToJsonString() ?? "";
                    string digits = replyId.StartsWith('-') ? replyId[1..] : replyId;
                    if (digits.Length == 0 || !digits.All(c => c is >= '0' and <= '9') ||
                        !int.TryParse(replyId, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out int parsedId))
                        throw new ClientFault("invalid_reply_id");
                    data["id"] = parsedId.ToString(CultureInfo.InvariantCulture);
                    break;
                default: throw new ClientFault("unsupported_message_segment", 501);
            }
        }
        return result;
    }
    public static void ValidateImage(string file)
    {
        if (!file.StartsWith("base64://", StringComparison.Ordinal)) throw new ClientFault("unsupported_image_source", 501);
        ReadOnlySpan<char> encoded = file.AsSpan(9);
        if (encoded.Length == 0 || encoded.Length > 4 * ((MaxImageBytes + 2) / 3) || encoded.Length % 4 != 0)
            throw new ClientFault("invalid_image_size");
        foreach (char c in encoded)
            if (!(c is >= 'A' and <= 'Z' or >= 'a' and <= 'z' or >= '0' and <= '9' or '+' or '/' or '='))
                throw new ClientFault("invalid_image_base64");
        byte[] bytes = new byte[encoded.Length / 4 * 3];
        if (!Convert.TryFromBase64Chars(encoded, bytes, out int length) || length > MaxImageBytes ||
            !Convert.ToBase64String(bytes, 0, length).AsSpan().SequenceEqual(encoded)) throw new ClientFault("invalid_image_base64");
        var content = bytes.AsSpan(0, length);
        bool png = length >= 24 && content[..8].SequenceEqual(new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 }) && content.Slice(12, 4).SequenceEqual("IHDR"u8);
        bool jpeg = length >= 4 && content[0] == 0xff && content[1] == 0xd8 && content[2] == 0xff && content[^2] == 0xff && content[^1] == 0xd9;
        bool gif = length >= 13 && (content[..6].SequenceEqual("GIF87a"u8) || content[..6].SequenceEqual("GIF89a"u8));
        bool webp = length >= 20 && content[..4].SequenceEqual("RIFF"u8) && content.Slice(8, 4).SequenceEqual("WEBP"u8) &&
            (content.Slice(12, 4).SequenceEqual("VP8 "u8) || content.Slice(12, 4).SequenceEqual("VP8L"u8) || content.Slice(12, 4).SequenceEqual("VP8X"u8));
        if (!(png || jpeg || gif || webp)) throw new ClientFault("unsupported_image_format", 501);
    }
    private static JsonObject Segment(string type, string key, string value) => new()
        { ["type"] = type, ["data"] = new JsonObject { [key] = value } };
    private static string Decode(string text, bool parameter) => (parameter ? text.Replace("&#44;", ",", StringComparison.Ordinal) : text)
        .Replace("&#91;", "[", StringComparison.Ordinal).Replace("&#93;", "]", StringComparison.Ordinal).Replace("&amp;", "&", StringComparison.Ordinal);
    private static JsonArray ParseCq(string text)
    {
        var result = new JsonArray();
        int offset = 0;
        while (offset < text.Length)
        {
            if (result.Count >= MaxSegments) throw new ClientFault("invalid_message_size");
            int start = text.IndexOf("[CQ:", offset, StringComparison.Ordinal);
            if (start < 0) { result.Add(Segment("text", "text", Decode(text[offset..], false))); break; }
            if (start > offset) result.Add(Segment("text", "text", Decode(text[offset..start], false)));
            int end = text.IndexOf(']', start);
            if (end < 0) throw new ClientFault("malformed_cq");
            var fields = text[(start + 4)..end].Split(',');
            if (fields[0] is not ("at" or "face" or "image" or "reply")) throw new ClientFault("unsupported_message_segment", 501);
            var data = new JsonObject();
            foreach (string field in fields.Skip(1))
            {
                int equals = field.IndexOf('=');
                if (equals <= 0 || field.Contains('[') || data.ContainsKey(field[..equals])) throw new ClientFault("malformed_cq");
                data[field[..equals]] = Decode(field[(equals + 1)..], true);
            }
            result.Add(new JsonObject { ["type"] = fields[0], ["data"] = data });
            offset = end + 1;
        }
        return result;
    }
}
