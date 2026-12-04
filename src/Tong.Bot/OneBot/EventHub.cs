using System.Text.Json.Nodes;
using System.Text.Json;
using System.Threading.Channels;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

public sealed record HubItem<T>(long Sequence, DateTimeOffset Time, string? InstanceId, T Data);
public sealed record HubChannelStatistics(long Published, int Retained, long Evicted, long Dropped,
    long SlowConsumerDisconnects, int Subscribers, long OldestSequence, long LatestSequence)
{
    public long RetainedBytes { get; init; }
    public long QueuedBytes { get; init; }
    public long Rejected { get; init; }
}
public sealed record HubStatistics(HubChannelStatistics Qq, HubChannelStatistics Diagnostics, HubChannelStatistics OneBot);
public sealed class HubGapException(string code, long missed) : Exception(code)
{
    public string Code { get; } = code;
    public long Missed { get; } = missed;
}
public sealed class EventHubOptions
{
    public int HistoryCapacity { get; set; } = 512;
    public int SubscriberCapacity { get; set; } = 512;
    public int MaxSubscribersPerChannel { get; set; } = 256;
    public int MaxEventBytes { get; set; } = 1024 * 1024;
    public long HistoryByteCapacity { get; set; } = 4 * 1024 * 1024;
    public long SubscriberByteCapacity { get; set; } = 1024 * 1024;
    public long TotalSubscriberByteCapacity { get; set; } = 16 * 1024 * 1024;
}

internal sealed class HubByteBudget(long capacity)
{
    public long Used;
    public long Capacity { get; } = capacity;
}
internal sealed record HubBuffered<T>(HubItem<T> Item, int Bytes);

/// <summary>Each subscription has an independent bounded queue. Link Disconnected to the SSE/WS write token.</summary>
public sealed class HubSubscription<T> : IDisposable, IAsyncDisposable
{
    private readonly CancellationTokenSource disconnected = new();
    private readonly Action<HubSubscription<T>> remove;
    private long dropped;
    private int disposed;
    private long queuedBytes;
    private readonly object gate;
    private readonly long byteCapacity;
    private readonly HubByteBudget total;
    private readonly Func<T, T> clone;
    private readonly Channel<HubBuffered<T>> queue;
    internal readonly string? InstanceId;
    public ChannelReader<HubItem<T>> Reader { get; }
    public long DroppedCount => Interlocked.Read(ref dropped);
    public long QueuedBytes { get { lock (gate) return queuedBytes; } }
    public Exception? Error { get; private set; }
    public CancellationToken Disconnected => disconnected.Token;

    internal HubSubscription(int capacity, long byteCapacity, HubByteBudget total, object gate, Func<T, T> clone,
        string? instanceId, Action<HubSubscription<T>> remove)
    {
        InstanceId = instanceId;
        this.remove = remove;
        this.byteCapacity = byteCapacity; this.total = total; this.gate = gate; this.clone = clone;
        queue = Channel.CreateBounded<HubBuffered<T>>(new BoundedChannelOptions(capacity)
        {
            FullMode = BoundedChannelFullMode.Wait, SingleReader = false, SingleWriter = false,
            AllowSynchronousContinuations = false
        });
        Reader = new AccountedReader(this);
    }
    internal bool Offer(HubBuffered<T> value)
    {
        lock (gate)
        {
            if (value.Bytes > byteCapacity - queuedBytes || value.Bytes > total.Capacity - total.Used) return false;
            if (!queue.Writer.TryWrite(value)) return false;
            queuedBytes += value.Bytes; total.Used += value.Bytes;
            return true;
        }
    }
    internal bool Discard()
    {
        lock (gate)
        {
            if (!queue.Reader.TryRead(out var item)) return false;
            queuedBytes -= item.Bytes; total.Used -= item.Bytes;
            return true;
        }
    }
    private sealed class AccountedReader(HubSubscription<T> owner) : ChannelReader<HubItem<T>>
    {
        public override Task Completion => owner.queue.Reader.Completion;
        public override bool CanCount => true;
        public override int Count => owner.queue.Reader.Count;
        public override ValueTask<bool> WaitToReadAsync(CancellationToken cancellationToken = default) => owner.queue.Reader.WaitToReadAsync(cancellationToken);
        public override bool TryRead(out HubItem<T> item)
        {
            lock (owner.gate)
            {
                if (!owner.queue.Reader.TryRead(out var buffered)) { item = null!; return false; }
                owner.queuedBytes -= buffered.Bytes; owner.total.Used -= buffered.Bytes;
                // Queues share only private immutable snapshots. Consumers always receive an independent JSON tree.
                item = buffered.Item with { Data = owner.clone(buffered.Item.Data) };
                return true;
            }
        }
    }
    internal void Drop(long count = 1) => Interlocked.Add(ref dropped, count);
    internal long Fail(Exception error)
    {
        Error = error;
        queue.Writer.TryComplete(error);
        long discarded = 0;
        while (Discard()) discarded++;
        Drop(discarded);
        // User cancellation callbacks must never run under the hub lock.
        _ = disconnected.CancelAsync();
        return discarded;
    }
    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0) return;
        lock (gate)
        {
            remove(this);
            queue.Writer.TryComplete();
            while (Discard()) { }
        }
        _ = disconnected.CancelAsync();
    }
    public ValueTask DisposeAsync() { Dispose(); return ValueTask.CompletedTask; }
}

public sealed class EventHub : IEventSink
{
    private readonly Stream<QqLog> qq;
    private readonly Stream<DiagnosticEvent> diagnostics;
    private readonly Stream<JsonObject> oneBot;
    private readonly HubContentPolicy content;
    public EventHub() : this(new EventHubOptions()) { }
    public EventHub(EventHubOptions options, ClientSettings? settings = null, IOneBotConnectionStore? connections = null)
    {
        ArgumentOutOfRangeException.ThrowIfLessThan(options.HistoryCapacity, 1);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.SubscriberCapacity, 1);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.MaxSubscribersPerChannel, 1);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.MaxEventBytes, 256);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.HistoryByteCapacity, 256);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.SubscriberByteCapacity, 256);
        ArgumentOutOfRangeException.ThrowIfLessThan(options.TotalSubscriberByteCapacity, options.SubscriberByteCapacity);
        content = new(options.MaxEventBytes, settings, connections);
        qq = new(options, false, static x => x);
        diagnostics = new(options, true, static x => x with { Data = x.Data.DeepClone() });
        oneBot = new(options, false, static x => (JsonObject)x.DeepClone());
    }
    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);
    public void Qq(QqLog entry)
    {
        entry = entry with
        {
            InstanceId = content.Text(entry.InstanceId, 128), Direction = content.Text(entry.Direction, 32),
            Kind = content.Text(entry.Kind, 64), ChatType = content.Text(entry.ChatType, 32),
            ChatName = content.Text(entry.ChatName, 256), SenderName = content.Text(entry.SenderName, 256),
            Summary = content.Text(entry.Summary, 4096), Code = entry.Code is null ? null : content.Text(entry.Code, 128)
        };
        qq.Publish(entry.InstanceId, entry.Time, _ => entry);
        Publish("qq_log", entry.InstanceId, JsonSerializer.SerializeToNode(entry, JsonOptions)!);
    }
    public void Publish(string kind, string? instanceId, JsonNode data)
    {
        var now = DateTimeOffset.UtcNow;
        string? safeId = instanceId is null ? null : content.Text(instanceId, 128);
        diagnostics.Publish(safeId, now, sequence => new(sequence, now, content.Text(kind, 128), safeId, content.Diagnostic(data)));
    }
    public void OneBot(string instanceId, JsonObject data)
    {
        if (oneBot.Publish(instanceId, DateTimeOffset.UtcNow, _ => content.Business(data))) Publish("onebot", instanceId, data);
        else Publish("onebot.event.rejected", instanceId, new JsonObject { ["code"] = "unsafe_or_oversize_event" });
    }
    public HubSubscription<QqLog> SubscribeQq(long? afterSequence = null, string? instanceId = null) => qq.Subscribe(afterSequence, instanceId);
    public HubSubscription<DiagnosticEvent> SubscribeDiagnostics(long? afterSequence = null, string? instanceId = null) => diagnostics.Subscribe(afterSequence, instanceId);
    public HubSubscription<JsonObject> SubscribeOneBot(long? afterSequence = null, string? instanceId = null) => oneBot.Subscribe(afterSequence, instanceId);
    public IReadOnlyList<HubItem<QqLog>> SnapshotQq(string? instanceId = null, int limit = 100) => qq.Snapshot(instanceId, limit);
    public IReadOnlyList<HubItem<DiagnosticEvent>> SnapshotDiagnostics(string? instanceId = null, int limit = 100) => diagnostics.Snapshot(instanceId, limit);
    public IReadOnlyList<HubItem<JsonObject>> SnapshotOneBot(string? instanceId = null, int limit = 100) => oneBot.Snapshot(instanceId, limit);
    public HubStatistics GetStatistics() => new(qq.Statistics(), diagnostics.Statistics(), oneBot.Statistics());

    private sealed class Stream<T>(EventHubOptions options, bool lossy, Func<T, T> clone)
    {
        private readonly object gate = new();
        private readonly int historyCapacity = options.HistoryCapacity;
        private readonly int subscriberCapacity = options.SubscriberCapacity;
        private readonly int maxSubscribers = options.MaxSubscribersPerChannel;
        private readonly int maxEventBytes = options.MaxEventBytes;
        private readonly long historyByteCapacity = options.HistoryByteCapacity;
        private readonly long subscriberByteCapacity = options.SubscriberByteCapacity;
        private readonly HubByteBudget queued = new(options.TotalSubscriberByteCapacity);
        private readonly Queue<HubBuffered<T>> history = new();
        private readonly HashSet<HubSubscription<T>> subscribers = [];
        private long sequence, evicted, dropped, slow, retainedBytes, rejected, lastGap;
        private HubItem<T> Copy(HubItem<T> item) => item with { Data = clone(item.Data) };
        public bool Publish(string? instanceId, DateTimeOffset time, Func<long, T> factory)
        {
            lock (gate)
            {
                ++sequence;
                HubBuffered<T> item;
                try
                {
                    if (instanceId?.Length > 128) throw new HubContentException("invalid_instance_id");
                    var value = new HubItem<T>(sequence, time, instanceId, factory(sequence));
                    int bytes = JsonSerializer.SerializeToUtf8Bytes(value, JsonOptions).Length;
                    if (bytes > maxEventBytes || bytes > historyByteCapacity) throw new HubContentException("event_too_large");
                    item = new(value, bytes);
                }
                catch (Exception error) when (error is HubContentException or JsonException)
                {
                    lastGap = sequence; rejected++; dropped++;
                    foreach (var sub in subscribers.ToArray())
                        if (sub.InstanceId is null || sub.InstanceId == instanceId)
                        {
                            sub.Drop();
                            if (!lossy)
                            {
                                dropped += sub.Fail(new HubGapException(error is HubContentException fault ? fault.Code : "invalid_event", 1));
                                subscribers.Remove(sub);
                            }
                        }
                    return false;
                }
                while (history.Count != 0 && (history.Count >= historyCapacity || retainedBytes + item.Bytes > historyByteCapacity))
                { retainedBytes -= history.Dequeue().Bytes; evicted++; }
                history.Enqueue(item);
                retainedBytes += item.Bytes;
                foreach (var sub in subscribers.ToArray())
                    if (sub.InstanceId is null || sub.InstanceId == instanceId) Offer(sub, item);
                return true;
            }
        }
        private void Offer(HubSubscription<T> sub, HubBuffered<T> item)
        {
            if (sub.Offer(item)) return;
            if (lossy)
            {
                while (sub.Discard())
                {
                    sub.Drop(); dropped++;
                    if (sub.Offer(item)) return;
                }
                sub.Drop(); dropped++;
            }
            else
            {
                sub.Drop(); dropped++; slow++;
                dropped += sub.Fail(new HubGapException("slow_consumer", 1));
                subscribers.Remove(sub);
            }
        }
        public HubSubscription<T> Subscribe(long? after, string? instanceId)
        {
            lock (gate)
            {
                if (subscribers.Count >= maxSubscribers) throw new HubGapException("subscriber_limit", 0);
                var sub = new HubSubscription<T>(subscriberCapacity, subscriberByteCapacity, queued, gate, clone, instanceId, Remove);
                if (after is < 0 || after > sequence)
                {
                    sub.Fail(new HubGapException("invalid_cursor", 0));
                    return sub;
                }
                long first = history.TryPeek(out var oldest) ? oldest.Item.Sequence : sequence + 1;
                long cutoff = Math.Max(first - 1, lastGap);
                if (after.HasValue && after.Value < cutoff)
                {
                    long missed = cutoff - after.Value;
                    sub.Drop(missed); dropped += missed;
                    if (!lossy) { sub.Fail(new HubGapException("history_gap", missed)); return sub; }
                }
                subscribers.Add(sub);
                if (after.HasValue)
                    foreach (var item in history)
                    {
                        if (sub.Error is not null) break;
                        if (item.Item.Sequence > Math.Max(after.Value, cutoff) && (instanceId is null || item.Item.InstanceId == instanceId)) Offer(sub, item);
                    }
                return sub;
            }
        }
        private void Remove(HubSubscription<T> sub) { lock (gate) subscribers.Remove(sub); }
        public IReadOnlyList<HubItem<T>> Snapshot(string? instanceId, int limit)
        {
            ArgumentOutOfRangeException.ThrowIfNegative(limit);
            lock (gate) return history.Where(x => instanceId is null || x.Item.InstanceId == instanceId)
                .TakeLast(Math.Min(limit, historyCapacity)).Select(x => Copy(x.Item)).ToArray();
        }
        public HubChannelStatistics Statistics()
        {
            lock (gate) return new(sequence, history.Count, evicted, dropped, slow, subscribers.Count,
                history.TryPeek(out var oldest) ? oldest.Item.Sequence : 0, sequence)
                { RetainedBytes = retainedBytes, QueuedBytes = queued.Used, Rejected = rejected };
        }
    }
}
