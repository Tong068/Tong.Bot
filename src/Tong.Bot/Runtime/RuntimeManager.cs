using System.Collections.Concurrent;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Events.EventArgs;
using Tong.Bot.Domain;
using Tong.Bot.Storage;

namespace Tong.Bot.Runtime;

public sealed partial class RuntimeManager(IInstanceStore store, IEventSink events, ClientSettings settings) : IRuntimeManager, IAsyncDisposable
{
    private readonly ConcurrentDictionary<string, Slot> _slots = new(StringComparer.Ordinal);
    private sealed class Slot
    {
        internal readonly SemaphoreSlim Gate = new(1, 1);
        internal Run? Current;
        internal string State = "stopped";
        internal string? Error;
        internal bool SnapshotSafe = true;
    }
    private sealed class Run(InstanceRecord record)
    {
        internal InstanceRecord Record = record;
        internal readonly CancellationTokenSource Stop = new();
        internal Task Worker = Task.CompletedTask;
        internal BotContext? Bot;
        internal SignLease? Lease;
        internal byte[]? Qr;
        internal bool TokenReady, SignHealthy, Stopping, Logout;
        internal bool SnapshotSafe = true;
        internal string State = "starting";
        internal int Attempt;
        internal string? Error;
        internal readonly MessageIndex Messages = new();
    }
    public async Task<IReadOnlyList<InstanceStatus>> ListAsync(CancellationToken ct = default)
    {
        var records = await store.ListAsync(ct);
        var result = new List<InstanceStatus>();
        foreach (var record in records) result.Add(Status(record));
        return result;
    }
    public async Task<InstanceStatus> GetStatusAsync(string id, CancellationToken ct = default) => Status(await store.GetAsync(id, ct));
    private InstanceStatus Status(InstanceRecord record)
    {
        _slots.TryGetValue(record.Id, out var slot);
        var run = slot?.Current;
        var bot = run?.Bot;
        var r = run?.Record ?? record;
        return new(r.Id, record.DisplayName, r.Profile, r.Device, bot?.BotUin ?? r.Tickets.Uin,
            bot?.BotInfo?.Name ?? r.Tickets.Nickname, run?.State ?? slot?.State ?? "stopped",
            bot?.IsConnected == true, bot?.IsOnline == true && bot.IsConnected && run?.Stopping == false,
            run?.TokenReady == true, run?.SignHealthy == true, run?.Error ?? slot?.Error,
            r.Tickets.Values.TryGetValue("A1", out var a1) && a1.Length != 0);
    }
    public async Task StartAsync(string id, CancellationToken ct = default)
    {
        var slot = _slots.GetOrAdd(id, _ => new());
        await slot.Gate.WaitAsync(ct);
        try
        {
            if (slot.Current is {Worker.IsCompleted:false}) return;
            var record = await store.GetAsync(id, ct);
            InstanceValidation.Validate(record);
            if (Encoding.UTF8.GetByteCount(record.Device.Name) > 64 || Encoding.UTF8.GetByteCount(record.Device.Model) > 64)
                throw new ClientFault("device_utf8_limit");
            if (string.IsNullOrWhiteSpace(settings.SignUrl) || string.IsNullOrWhiteSpace(settings.SignToken))
            {
                slot.State = "error"; slot.Error = "sign_not_configured";
                throw new ClientFault("sign_not_configured", 503);
            }
            _ = Tong.Sign.MacOS.TongMacSdkClient.NormalizeBaseUrl(settings.SignUrl);
            await SignCapabilities.ValidateAsync(settings, record.Profile, ct);
            var run = new Run(record);
            slot.Current = run; slot.Error = null;
            slot.SnapshotSafe = true;
            Lifecycle(run,"starting");
            run.Worker = Task.Run(() => RunAsync(slot, run));
        }
        finally { slot.Gate.Release(); }
    }
    private async Task RunAsync(Slot slot, Run run)
    {
        var ct = run.Stop.Token;
        var retries = 0;
        var wasOnline = false;
        try
        {
            while (!ct.IsCancellationRequested)
            {
                try
                {
                run.Attempt = retries;
                run.Error = null;
                await slot.Gate.WaitAsync(ct);
                try { await OpenAsync(slot, run, ct); }
                finally { slot.Gate.Release(); }
                var bot = run.Bot!;
                using (var loginTimeout = CancellationTokenSource.CreateLinkedTokenSource(ct))
                {
                    loginTimeout.CancelAfter(TimeSpan.FromMinutes(3));
                    run.State = run.Record.Tickets.Values.GetValueOrDefault("A1")?.Length > 0 ? "restoring" : "logging_in";
                    var login = bot.Login(loginTimeout.Token);
                    try
                    {
                    var leaseAt = DateTimeOffset.UtcNow;
                    while (!login.IsCompleted)
                    {
                        if (await Task.WhenAny(login, Task.Delay(TimeSpan.FromSeconds(1), ct)) == login) break;
                        ct.ThrowIfCancellationRequested();
                        if (DateTimeOffset.UtcNow >= leaseAt)
                        {
                            await run.Lease!.HeartbeatAsync(bot, "connected", ct);
                            if (bot.Config.SignProvider is TongMacSignProvider { ContextId: not null } || bot.Config.SignProvider is TongSignProvider { ContextId: not null })
                                await RefreshSignAsync(run,ct);
                            leaseAt = DateTimeOffset.UtcNow.AddSeconds(run.Lease.HeartbeatSeconds);
                        }
                    }
                    if (!await login) throw new ClientFault(run.Error ?? "qq_login_rejected", 502);
                    }
                    finally
                    {
                        if (!login.IsCompleted)
                        {
                            await loginTimeout.CancelAsync();
                            bot.InterruptTransport();
                            try { await login; } catch { }
                        }
                    }
                }
                if (!bot.IsOnline || !bot.IsConnected) throw new ClientFault("qq_registration_failed", 502);
                wasOnline = true;
                run.Qr = null; run.State = "online"; run.Error = null;
                await RefreshSignAsync(run, ct);
                await run.Lease!.HeartbeatAsync(bot, "online", ct);
                run.Record = TicketMapper.Capture(run.Record, bot.Keystore);
                if (IsCurrent(slot, run)) await SaveRecordAsync(run, ct);
                events.Publish("runtime", run.Record.Id, new JsonObject { ["state"] = "online" });
                Lifecycle(run,"online");
                var heartbeatAt = DateTimeOffset.UtcNow.AddSeconds(run.Lease.HeartbeatSeconds);
                while (bot.IsConnected && bot.IsOnline && !ct.IsCancellationRequested)
                {
                    await Task.Delay(TimeSpan.FromSeconds(2), ct);
                    if (!bot.IsConnected || !bot.IsOnline) break;
                    await RefreshSignAsync(run, ct);
                    if (DateTimeOffset.UtcNow >= heartbeatAt)
                    {
                        await run.Lease.HeartbeatAsync(bot, "online", ct);
                        heartbeatAt = DateTimeOffset.UtcNow.AddSeconds(run.Lease.HeartbeatSeconds);
                    }
                }
                ct.ThrowIfCancellationRequested();
                if (run.Error == "qq_kicked") throw new ClientFault("qq_kicked", 409);
                }
                catch (Exception ex) when (wasOnline && !ct.IsCancellationRequested && IsReconnectable(ex))
                {
                    var code = ErrorCode(ex);
                    events.Publish("runtime.reconnect",run.Record.Id,new JsonObject {
                        ["attempt"] = retries, ["code"] = code, ["phase"] = run.State,
                        ["connected"] = run.Bot?.IsConnected == true,
                        ["connection_generation"] = run.Bot?.ConnectionGeneration ?? 0 });
                }
                ct.ThrowIfCancellationRequested();
                run.State = "disconnected";
                Lifecycle(run,"disconnected");
                await slot.Gate.WaitAsync(ct);
                try { await CloseRunAsync(run, false); }
                finally { slot.Gate.Release(); }
                if (++retries > 3) throw new ClientFault("reconnect_limit_reached", 503);
                run.State = "reconnecting";
                Lifecycle(run,"reconnecting");
                await Task.Delay(TimeSpan.FromSeconds(Math.Pow(2, retries)), ct);
            }
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
        catch (Exception ex)
        {
            run.Error ??= ErrorCode(ex); run.State = "error";
            events.Publish("runtime", run.Record.Id, new JsonObject { ["state"] = "error", ["code"] = run.Error });
            Lifecycle(run,"error",run.Error);
        }
        finally
        {
            var acquired = false;
            try { await slot.Gate.WaitAsync(ct); acquired = true; }
            catch (OperationCanceledException) { } // Stop owns the lane and awaits this worker.
            try
            {
                try { await CloseRunAsync(run, run.Logout); }
                catch { run.SnapshotSafe = false; run.Error ??= "runtime_cleanup_failed"; }
                if (IsCurrent(slot, run))
                {
                    await SaveRecordAsync(run, default);
                    slot.State = run.Error is null ? "stopped" : "error"; slot.Error = run.Error;
                    slot.SnapshotSafe = run.SnapshotSafe; slot.Current = null;
                }
            }
            finally { if (acquired) slot.Gate.Release(); }
        }
    }
    private async Task OpenAsync(Slot slot, Run run, CancellationToken ct)
    {
        var record = run.Record;
        var ks = TicketMapper.Restore(record);
        BotSignProvider signer = record.Profile == Profiles.Mac
            ? new TongMacSignProvider(settings.SignUrl!, settings.SignToken!, record.Device.SignDeviceId, record.Tickets.Uin, !record.Device.Bound)
            : new TongSignProvider(settings.SignUrl!, settings.SignToken!, record.Tickets.Uin);
        var bot = BotFactory.Create(new BotConfig { Protocol = record.Profile == Profiles.Mac ? Protocols.MacOs : Protocols.Linux,
            SignProvider = signer, AutoReconnect = false, AutoReLogin = false, GetOptimumServer = false,
            LogLevel = Lagrange.Core.Events.EventArgs.LogLevel.Warning }, ks, record.Profile == Profiles.Mac ? TongMacProfile.AppInfo : TongSignProvider.Profile54395);
        run.Bot = bot;
        run.Lease = new SignLease(settings.SignUrl!, settings.SignToken!, record.DisplayName, record.Profile);
        async Task Created(string context)
        {
            ct.ThrowIfCancellationRequested();
            await run.Lease.RegisterAsync(context, ct);
            // Bind SDK GUID before the first QQ packet; retain it even if QR login fails.
            run.Record = run.Record with { Device = run.Record.Device with {
                GuidHex = Convert.ToHexStringLower(ks.Guid), Bound = true } };
            if (IsCurrent(slot, run)) await SaveRecordAsync(run, ct);
        }
        if (signer is TongSignProvider linux) linux.ContextCreatedAsync = Created;
        if (signer is TongMacSignProvider mac) mac.ContextCreatedAsync = Created;
        WireEvents(slot, run, bot);
        await Task.CompletedTask;
    }
    private static bool IsCurrent(Slot slot, Run run) => ReferenceEquals(slot.Current, run) && !run.Stopping;
    private static bool IsReconnectable(Exception ex)
    {
        // Only start a fresh authenticated login after transport failures. Never
        // retry an Invoke, authentication rejection, identity mismatch or unknown HTTP sign.
        var code = ErrorCode(ex);
        return code is "TONG_CONNECTION_CHANGED" or "TONG_CONNECTION_CHANGED_OUTCOME_UNKNOWN"
            or "TONG_SOCKET_DISCONNECTED_BEFORE_SEND" or "TONG_CONNECTION_GENERATION_CHANGED_BEFORE_SEND"
            or "TONG_PARTIAL_OR_FAILED_SEND" or "TONG_CONNECTION_LOST" or "QQ_CONNECTION_FAILED"
            or "TONG_MAC_CONNECTION_REQUIRED" or "TONG_MAC_SEND_OUTCOME_UNKNOWN"
            or "TONG_MAC_CONNECTION_OR_IDENTITY_CHANGED_OUTCOME_UNKNOWN" or "TONG_MAC_TRANSPORT_TIMEOUT_OUTCOME_UNKNOWN"
            or "TONG_MAC_RESPONSE_QUARANTINE_RECONNECT_REQUIRED" or "qq_transport_failed";
    }
    private static async Task RefreshSignAsync(Run run, CancellationToken ct)
    {
        try
        {
            if (run.Bot!.Config.SignProvider is TongSignProvider linux)
            {
                var status = await linux.StatusAsync().WaitAsync(ct);
                var token = status["token"]?.GetValue<string>() ?? "";
                run.TokenReady = token.StartsWith("Valid {", StringComparison.Ordinal);
                run.SignHealthy = !linux.OutcomeUnknown;
            }
            else if (run.Bot.Config.SignProvider is TongMacSignProvider mac)
            {
                var status = await mac.StatusAsync(ct);
                run.TokenReady = status.TokenReady; run.SignHealthy = !status.Closed;
            }
        }
        catch { run.TokenReady = false; run.SignHealthy = false; throw; }
    }
    public async Task StopAsync(string id, bool logout = false, CancellationToken ct = default)
    {
        var slot = _slots.GetOrAdd(id, _ => new());
        await slot.Gate.WaitAsync(ct);
        try { await StopLockedAsync(id, slot, logout); }
        finally { slot.Gate.Release(); }
    }
    private async Task StopLockedAsync(string id, Slot slot, bool logout)
    {
        var record = await store.GetAsync(id);
        var run = slot.Current;
        if (run is not null)
        {
            run.Stopping = true; run.Logout = logout; slot.Current = null; // fence all late callbacks and store writes
            await run.Stop.CancelAsync();
            await run.Worker;
            record = run.Record;
            run.Stop.Dispose();
        }
        if (logout) record = record with { Tickets = new LoginTickets() };
        var latest = await store.GetAsync(id);
        await store.SaveAsync(record with { DisplayName = latest.DisplayName });
        slot.State = logout ? "logged_out" : "stopped"; slot.Error = run?.Error;
        slot.SnapshotSafe = logout || (run?.SnapshotSafe ?? slot.SnapshotSafe);
        events.Publish("runtime", id, new JsonObject { ["state"] = slot.State });
        if (run is not null) Lifecycle(run,slot.State,slot.Error);
    }
    private static async Task CloseRunAsync(Run run, bool logout)
    {
        var bot = run.Bot;
        if (bot is null) return;
        try
        {
            using var cleanup = new CancellationTokenSource(TimeSpan.FromSeconds(25));
            if (run.Lease is { } lease)
            {
                try { await lease.HeartbeatAsync(bot, logout ? "logged_out" : "disconnected", cleanup.Token); }
                catch { run.Error ??= "sign_lease_close_unconfirmed"; }
            }
            if (logout && bot.IsOnline)
            {
                try { await bot.Logout(); }
                catch { run.Error ??= "qq_logout_unconfirmed"; }
            }
            await bot.QuiesceAsync();
            if (bot.Config.SignProvider is TongSignProvider linux) await linux.CloseAsync();
            if (bot.Config.SignProvider is TongMacSignProvider mac) await mac.CloseAsync(cleanup.Token);
            run.Record = TicketMapper.Capture(run.Record, bot.Keystore);
        }
        catch { run.SnapshotSafe = false; throw; }
        finally
        {
            try { bot.Dispose(); }
            finally { run.Bot = null; run.Lease?.Dispose(); run.Lease = null; run.TokenReady = false; run.SignHealthy = false; run.Qr = null; }
        }
    }
    public async Task<byte[]> GetQrAsync(string id, CancellationToken ct = default)
    {
        await store.GetAsync(id, ct);
        if (!_slots.TryGetValue(id, out var slot) || slot.Current is not { } run) throw new ClientFault("runtime_not_started", 409);
        for (var i = 0; i < 150; i++)
        {
            if (!IsCurrent(slot, run)) throw new ClientFault("qr_unavailable", 409);
            if (run.Qr is { } qr) return qr.ToArray();
            if (run.Error is not null) throw new ClientFault(run.Error, 502);
            if (run.State == "online") throw new ClientFault("already_online", 409);
            await Task.Delay(200, ct);
        }
        throw new ClientFault("qr_not_ready", 409);
    }
    public async Task<InstanceRecord> SnapshotAsync(string id, bool stopSource, CancellationToken ct = default)
    {
        var slot = _slots.GetOrAdd(id, _ => new());
        await slot.Gate.WaitAsync(ct);
        try
        {
            if (slot.Current is not null)
            {
                if (!stopSource) throw new ClientFault("snapshot_requires_stop", 409);
                await StopLockedAsync(id, slot, false);
            }
            if (!slot.SnapshotSafe) throw new ClientFault("snapshot_cleanup_unconfirmed",409);
            return await store.GetAsync(id, ct);
        }
        finally { slot.Gate.Release(); }
    }
    private static string ErrorCode(Exception ex)
    {
        for (Exception? current = ex; current is not null; current = current.InnerException)
        {
            if (current is ClientFault fault) return fault.Code;
            var code = current.Message.Split(':',2)[0];
            if (code.Length is > 0 and <= 100 && code.All(c => c is >= 'A' and <= 'Z' or >= '0' and <= '9' or '_')
                && (current is Tong.Sign.MacOS.MacSdkException || code.StartsWith("TONG_",StringComparison.Ordinal)
                || code.StartsWith("MACOS_",StringComparison.Ordinal) || code.StartsWith("QQ_",StringComparison.Ordinal))) return code;
        }
        return ex.GetBaseException() switch {
            OperationCanceledException or TimeoutException => "operation_timeout", HttpRequestException => "sign_service_unavailable",
            IOException => "qq_transport_failed", NotSupportedException => "protocol_operation_unsupported", _ => "protocol_operation_failed" };
    }
    private async Task SaveRecordAsync(Run run, CancellationToken ct)
    {
        var latest = await store.GetAsync(run.Record.Id, ct);
        run.Record = run.Record with { DisplayName = latest.DisplayName };
        await store.SaveAsync(run.Record, ct: ct);
    }
    public async ValueTask DisposeAsync()
    {
        foreach (var id in _slots.Keys) { try { await StopAsync(id); } catch { } }
    }
}
