using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.Security;

// Memory-only, fixed-schema audit. Never stores request bodies or exception messages.
public sealed class AuditTrail(IEventSink events)
{
    private readonly Queue<JsonObject> _entries = new();
    public void Add(string action, string result, long account = 0)
    {
        var text = account.ToString();
        var item = new JsonObject { ["time"] = DateTimeOffset.UtcNow, ["action"] = action, ["result"] = result,
            ["account"] = account == 0 ? null : "***" + text[^Math.Min(4, text.Length)..] };
        lock (_entries)
        {
            while (_entries.Count >= 1000) _entries.Dequeue();
            _entries.Enqueue(item);
        }
        events.Publish("audit", null, item.DeepClone());
    }
    public JsonArray Snapshot()
    {
        lock (_entries) return new JsonArray(_entries.Select(e => e.DeepClone()).ToArray());
    }
}
