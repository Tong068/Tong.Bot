using System.Net;
using System.Net.Http.Headers;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

public sealed class OneBotTransportOptions
{
    public TimeSpan HeartbeatInterval { get; set; } = TimeSpan.FromSeconds(15);
    public TimeSpan ReconnectInterval { get; set; } = TimeSpan.FromSeconds(3);
    public TimeSpan RequestTimeout { get; set; } = TimeSpan.FromSeconds(15);
}
public sealed record OneBotNodeStatus(string Id, string Transport, string? InstanceId, string State,
    DateTimeOffset UpdatedAt, string? Error, long Sent, long Failures, long Lost);

/// <summary>Safe for the admin API: no endpoint addresses, tokens, secrets or exception text.</summary>
public sealed class OneBotNodeRegistry(ClientSettings? settings = null)
{
    private readonly object gate = new();
    private readonly Dictionary<string, OneBotNodeStatus> nodes = new(StringComparer.Ordinal);
    private readonly HubContentPolicy content = new(1024 * 1024, settings);
    public IReadOnlyList<OneBotNodeStatus> Snapshot() { lock (gate) return nodes.Values.OrderBy(x => x.Id).ToArray(); }
    public void Remove(string id) { lock (gate) nodes.Remove(id); }
    internal void Set(string id, string transport, string? instanceId, string state, string? error = null, long sent = 0, long lost = 0)
    {
        lock (gate)
        {
            nodes.TryGetValue(id, out var previous);
            if (previous is null && nodes.Count >= 256)
            {
                var oldest = nodes.Values.Where(x => x.Id.StartsWith("forward:", StringComparison.Ordinal))
                    .OrderBy(x => x.State is "connected" or "connecting" ? 1 : 0).ThenBy(x => x.UpdatedAt).FirstOrDefault()
                    ?? nodes.Values.OrderBy(x => x.UpdatedAt).First();
                nodes.Remove(oldest.Id);
            }
            nodes[id] = new(id, transport, instanceId is null ? null : content.Text(instanceId, 128), state, DateTimeOffset.UtcNow, error,
                (previous?.Sent ?? 0) + sent, (previous?.Failures ?? 0) + (error is null ? 0 : 1), (previous?.Lost ?? 0) + lost);
        }
    }
}

public sealed class OneBotTransportService(ClientSettings settings, IRuntimeManager runtime, IActionDispatcher dispatcher,
    EventHub hub, OneBotNodeRegistry nodes, OneBotTransportOptions options, OneBotConnection? connection = null) : BackgroundService
{
    private void State(string kind, string? instanceId, string state, string? error = null, long sent = 0, long lost = 0) =>
        nodes.Set(connection?.Id ?? kind, kind, instanceId, state, error, sent, lost);
    private OneBotDeliveryOptions? Delivery => connection is null ? null : new(runtime,
        TimeSpan.FromSeconds(connection.HeartbeatSeconds), options.RequestTimeout, connection.ReportSelfMessage);
    private async Task<InstanceStatus> Status(string instanceId, CancellationToken ct)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(options.RequestTimeout);
        var pending = runtime.GetStatusAsync(instanceId, deadline.Token);
        try { return await pending.WaitAsync(deadline.Token); }
        catch
        {
            _ = pending.ContinueWith(t => { _ = t.Exception; }, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted, TaskScheduler.Default);
            throw;
        }
    }
    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        if (connection is not null)
        {
            var url = new Uri(connection.Url);
            if (connection.Kind == "reverse_ws") await Reverse(url, connection.InstanceId, stoppingToken);
            else await HttpPost(url, connection.InstanceId, stoppingToken);
            return;
        }
        if (options.HeartbeatInterval <= TimeSpan.Zero || options.ReconnectInterval <= TimeSpan.Zero || options.RequestTimeout <= TimeSpan.Zero)
            throw new InvalidOperationException("invalid_onebot_transport_intervals");
        bool tokenConfigured = OneBotEndpoints.ValidToken(settings.OneBotToken);
        nodes.Set("http_api", "http_api", settings.OneBotInstanceId, tokenConfigured ? "listening" : "disabled", tokenConfigured ? null : "token_required");
        nodes.Set("forward_ws", "forward_ws", settings.OneBotInstanceId, tokenConfigured ? "listening" : "disabled", tokenConfigured ? null : "token_required");
        var tasks = new List<Task> { Heartbeats(stoppingToken) };
        Configure("reverse_ws", settings.ReverseWebSocketUrl, ["ws", "wss"], Reverse, tasks, stoppingToken);
        Configure("http_post", settings.HttpEventUrl, ["http", "https"], HttpPost, tasks, stoppingToken);
        try { await Task.WhenAll(tasks); }
        catch (OperationCanceledException) when (stoppingToken.IsCancellationRequested) { }
        finally
        {
            nodes.Set("http_api", "http_api", settings.OneBotInstanceId, "stopped");
            nodes.Set("forward_ws", "forward_ws", settings.OneBotInstanceId, "stopped");
        }
    }

    private void Configure(string kind, string? address, string[] schemes,
        Func<Uri, string, CancellationToken, Task> run, List<Task> tasks, CancellationToken ct)
    {
        if (string.IsNullOrWhiteSpace(address)) { nodes.Set(kind, kind, settings.OneBotInstanceId, "disabled"); return; }
        if (address.Any(char.IsControl) || !Uri.TryCreate(address, UriKind.Absolute, out var url) || !schemes.Contains(url.Scheme) ||
            !string.IsNullOrEmpty(url.UserInfo) || !string.IsNullOrEmpty(url.Fragment))
        { nodes.Set(kind, kind, settings.OneBotInstanceId, "error", "invalid_configured_url"); return; }
        if (string.IsNullOrWhiteSpace(settings.OneBotInstanceId))
        { nodes.Set(kind, kind, null, "error", "instance_not_bound"); return; }
        if (kind == "reverse_ws" && !OneBotEndpoints.ValidToken(settings.OneBotToken))
        { nodes.Set(kind, kind, settings.OneBotInstanceId, "error", "token_required"); return; }
        tasks.Add(run(url, settings.OneBotInstanceId, ct));
    }

    private static SocketsHttpHandler Handler() => new()
    {
        AllowAutoRedirect = false, UseCookies = false, UseProxy = false,
        ConnectTimeout = TimeSpan.FromSeconds(15), AutomaticDecompression = DecompressionMethods.None
    };
    private async Task Reverse(Uri url, string instanceId, CancellationToken ct)
    {
        long cursor = hub.GetStatistics().OneBot.LatestSequence;
        using var invoker = new HttpMessageInvoker(Handler());
        while (!ct.IsCancellationRequested)
        {
            try
            {
                State("reverse_ws", instanceId, "connecting");
                var status = await Status(instanceId, ct);
                using var socket = new ClientWebSocket();
                socket.Options.SetRequestHeader("X-Self-ID", status.Uin.ToString(System.Globalization.CultureInfo.InvariantCulture));
                socket.Options.SetRequestHeader("X-Client-Role", "Universal");
                if (!string.IsNullOrEmpty(settings.OneBotToken)) socket.Options.SetRequestHeader("Authorization", "Bearer " + settings.OneBotToken);
                using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
                deadline.CancelAfter(options.RequestTimeout);
                await socket.ConnectAsync(url, invoker, deadline.Token);
                State("reverse_ws", instanceId, "connected");
                await OneBotSocket.RunAsync(socket, instanceId, status.Uin, true, true, dispatcher, hub, ct,
                    cursor, sequence => { cursor = sequence; State("reverse_ws", instanceId, "connected", sent: 1); },
                    Delivery, sequence => cursor = sequence);
                State("reverse_ws", instanceId, "reconnecting");
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception e)
            {
                string code = e is HubGapException gap ? gap.Code : "connection_failed";
                long lost = 0;
                if (e is HubGapException)
                {
                    long latest = hub.GetStatistics().OneBot.LatestSequence;
                    lost = Math.Max(1, latest - cursor); cursor = latest;
                }
                State("reverse_ws", instanceId, "error", code, lost: lost);
                hub.Publish("onebot.transport.error", instanceId, new JsonObject { ["transport"] = "reverse_ws", ["code"] = code, ["lost"] = lost });
            }
            try { await Task.Delay(options.ReconnectInterval, ct); } catch (OperationCanceledException) { break; }
        }
        State("reverse_ws", instanceId, "stopped");
    }

    private async Task HttpPost(Uri url, string instanceId, CancellationToken ct)
    {
        using var client = new HttpClient(Handler()) { Timeout = options.RequestTimeout };
        long cursor = hub.GetStatistics().OneBot.LatestSequence;
        bool enabled = false;
        long selfId = 0;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                using var subscription = hub.SubscribeOneBot(cursor, instanceId);
                if (subscription.Error is not null) throw subscription.Error;
                using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, subscription.Disconnected);
                selfId = (await Status(instanceId, linked.Token)).Uin;
                if (!enabled)
                {
                    // A timeout may mean the peer processed enable. Configured workers do not replay it.
                    if (connection is not null) enabled = true;
                    await Post(client, url, instanceId, Lifecycle(selfId, "enable"), linked.Token);
                    enabled = true;
                }
                State("http_post", instanceId, "connected");
                try
                {
                    await foreach (var item in OneBotDelivery.ReadAsync(subscription, instanceId, selfId, Delivery, sequence => cursor = sequence, linked.Token))
                    {
                        // No automatic retry of an ambiguous POST or its quick reply.
                        if (item.Sequence > 0) cursor = item.Sequence;
                        try { await Post(client, url, instanceId, item.Data, linked.Token); }
                        catch (Exception) when (!ct.IsCancellationRequested)
                        {
                            State("http_post", instanceId, "error", "delivery_outcome_unknown", lost: 1);
                            hub.Publish("onebot.transport.error", instanceId, new JsonObject { ["transport"] = "http_post", ["code"] = "delivery_outcome_unknown", ["sequence"] = item.Sequence });
                            throw;
                        }
                    }
                }
                finally { if (subscription.Error is not null) throw subscription.Error; }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception e)
            {
                string code = e is HubGapException gap ? gap.Code : "delivery_failed";
                long lost = 0;
                if (e is HubGapException)
                {
                    long latest = hub.GetStatistics().OneBot.LatestSequence;
                    lost = Math.Max(1, latest - cursor); cursor = latest;
                }
                State("http_post", instanceId, "error", code, lost: lost);
            }
            try { await Task.Delay(options.ReconnectInterval, ct); } catch (OperationCanceledException) { break; }
        }
        if (enabled)
        {
            using var shutdown = new CancellationTokenSource(TimeSpan.FromSeconds(2));
            try { await Post(client, url, instanceId, Lifecycle(selfId, "disable"), shutdown.Token); }
            catch (Exception) { State("http_post", instanceId, "error", "disable_delivery_failed"); }
        }
        State("http_post", instanceId, "stopped");
    }

    public static string SignHttpEvent(string secret, ReadOnlySpan<byte> body) =>
        "sha1=" + Convert.ToHexStringLower(HMACSHA1.HashData(Encoding.UTF8.GetBytes(secret), body));

    private async Task Post(HttpClient client, Uri url, string instanceId, JsonObject data, CancellationToken ct)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(data.ToJsonString());
        using var request = new HttpRequestMessage(HttpMethod.Post, url) { Content = new ByteArrayContent(bytes) };
        request.Content.Headers.ContentType = new MediaTypeHeaderValue("application/json");
        request.Headers.Add("X-Self-ID", data["self_id"]?.ToJsonString() ?? "0");
        if (connection is not null && !string.IsNullOrEmpty(connection.AccessToken))
            request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", connection.AccessToken);
        if (!string.IsNullOrEmpty(settings.HttpEventSecret)) request.Headers.Add("X-Signature", SignHttpEvent(settings.HttpEventSecret, bytes));
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(options.RequestTimeout);
        using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token);
        if (!response.IsSuccessStatusCode) throw new HttpRequestException("event_post_rejected");
        byte[] reply = await OneBotEndpoints.ReadLimitedAsync(await response.Content.ReadAsStreamAsync(deadline.Token), deadline.Token);
        State("http_post", instanceId, "connected", sent: 1);
        if (reply.Length == 0 || Encoding.UTF8.GetString(reply).Trim().Length == 0) return;
        JsonObject quick;
        try { quick = ProtocolValue.ParseObject(reply); }
        catch (Exception e) when (e is JsonException or ClientFault)
        { hub.Publish("onebot.quick_operation.error", instanceId, new JsonObject { ["code"] = "invalid_quick_operation" }); return; }
        if (quick.Count == 0) return;
        // Quick operations are explicitly rejected as a unit: no partial reply with ignored moderation fields.
        hub.Publish("onebot.quick_operation.error", instanceId,
            new JsonObject { ["code"] = "unsupported", ["retcode"] = 1404 });
        State("http_post", instanceId, "error", "quick_operation_unsupported");
    }

    private async Task Heartbeats(CancellationToken ct)
    {
        using var timer = new PeriodicTimer(options.HeartbeatInterval);
        while (await timer.WaitForNextTickAsync(ct))
        {
            try
            {
                foreach (var status in await runtime.ListAsync(ct))
                {
                    var result = await dispatcher.DispatchAsync(status.Id, "get_status", new JsonObject(), ct: ct);
                    var state = result["retcode"]?.GetValue<int>() == 0 ? result["data"]?.DeepClone() :
                        new JsonObject { ["online"] = null, ["good"] = false };
                    hub.OneBot(status.Id, new JsonObject
                    {
                        ["time"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["self_id"] = status.Uin,
                        ["post_type"] = "meta_event", ["meta_event_type"] = "heartbeat", ["status"] = state,
                        ["interval"] = (long)options.HeartbeatInterval.TotalMilliseconds
                    });
                }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception) { hub.Publish("onebot.heartbeat.error", null, new JsonObject { ["code"] = "runtime_status_failed" }); }
        }
    }
    internal static JsonObject Lifecycle(long selfId, string subtype) => new()
    {
        ["time"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["self_id"] = selfId,
        ["post_type"] = "meta_event", ["meta_event_type"] = "lifecycle", ["sub_type"] = subtype
    };
}
