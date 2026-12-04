using System.Security.Cryptography;
using Tong.Bot.Domain;
using Tong.Bot.Storage;

namespace Tong.Bot.Web;

public sealed class MigrationPreviews(TimeProvider? timeProvider = null) : BackgroundService
{
    private readonly TimeProvider _time = timeProvider ?? TimeProvider.System;
    private sealed record Preview(string SessionId, InstanceRecord Record, DateTimeOffset Expires);
    private readonly Dictionary<string, Preview> _pending = new();
    private bool _disposed;
    public string Put(string sessionId, InstanceRecord record)
    {
        lock (_pending)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            Sweep();
            if (_pending.Count >= 8) throw new ClientFault("MIGRATION_PREVIEW_LIMIT", 429);
            string id = Convert.ToHexString(RandomNumberGenerator.GetBytes(24));
            // Cache owns its arrays; the decrypting caller must clear its own candidate in finally.
            var copy = Copy(record);
            try { _pending.Add(id, new(sessionId, copy, _time.GetUtcNow().AddMinutes(5))); }
            catch { Clear(copy); throw; }
            return id;
        }
    }
    public InstanceRecord Peek(string id, string sessionId)
    {
        lock (_pending)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            Sweep();
            if (!_pending.TryGetValue(id, out var entry) || entry.SessionId != sessionId) throw new ClientFault("MIGRATION_PREVIEW_EXPIRED", 410);
            // Request owns this copy. Expiry/logout/remove may wipe only the cached original.
            return Copy(entry.Record);
        }
    }
    public void Remove(string id)
    {
        lock (_pending) if (_pending.Remove(id, out var entry)) Clear(entry.Record);
    }
    public void RemoveSession(string id)
    {
        lock (_pending) foreach (var key in _pending.Where(p => p.Value.SessionId == id).Select(p => p.Key).ToArray()) Remove(key);
    }
    private static void Clear(InstanceRecord record)
    { foreach (var value in record.Tickets.Values.Values) CryptographicOperations.ZeroMemory(value); }
    private static InstanceRecord Copy(InstanceRecord record)
    {
        var bytes = InstanceCodec.Encode(record);
        try { return InstanceCodec.Decode(bytes); }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }
    private void Sweep()
    { foreach (var key in _pending.Where(p => p.Value.Expires <= _time.GetUtcNow()).Select(p => p.Key).ToArray()) Remove(key); }
    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(10));
        try { while (await timer.WaitForNextTickAsync(stoppingToken)) lock (_pending) Sweep(); }
        catch (OperationCanceledException) when (stoppingToken.IsCancellationRequested) { }
    }
    public override void Dispose()
    {
        lock (_pending) { _disposed = true; foreach (var value in _pending.Values) Clear(value.Record); _pending.Clear(); }
        base.Dispose();
    }
}
