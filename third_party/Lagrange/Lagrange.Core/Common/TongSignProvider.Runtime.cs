using System.Text.Json.Nodes;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Services;

namespace Lagrange.Core.Common;

public sealed partial class TongSignProvider
{
    public string? ContextId => _contextId;
    public bool OutcomeUnknown => _uncertain;
    public Func<string, Task>? ContextCreatedAsync { get; set; }
    private readonly CancellationTokenSource _pumpStop = new();
    private Task? _pump;
    private readonly SemaphoreSlim _reportLane = new(1,1);

    private async Task PumpAsync()
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        try
        {
            while (await timer.WaitForNextTickAsync(_pumpStop.Token))
            {
                if (!Context.IsConnected || _closed || _uncertain) continue;
                try
                {
                    // Security owns its own semaphore; the single report pump never duplicates it.
                    try { await EnsureSecurityAsync(); }
                    catch { Context.LogWarning("Tong.sign", "TONG_SECURITY_REFRESH_UNAVAILABLE"); }
                    if (_uncertain) { Context.SocketContext.Disconnect(); continue; }
                    await _reportLane.WaitAsync(_pumpStop.Token);
                    try
                    {
                    for (var i = 0; i < 8 && !_pumpStop.IsCancellationRequested; i++)
                    {
                        var status = await StatusAsync();
                        if (status["o3"] is not JsonObject o3 || o3["pending"] is not null) break;
                        var queued = o3["queued"]?.GetValue<int>() ?? 0;
                        long? due = o3["due_in_ms"] is { } dueNode ? dueNode.GetValue<long>() : null;
                        if (queued == 0 && due != 0) break;
                        var result = await ActionAsync(new JsonObject { ["op"] = "prepare_report",
                            ["connection_generation"] = Context.ConnectionGeneration, ["seq"] = Context.ServiceContext.GetNewSequence() });
                        if (result["request"] is not JsonObject request) break;
                        var handle = new TongPrepared(Text(request, "request_id"), (JsonObject)request["binding"]!.DeepClone(),
                            DecodeSignature((JsonObject)request["signature"]!), false, false, true);
                        var packet = new BotSsoPacket(Text(request, "command"), Convert.FromHexString(Text(request, "body")),
                            handle.Binding["seq"]!.GetValue<int>()) { TongPrepared = handle };
                        JsonObject outcome;
                        try
                        {
                            var response = await Context.PacketContext.SendPacket(packet,
                                new ServiceAttribute(packet.Command, RequestType.D2Auth, Context.Keystore.WLoginSigs.D2.Length == 0 ? EncryptType.EncryptEmpty : EncryptType.EncryptD2Key));
                            outcome = new JsonObject { ["kind"] = "response", ["transport_error"] = 0,
                                ["sso_retcode"] = response.RetCode, ["body_bytes"] = response.Data.Length };
                        }
                        catch { outcome = new JsonObject { ["kind"] = "unknown" }; }
                        await ActionAsync(new JsonObject { ["op"] = "complete_report", ["callback"] = handle.Callback(), ["outcome"] = outcome });
                    }
                    }
                    finally { _reportLane.Release(); }
                }
                catch
                {
                    // A failed pump cannot pretend healthy or replay an unknown QQ packet.
                    Context.LogWarning("Tong.sign", "SIGN_PUMP_UNAVAILABLE");
                    if (_uncertain) Context.SocketContext.Disconnect();
                }
            }
        }
        catch (OperationCanceledException) when (_pumpStop.IsCancellationRequested) { }
    }
}
