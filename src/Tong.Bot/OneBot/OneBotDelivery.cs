using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

internal sealed record OneBotDeliveryOptions(IRuntimeManager Runtime, TimeSpan HeartbeatInterval,
    TimeSpan RequestTimeout, bool ReportSelfMessage);

internal static class OneBotDelivery
{
    internal static async IAsyncEnumerable<HubItem<JsonObject>> ReadAsync(HubSubscription<JsonObject> subscription,
        string instanceId, long selfId, OneBotDeliveryOptions? options, Action<long>? skipped,
        [EnumeratorCancellation] CancellationToken ct)
    {
        // A single pending wait per source; no accumulating abandoned reads/timers.
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(ct);
        Task tick = Delay(options, lifetime.Token);
        Task<bool>? available = null;
        try
        {
            while (!ct.IsCancellationRequested)
            {
                // Check a due tick even under a continuously busy message stream.
                if (tick.IsCompleted)
                {
                    ct.ThrowIfCancellationRequested();
                    var heartbeat = await Heartbeat(instanceId, selfId, options!, ct);
                    tick = Delay(options, lifetime.Token);
                    yield return new(0, DateTimeOffset.UtcNow, instanceId, heartbeat);
                    continue;
                }
                if (subscription.Reader.TryRead(out var item))
                {
                    if (options is not null && (IsHeartbeat(item.Data) || !options.ReportSelfMessage && IsSelfMessage(item.Data, selfId)))
                    { skipped?.Invoke(item.Sequence); continue; }
                    yield return item;
                    continue;
                }
                available ??= subscription.Reader.WaitToReadAsync(lifetime.Token).AsTask();
                if (await Task.WhenAny(available, tick) == tick) continue;
                if (!await available) yield break;
                available = null;
            }
        }
        finally
        {
            await lifetime.CancelAsync();
            if (available is not null) try { await available; } catch (OperationCanceledException) { }
            try { await tick; } catch (OperationCanceledException) { }
        }
    }
    private static Task Delay(OneBotDeliveryOptions? options, CancellationToken ct) =>
        Task.Delay(options is null || options.HeartbeatInterval == TimeSpan.Zero ? Timeout.InfiniteTimeSpan : options.HeartbeatInterval, ct);
    private static bool IsHeartbeat(JsonObject data) => data["post_type"]?.ToString() == "meta_event" && data["meta_event_type"]?.ToString() == "heartbeat";
    private static bool IsSelfMessage(JsonObject data, long selfId) => data["post_type"]?.ToString() == "message_sent" ||
        data["post_type"]?.ToString() == "message" && ProtocolValue.TryInteger(data["user_id"], out long sender) &&
        (ProtocolValue.TryInteger(data["self_id"], out long self) ? sender == self : sender == selfId);
    private static async Task<JsonObject> Heartbeat(string instanceId, long selfId, OneBotDeliveryOptions options, CancellationToken ct)
    {
        JsonNode? status;
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct);
        timeout.CancelAfter(options.RequestTimeout);
        try
        {
            var pending = options.Runtime.InvokeAsync(instanceId, "get_status", new JsonObject(), timeout.Token);
            try { status = await pending.WaitAsync(timeout.Token); }
            catch
            {
                _ = pending.ContinueWith(t => { _ = t.Exception; }, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted, TaskScheduler.Default);
                throw;
            }
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (Exception) { status = null; }
        return new JsonObject
        {
            ["time"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["self_id"] = selfId,
            ["post_type"] = "meta_event", ["meta_event_type"] = "heartbeat",
            ["status"] = status?.DeepClone() ?? new JsonObject { ["online"] = null, ["good"] = false },
            ["interval"] = (long)options.HeartbeatInterval.TotalMilliseconds
        };
    }
}
