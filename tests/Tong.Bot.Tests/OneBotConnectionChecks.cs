using System.Collections.Concurrent;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading.Channels;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Tong.Bot.Domain;
using Tong.Bot.OneBot;

namespace Tong.Bot.Tests;

public static class OneBotConnectionChecks
{
    private const string TokenA = "node-a-test-token-123456";
    private const string TokenB = "node-b-test-token-654321";
    public static async Task RunAsync()
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(50));
        await Listeners(deadline.Token);
        await Workers(deadline.Token);
        Console.WriteLine("PASS OneBot configured nodes: isolated HTTP/WS listeners, token rotation closes sockets, stop-before-rebind, delete/disable, bind errors, multiple reverse/POST workers, POST auth/HMAC/no ambiguous replay, self filter, local heartbeat, dynamic secrets, no QQ lifecycle calls");
    }
    private static void Check(bool condition, string code) { if (!condition) throw new Exception("ONEBOT_CONNECTION_" + code); }
    private static ClientSettings Settings() => new() { DataDirectory = Path.GetTempPath(), AdminOrigin = "http://127.0.0.1", SignToken = "Tong" };
    private static OneBotConnection Config(string id, string kind) => new()
    {
        Id = id, Name = id, InstanceId = "i", Kind = kind, Enabled = true, Host = "127.0.0.1", Port = FreePort(),
        AccessToken = TokenA, HeartbeatSeconds = 1, ReconnectSeconds = 1, RequestTimeoutSeconds = 2
    };
    private static int FreePort()
    {
        using var listener = new TcpListener(IPAddress.Loopback, 0); listener.Start();
        return ((IPEndPoint)listener.LocalEndpoint).Port;
    }
    private static async Task Until(Func<bool> condition, CancellationToken ct)
    { while (!condition()) await Task.Delay(15, ct); }
    private static async Task<List<JsonObject>> ReadUntil(WebSocket ws, Func<JsonObject, bool> done, CancellationToken ct)
    {
        var result = new List<JsonObject>();
        while (true) { var value = await Receive(ws, ct) ?? throw new Exception("UNEXPECTED_WS_CLOSE"); result.Add(value); if (done(value)) return result; }
    }
    private static Task Send(WebSocket ws, string json, CancellationToken ct) => ws.SendAsync(Encoding.UTF8.GetBytes(json), WebSocketMessageType.Text, true, ct);
    private static async Task<JsonObject?> Receive(WebSocket ws, CancellationToken ct)
    {
        byte[] bytes = new byte[4096]; using var body = new MemoryStream(); WebSocketReceiveResult part;
        do
        {
            part = await ws.ReceiveAsync(bytes, ct);
            if (part.MessageType == WebSocketMessageType.Close) return null;
            body.Write(bytes, 0, part.Count);
        } while (!part.EndOfMessage);
        return JsonNode.Parse(body.ToArray())!.AsObject();
    }
    private static async Task<ClientWebSocket> Connect(int port, string path, string token, CancellationToken ct)
    {
        var ws = new ClientWebSocket(); ws.Options.SetRequestHeader("Authorization", "Bearer " + token);
        try { await ws.ConnectAsync(new Uri($"ws://127.0.0.1:{port}{path}"), ct); return ws; }
        catch { ws.Dispose(); throw; }
    }
    private static async Task Closed(WebSocket ws, CancellationToken ct)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct); timeout.CancelAfter(TimeSpan.FromSeconds(4));
        try { while (await Receive(ws, timeout.Token) is not null) { } }
        catch (WebSocketException) { }
    }

    private static async Task Listeners(CancellationToken ct)
    {
        var store = new MemoryStore(); var runtime = new FakeRuntime(); var settings = Settings();
        var hub = new EventHub(new EventHubOptions(), settings, store); var nodes = new OneBotNodeRegistry(settings);
        var dispatcher = new ActionDispatcher(runtime, hub);
        await using var manager = new OneBotConnectionManager(store, settings, runtime, dispatcher, hub, nodes);
        var http = await store.SaveAsync(Config("http-a", "http_api"), null, ct);
        var wsConfig = await store.SaveAsync(Config("ws-b", "forward_ws") with { AccessToken = TokenB, ReportSelfMessage = false }, null, ct);
        var disabled = await store.SaveAsync(Config("off", "http_api") with { Enabled = false }, null, ct);
        await manager.StartAsync(ct);
        Check(nodes.Snapshot().Count(x => x.State == "listening") == 2 && nodes.Snapshot().Single(x => x.Id == "off").State == "disabled", "STARTUP_CONFIGS");
        using var client = new HttpClient(new SocketsHttpHandler { UseProxy = false }) { BaseAddress = new Uri($"http://127.0.0.1:{http.Port}") };
        using (var missing = await client.GetAsync("/get_status", ct)) Check(missing.StatusCode == HttpStatusCode.Unauthorized, "MISSING_AUTH");
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", TokenB);
        using (var wrong = await client.GetAsync("/get_status", ct)) Check(wrong.StatusCode == HttpStatusCode.Forbidden, "NODE_TOKEN_ISOLATION");
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", TokenA);
        using (var response = await client.GetAsync("/get_login_info?echo=exact", ct))
        {
            var body = JsonNode.Parse(await response.Content.ReadAsStringAsync(ct))!;
            Check(response.IsSuccessStatusCode && body["echo"]!.GetValue<string>() == "exact" && body["data"]!["user_id"]!.GetValue<int>() == 42, "ROOT_HTTP");
        }
        using (var payload = new StringContent("{\"echo\":{\"token\":\"preserve\",\"a\":[null,1]}}", Encoding.UTF8, "application/json"))
        using (var response = await client.PostAsync("/get_status", payload, ct)) Check(JsonNode.Parse(await response.Content.ReadAsStringAsync(ct))!["echo"]!["token"]!.GetValue<string>() == "preserve", "JSON_ECHO");
        using (var form = new FormUrlEncodedContent(new Dictionary<string, string> { ["group_id"] = "123" }))
        using (var response = await client.PostAsync("/get_group_info", form, ct)) Check(response.IsSuccessStatusCode, "FORM");
        using (var escape = await client.GetAsync("/onebot/other/get_status", ct)) Check(escape.StatusCode == HttpStatusCode.NotFound, "NO_INSTANCE_ESCAPE");
        bool httpWsDenied = false;
        try { using var invalid = await Connect(http.Port, "/api", TokenA, ct); }
        catch (WebSocketException) { httpWsDenied = true; }
        Check(httpWsDenied, "HTTP_NO_WS");
        using var wsHttp = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{wsConfig.Port}") };
        wsHttp.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", TokenB);
        using (var invalid = await wsHttp.GetAsync("/api", ct)) Check(invalid.StatusCode == HttpStatusCode.NotFound, "WS_NO_HTTP_ACTIONS");
        using var ws = await Connect(wsConfig.Port, "/universal", TokenB, ct);
        Check((await Receive(ws, ct))!["sub_type"]!.GetValue<string>() == "connect", "LIFECYCLE");
        await manager.ApplyAsync(wsConfig.Id, ct); // Same revision must not disconnect.
        await Send(ws, "{\"action\":\"get_status\",\"echo\":[false,null]}", ct);
        var reply = (await ReadUntil(ws, x => x.ContainsKey("retcode"), ct)).Last();
        Check(reply["retcode"]!.GetValue<int>() == 0 && reply["echo"] is JsonArray, "SHARED_DISPATCHER");
        hub.OneBot("other", new JsonObject { ["post_type"] = "message", ["marker"] = "wrong-instance" });
        hub.OneBot("i", new JsonObject { ["post_type"] = "message_sent", ["marker"] = "self" });
        hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["self_id"] = 42, ["user_id"] = 42, ["marker"] = "self-by-id" });
        hub.OneBot("i", new JsonObject { ["post_type"] = "meta_event", ["meta_event_type"] = "heartbeat", ["marker"] = "global-heartbeat" });
        hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["user_id"] = 99, ["marker"] = "accepted" });
        var received = await ReadUntil(ws, x => x["marker"]?.ToString() == "accepted", ct);
        Check(received.All(x => x["marker"] is null || x["marker"]!.ToString() == "accepted"), "SELF_INSTANCE_HEARTBEAT_FILTER");
        long published = hub.GetStatistics().OneBot.Published;
        var beat = (await ReadUntil(ws, x => x["meta_event_type"]?.ToString() == "heartbeat", ct)).Last();
        Check(beat["interval"]!.GetValue<int>() == 1000 && hub.GetStatistics().OneBot.Published == published, "DIRECT_HEARTBEAT_NO_HUB_DUPLICATION");
        wsConfig = await store.SaveAsync(wsConfig with { AccessToken = TokenA }, wsConfig.Revision, ct);
        await manager.ApplyAsync(wsConfig.Id, ct); await Closed(ws, ct);
        bool oldDenied = false;
        try { using var old = await Connect(wsConfig.Port, "/api", TokenB, ct); } catch (WebSocketException) { oldDenied = true; }
        Check(oldDenied, "OLD_TOKEN_REVOKED");
        using (var replacement = await Connect(wsConfig.Port, "/api", TokenA, ct))
        {
            await Send(replacement, "{\"action\":\"get_status\",\"echo\":1}", ct);
            Check((await Receive(replacement, ct))!["retcode"]!.GetValue<int>() == 0, "REBIND_SAME_PORT");
            wsConfig = await store.SaveAsync(wsConfig with { InstanceId = "j" }, wsConfig.Revision, ct);
            await manager.ApplyAsync(wsConfig.Id, ct); await Closed(replacement, ct);
            using var account = await Connect(wsConfig.Port, "/universal", TokenA, ct);
            Check((await Receive(account, ct))!["self_id"]!.GetValue<int>() == 84, "REBIND_NEW_ACCOUNT_ID");
            hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["marker"] = "old-account" });
            hub.OneBot("j", new JsonObject { ["post_type"] = "message", ["marker"] = "new-account" });
            var accountEvents = await ReadUntil(account, x => x["marker"]?.ToString() == "new-account", ct);
            Check(accountEvents.All(x => x["marker"]?.ToString() != "old-account"), "REBIND_ACCOUNT_EVENT_ISOLATION");
            await Send(account, "{\"action\":\"get_login_info\",\"echo\":\"new-account\"}", ct);
            var accountReply = (await ReadUntil(account, x => x.ContainsKey("retcode"), ct)).Last();
            Check(accountReply["data"]!["user_id"]!.GetValue<int>() == 84, "REBIND_ACCOUNT_ACTION_ISOLATION");
            wsConfig = await store.SaveAsync(wsConfig with { Enabled = false }, wsConfig.Revision, ct);
            await manager.ApplyAsync(wsConfig.Id, ct); await Closed(account, ct);
        }
        Check(nodes.Snapshot().Single(x => x.Id == wsConfig.Id).State == "disabled", "DISABLED_STATUS");
        using (var rebind = new TcpListener(IPAddress.Loopback, wsConfig.Port)) { rebind.Start(); }
        await store.DeleteAsync(http.Id, http.Revision, ct); await manager.ApplyAsync(http.Id, ct);
        Check(nodes.Snapshot().All(x => x.Id != http.Id), "DELETE_REMOVES_STATUS");
        using (var rebind = new TcpListener(IPAddress.Loopback, http.Port)) { rebind.Start(); }

        using var occupied = new TcpListener(IPAddress.Loopback, 0); occupied.Start();
        var blocked = await store.SaveAsync(Config("occupied", "http_api") with { Port = ((IPEndPoint)occupied.LocalEndpoint).Port }, null, ct);
        await manager.ApplyAsync(blocked.Id, ct);
        Check(nodes.Snapshot().Single(x => x.Id == blocked.Id) is { State: "error", Error: "address_in_use" }, "SAFE_BIND_ERROR");
        occupied.Stop(); await manager.ApplyAsync(blocked.Id, ct);
        Check(nodes.Snapshot().Single(x => x.Id == blocked.Id).State == "listening", "RETRY_BIND_AFTER_ERROR");

        var dynamic = await store.SaveAsync(Config("dynamic-secret", "http_post") with { Enabled = false, Url = "http://127.0.0.1:1/", AccessToken = "new-dynamic-secret-token-1234" }, null, ct);
        hub.Publish("test", "i", new JsonObject { ["text"] = "new-dynamic-secret-token-1234" });
        Check(hub.SnapshotDiagnostics().Last().Data.Data["text"]!.GetValue<string>() == "[redacted]", "DYNAMIC_SECRET_READ");
        using var protectedEvents = hub.SubscribeOneBot();
        hub.OneBot("i", new JsonObject { ["text"] = dynamic.AccessToken });
        Check(protectedEvents.Error is HubGapException, "DYNAMIC_BUSINESS_SECRET_REJECT");
        var safeNodes = JsonSerializer.Serialize(nodes.Snapshot());
        Check(!safeNodes.Contains(TokenA) && !safeNodes.Contains(TokenB) && !safeNodes.Contains("new-dynamic"), "NODE_REDACTION");
        var heldStatus = new TaskCompletionSource<InstanceStatus>(TaskCreationOptions.RunContinuationsAsynchronously);
        runtime.StatusOverride = heldStatus.Task;
        var hanging = await store.SaveAsync(Config("pending-status", "reverse_ws") with { Url = "ws://127.0.0.1:1/reverse" }, null, ct);
        int statusCalls = runtime.StatusCalls;
        await manager.ApplyAsync(hanging.Id, ct);
        await Until(() => runtime.StatusCalls > statusCalls, ct);
        hanging = await store.SaveAsync(hanging with { Enabled = false }, hanging.Revision, ct);
        var closeTime = System.Diagnostics.Stopwatch.StartNew();
        await manager.ApplyAsync(hanging.Id, ct);
        Check(closeTime.Elapsed < TimeSpan.FromSeconds(4) && nodes.Snapshot().Single(x => x.Id == hanging.Id).State == "disabled", "BOUNDED_APPLY_IGNORED_RUNTIME_CANCELLATION");
        runtime.StatusOverride = null;
        heldStatus.SetException(new InvalidOperationException("test_late_runtime_failure"));
        Check(runtime.Mutations == 0, "NO_QQ_MUTATION");
        await manager.StopAsync(ct);
        using var afterStop = new TcpListener(IPAddress.Loopback, blocked.Port); afterStop.Start();
    }

    private sealed record PostCapture(string Path, string Authorization, string Signature, byte[] Body);
    private static async Task Workers(CancellationToken ct)
    {
        var captures = new ConcurrentQueue<PostCapture>();
        var reverseResponses = Channel.CreateUnbounded<(string Path, JsonObject Data)>();
        var handshakes = new ConcurrentQueue<(string Path, string Auth)>();
        int uncertainPosts = 0;
        var builder = WebApplication.CreateBuilder(); builder.Logging.ClearProviders(); builder.WebHost.UseUrls("http://127.0.0.1:0");
        await using var receiver = builder.Build(); receiver.UseWebSockets();
        receiver.MapPost("/{name}", async context =>
        {
            using var buffer = new MemoryStream(); await context.Request.Body.CopyToAsync(buffer, context.RequestAborted);
            byte[] bytes = buffer.ToArray(); var data = JsonNode.Parse(bytes)!;
            captures.Enqueue(new(context.Request.Path, context.Request.Headers.Authorization.ToString(), context.Request.Headers["X-Signature"].ToString(), bytes));
            if (data["marker"]?.ToString() == "uncertain")
            { Interlocked.Increment(ref uncertainPosts); await Task.Delay(TimeSpan.FromSeconds(4), context.RequestAborted); }
            context.Response.StatusCode = 204;
        });
        receiver.MapGet("/{name}", async context =>
        {
            using var ws = await context.WebSockets.AcceptWebSocketAsync();
            try
            {
                handshakes.Enqueue((context.Request.Path, context.Request.Headers.Authorization.ToString()));
                Check(context.Request.Headers["X-Self-ID"] == "42" && context.Request.Headers["X-Client-Role"] == "Universal", "REVERSE_IDENTIFICATION");
                Check((await Receive(ws, ct))!["sub_type"]!.GetValue<string>() == "connect", "REVERSE_LIFECYCLE");
                await Send(ws, "{\"action\":\"get_status\",\"echo\":{\"node\":\"reverse\"}}", ct);
                while (await Receive(ws, ct) is { } data) reverseResponses.Writer.TryWrite((context.Request.Path, data));
                await ws.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "done", ct);
            }
            catch (Exception) when (ct.IsCancellationRequested || ws.State != WebSocketState.Open) { }
        });
        await receiver.StartAsync(ct);
        string root = receiver.Urls.Single();
        var store = new MemoryStore(); var settings = Settings(); var runtime = new FakeRuntime();
        var hub = new EventHub(new EventHubOptions(), settings, store); var nodes = new OneBotNodeRegistry(settings);
        await using var manager = new OneBotConnectionManager(store, settings, runtime, new ActionDispatcher(runtime, hub), hub, nodes);
        var postA = await store.SaveAsync(Config("post-a", "http_post") with { Url = root + "/post-a", HttpSecret = "post-a-signature-secret" }, null, ct);
        var postB = await store.SaveAsync(Config("post-b", "http_post") with { Url = root + "/post-b", AccessToken = "", ReportSelfMessage = false }, null, ct);
        var reverseA = await store.SaveAsync(Config("reverse-a", "reverse_ws") with { Url = root.Replace("http://", "ws://") + "/reverse-a" }, null, ct);
        var reverseB = await store.SaveAsync(Config("reverse-b", "reverse_ws") with { Url = root.Replace("http://", "ws://") + "/reverse-b", AccessToken = TokenB, ReportSelfMessage = false }, null, ct);
        try
        {
            await manager.StartAsync(ct);
            await Until(() => nodes.Snapshot().Count(x => x.State == "connected") == 4, ct);
            var replies = new List<(string Path, JsonObject Data)>();
            while (replies.Count(x => x.Data.ContainsKey("retcode")) < 2) replies.Add(await reverseResponses.Reader.ReadAsync(ct));
            Check(replies.Where(x => x.Data.ContainsKey("retcode")).All(x => x.Data["retcode"]!.GetValue<int>() == 0 && x.Data["echo"]!["node"]!.ToString() == "reverse"), "MULTI_REVERSE_API");
            Check(handshakes.Any(x => x.Path == "/reverse-a" && x.Auth == "Bearer " + TokenA) && handshakes.Any(x => x.Path == "/reverse-b" && x.Auth == "Bearer " + TokenB), "REVERSE_NODE_TOKENS");
            await Until(() => captures.Any(x => x.Path == "/post-a") && captures.Any(x => x.Path == "/post-b"), ct);
            var signed = captures.First(x => x.Path == "/post-a");
            Check(signed.Authorization == "Bearer " + TokenA && signed.Signature == OneBotTransportService.SignHttpEvent(postA.HttpSecret, signed.Body), "POST_AUTH_AND_HMAC");
            var anonymous = captures.First(x => x.Path == "/post-b");
            Check(anonymous.Authorization == "" && anonymous.Signature == "", "OPTIONAL_POST_AUTH");
            hub.OneBot("i", new JsonObject { ["post_type"] = "message_sent", ["self_id"] = 42, ["marker"] = "self-message" });
            hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["self_id"] = 42, ["user_id"] = 99, ["marker"] = "incoming" });
            await Until(() => captures.Count(x => JsonNode.Parse(x.Body)!["marker"]?.ToString() == "incoming") == 2, ct);
            Check(captures.Count(x => JsonNode.Parse(x.Body)!["marker"]?.ToString() == "self-message") == 1, "POST_SELF_FILTER");
            var reverseEvents = new List<(string Path, JsonObject Data)>();
            while (reverseEvents.Count(x => x.Data["marker"]?.ToString() == "incoming") < 2) reverseEvents.Add(await reverseResponses.Reader.ReadAsync(ct));
            Check(reverseEvents.Count(x => x.Data["marker"]?.ToString() == "self-message") == 1, "REVERSE_SELF_FILTER");
            await Until(() => captures.Count(x => JsonNode.Parse(x.Body)!["meta_event_type"]?.ToString() == "heartbeat") >= 2, ct);
            Check(hub.GetStatistics().OneBot.Published == 2, "MULTI_NODE_HEARTBEATS_NOT_PUBLISHED");

            await store.DeleteAsync(postB.Id, postB.Revision, ct); await manager.ApplyAsync(postB.Id, ct);
            Check(nodes.Snapshot().All(x => x.Id != postB.Id), "POST_DELETE_STATUS");
            hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["user_id"] = 99, ["marker"] = "uncertain" });
            await Until(() => nodes.Snapshot().Any(x => x.Id == postA.Id && x.Failures > 0), ct);
            hub.OneBot("i", new JsonObject { ["post_type"] = "message", ["user_id"] = 99, ["marker"] = "after-timeout" });
            await Until(() => captures.Any(x => JsonNode.Parse(x.Body)!["marker"]?.ToString() == "after-timeout"), ct);
            Check(uncertainPosts == 1, "NO_AMBIGUOUS_POST_REPLAY");
            reverseA = await store.SaveAsync(reverseA with { AccessToken = TokenB }, reverseA.Revision, ct);
            await manager.ApplyAsync(reverseA.Id, ct);
            await Until(() => handshakes.Any(x => x.Path == "/reverse-a" && x.Auth == "Bearer " + TokenB), ct);
            Check(nodes.Snapshot().All(x => x.Id is "post-a" or "reverse-a" or "reverse-b"), "NO_GENERATED_CONFIG_NODE_IDS");
            Check(runtime.Mutations == 0, "WORKERS_NO_QQ_MUTATION");
        }
        finally { await manager.StopAsync(CancellationToken.None); await receiver.StopAsync(CancellationToken.None); }
    }

    private sealed class MemoryStore : IOneBotConnectionStore
    {
        private readonly object gate = new(); private readonly Dictionary<string, OneBotConnection> items = new();
        public IReadOnlyList<OneBotConnection> Snapshot() { lock (gate) return items.Values.ToArray(); }
        public Task<OneBotConnection> SaveAsync(OneBotConnection config, long? expectedRevision, CancellationToken ct = default)
        {
            lock (gate)
            {
                items.TryGetValue(config.Id, out var previous);
                if (previous?.Revision != expectedRevision) throw new Exception("TEST_REVISION_CONFLICT");
                var saved = config with { Revision = (previous?.Revision ?? 0) + 1 }; items[config.Id] = saved; return Task.FromResult(saved);
            }
        }
        public Task DeleteAsync(string id, long revision, CancellationToken ct = default)
        { lock (gate) { if (items[id].Revision != revision) throw new Exception("TEST_REVISION_CONFLICT"); items.Remove(id); } return Task.CompletedTask; }
    }
    private sealed class FakeRuntime : IRuntimeManager
    {
        public int Mutations;
        public int StatusCalls;
        public Task<InstanceStatus>? StatusOverride;
        public Task<JsonNode?> InvokeAsync(string id, string action, JsonObject parameters, CancellationToken ct = default) => Task.FromResult<JsonNode?>(action switch
        {
            "get_status" => new JsonObject { ["online"] = true, ["good"] = true },
            "get_login_info" => new JsonObject { ["user_id"] = id == "j" ? 84 : 42, ["nickname"] = "Tong" },
            "get_group_info" => new JsonObject { ["group_id"] = 123 },
            _ => throw new NotSupportedException()
        });
        public Task<InstanceStatus> GetStatusAsync(string id, CancellationToken ct = default)
        {
            Interlocked.Increment(ref StatusCalls);
            return StatusOverride ?? Task.FromResult(new InstanceStatus(id, "Tong", Profiles.Linux,
            new DeviceIdentity { Name = "test", Model = "test", GuidHex = "", AndroidId = "", SignDeviceId = "" },
            id == "j" ? 84 : 42, "Tong", "online", true, true, true, true, null, true));
        }
        public async Task<IReadOnlyList<InstanceStatus>> ListAsync(CancellationToken ct = default) => [await GetStatusAsync("i", ct)];
        public Task StartAsync(string id, CancellationToken ct = default) { Interlocked.Increment(ref Mutations); throw new Exception("QQ_START_FORBIDDEN"); }
        public Task StopAsync(string id, bool logout = false, CancellationToken ct = default) { Interlocked.Increment(ref Mutations); throw new Exception("QQ_STOP_FORBIDDEN"); }
        public Task<byte[]> GetQrAsync(string id, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<InstanceRecord> SnapshotAsync(string id, bool stopSource, CancellationToken ct = default) => throw new NotSupportedException();
    }
}
