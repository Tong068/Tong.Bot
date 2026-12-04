using System.Net;
using System.Net.Http.Headers;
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

public static class OneBotChecks
{
    public static async Task RunAsync()
    {
        await Actions();
        await Hubs();
        await HubSecurity();
        await Transports();
        Console.WriteLine("PASS OneBot actions/runtime contract, strict image/reply, exact echo, activity redaction, uncertain timeout, byte/count bounded hub/replay, source redaction/control characters, HTTP/WS/auth, reverse WS, signed POST, heartbeat, redirect refusal");
    }
    private static void Check(bool condition, string code)
    { if (!condition) throw new Exception("ONEBOT_" + code); }
    private static int Code(JsonObject result) => result["retcode"]!.GetValue<int>();
    private static JsonObject Obj(string json) => JsonNode.Parse(json)!.AsObject();

    private static async Task Actions()
    {
        var runtime = new FakeRuntime();
        var hub = new EventHub();
        var dispatcher = new ActionDispatcher(runtime, hub);
        JsonNode echo = JsonNode.Parse("{\"nested\":[1,null,true,\"x\"]}")!;
        string[] reads = ["get_login_info", "get_status", "get_version_info", "get_friend_list", "get_group_list", "get_group_info", "get_group_member_list", "get_group_member_info"];
        foreach (string action in reads)
        {
            var p = new JsonObject();
            if (action is "get_group_info" or "get_group_member_list" or "get_group_member_info") p["group_id"] = "123";
            if (action == "get_group_member_info") p["user_id"] = "456";
            var response = await dispatcher.DispatchAsync("i", action, p, echo);
            Check(Code(response) == 0 && runtime.Action == action && JsonNode.DeepEquals(echo, response["echo"]), "REAL_INVOKE_" + action);
        }
        var message = Obj("{\"user_id\":\"123\",\"message\":\"a&amp;&#91;[CQ:at,qq=all][CQ:face,id=0]\"}");
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", message, echo)) == 0, "CQ_SEND");
        var segments = runtime.Parameters!["message"]!.AsArray();
        Check(segments.Count == 3 && segments[0]!["data"]!["text"]!.GetValue<string>() == "a&[", "CQ_ESCAPE");
        Check(message["message"] is JsonValue, "INPUT_MUTATED");
        Check(Code(await dispatcher.DispatchAsync("i", "send_group_msg", Obj("{\"group_id\":123,\"message\":{\"type\":\"face\",\"data\":{\"id\":1}}}"))) == 0, "SINGLE_SEGMENT");
        Check(Code(await dispatcher.DispatchAsync("i", "send_msg", Obj("{\"user_id\":123,\"message\":[{\"type\":\"text\",\"data\":{\"text\":\"x\"}}]}"))) == 0, "SEND_MSG");
        Check(runtime.Parameters!["message_type"]!.GetValue<string>() == "private", "INFER_TYPE");
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":123,\"message\":\"[CQ:image,file=x]\",\"auto_escape\":\"true\"}"))) == 0, "AUTO_ESCAPE");
        Check(runtime.Parameters!["message"]![0]!["data"]!["text"]!.GetValue<string>() == "[CQ:image,file=x]", "AUTO_ESCAPE_LITERAL");
        var activity = hub.SnapshotDiagnostics().Last().Data;
        Check(activity.Kind == "activity" && activity.Data["retcode"]!.GetValue<int>() == 0 && activity.Data["duration_ms"]!.GetValue<long>() >= 0 &&
            !activity.Data.ToJsonString().Contains("CQ:image") && activity.Data["params"] is null, "ACTIVITY_REDACTED");
        var catalog = dispatcher.Catalog.Single(x => x.Action == "send_msg");
        Check(catalog.Parameters["message"]!["messageSegments"]!.AsArray().Count == 5 &&
            catalog.Example["user_id"]!.GetValue<string>().StartsWith('<') && catalog.Returns["data"]!["message_id"] is not null, "CATALOG");
        const string png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
        var image = new JsonObject { ["user_id"] = 1, ["message"] = new JsonObject { ["type"] = "image", ["data"] = new JsonObject { ["file"] = "base64://" + png } } };
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", image)) == 0, "BASE64_IMAGE");
        byte[] boundaryImage = new byte[512 * 1024]; Convert.FromBase64String(png).CopyTo(boundaryImage, 0);
        var boundaryMessage = (JsonObject)image.DeepClone(); boundaryMessage["message"]!["data"]!["file"] = "base64://" + Convert.ToBase64String(boundaryImage);
        Check(boundaryMessage["message"]!["data"]!["file"]!.GetValue<string>().Length == 699061 &&
            Code(await dispatcher.DispatchAsync("i", "send_private_msg", boundaryMessage)) == 0, "EXACT_IMAGE_512KIB");
        var badImage = (JsonObject)image.DeepClone(); badImage["message"]!["data"]!["file"] = "base64://AA==";
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", badImage)) == 1404, "IMAGE_MAGIC");
        badImage["message"]!["data"]!["file"] = "base64://%%%=";
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", badImage)) == 1400, "IMAGE_BASE64");
        badImage["message"]!["data"]!["file"] = "base64://" + Convert.ToBase64String(new byte[512 * 1024 + 1]);
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", badImage)) == 1400, "IMAGE_LIMIT");
        foreach (string source in new[] { "https://never.example/a.png", "file:///tmp/a.png", "C:/a.png" })
        {
            badImage["message"]!["data"]!["file"] = source;
            Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", badImage)) == 1404, "IMAGE_SOURCE");
        }
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"[CQ:reply,id=-2147483648]x\"}"))) == 0, "REPLY_INT32");
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"[CQ:reply,id=2147483648]x\"}"))) == 1400, "REPLY_RANGE");
        foreach (int replyId in new[] { int.MinValue, -1, 0, int.MaxValue })
        {
            var replyMessage = new JsonObject { ["user_id"] = 1, ["message"] = new JsonObject { ["type"] = "reply", ["data"] = new JsonObject { ["id"] = replyId } } };
            Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", replyMessage)) == 0 &&
                runtime.Parameters!["message"]![0]!["data"]!["id"]!.GetValue<string>() == replyId.ToString(System.Globalization.CultureInfo.InvariantCulture), "SIGNED_REPLY_NORMALIZATION");
        }
        var unicodeText = new JsonObject { ["user_id"] = 1, ["message"] = new string('中', 11000) };
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", unicodeText)) == 1400, "RUNTIME_UTF8_LIMIT");
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"[CQ:face,id=65536]\"}"))) == 1400, "RUNTIME_FACE_LIMIT");
        var excessSegments = new JsonArray(Enumerable.Range(0, 101).Select(_ => (JsonNode)new JsonObject { ["type"] = "text", ["data"] = new JsonObject { ["text"] = "x" } }).ToArray());
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", new JsonObject { ["user_id"] = 1, ["message"] = excessSegments })) == 1400, "RUNTIME_SEGMENT_LIMIT");
        string[] invalid = [
            "{\"user_id\":0,\"message\":\"x\"}", "{\"user_id\":1.5,\"message\":\"x\"}",
            "{\"user_id\":\"+1\",\"message\":\"x\"}", "{\"user_id\":\"9223372036854775808\",\"message\":\"x\"}",
            "{\"user_id\":1,\"message\":\"[CQ:face,id=1,id=2]\"}",
            "{\"user_id\":1,\"message\":\"[CQ:face,id=1\"}",
            "{\"user_id\":1,\"message\":\"x\",\"extra\":true}",
            "{\"user_id\":1,\"message\":[]}", "{\"user_id\":1,\"message\":null}",
            "{\"user_id\":1,\"message\":{\"type\":\"text\",\"data\":{\"text\":\"x\",\"extra\":\"y\"}}}",
            "{\"user_id\":1,\"message\":\"x\",\"auto_escape\":\"perhaps\"}"
        ];
        int calls = runtime.Calls;
        foreach (string json in invalid) Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj(json))) == 1400, "STRICT_" + json);
        Check(runtime.Calls == calls, "INVALID_REACHED_RUNTIME");
        Check(Code(await dispatcher.DispatchAsync("i", "send_msg", Obj("{\"user_id\":1,\"group_id\":2,\"message\":\"x\"}"))) == 1400, "AMBIGUOUS_TARGET");
        Check(Code(await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"[CQ:image,file=https://never.example/x]\"}"))) == 1404, "UNSUPPORTED_SEGMENT");
        foreach (JsonNode? exactEcho in new JsonNode?[] { null, JsonValue.Create("Bearer hidden\u001b\n"), JsonValue.Create(long.MinValue), JsonValue.Create(false),
            new JsonArray(1, null, "x"), Obj("{\"access_token\":\"must-remain-in-echo\",\"nested\":[1,null]}") })
        {
            var unknown = await dispatcher.DispatchAsync("i", "unknown", new(), exactEcho);
            Check(Code(unknown) == 1404 && JsonNode.DeepEquals(exactEcho, unknown["echo"]), "UNKNOWN_EXACT_ECHO");
            Check(!hub.SnapshotDiagnostics().Last().Data.Data.ToJsonString().Contains("must-remain"), "ECHO_NOT_LOGGED");
        }
        runtime.Handler = (_, _, _) => throw new NotSupportedException();
        Check(Code(await dispatcher.DispatchAsync("i", "get_friend_list", new())) == 1404, "UNSUPPORTED_RUNTIME");
        runtime.Handler = (_, _, _) => Task.FromResult<JsonNode?>(new JsonObject());
        var missingReceipt = await dispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"x\"}"));
        Check(Code(missingReceipt) == 1500 && missingReceipt["message"]!.GetValue<string>().Contains("unknown"), "MISSING_RECEIPT");
        var completion = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        runtime.Handler = (_, _, _) => completion.Task;
        var shortDispatcher = new ActionDispatcher(runtime, new EventHub()) { ActionTimeout = TimeSpan.FromMilliseconds(25) };
        var timedOut = await shortDispatcher.DispatchAsync("i", "send_private_msg", Obj("{\"user_id\":1,\"message\":\"x\"}"), echo);
        Check(Code(timedOut) == 1504 && timedOut["message"]!.GetValue<string>().Contains("outcome_unknown") && JsonNode.DeepEquals(echo, timedOut["echo"]), "TIMEOUT_UNKNOWN");
        completion.SetResult(new JsonObject { ["message_id"] = 5 });
    }

    private static async Task Hubs()
    {
        var hub = new EventHub(new EventHubOptions { HistoryCapacity = 2, SubscriberCapacity = 2 });
        using var diagnostics = hub.SubscribeDiagnostics();
        using var business = hub.SubscribeOneBot();
        var original = new JsonObject { ["value"] = 1 };
        hub.OneBot("i", original); original["value"] = 9;
        var item = await business.Reader.ReadAsync();
        Check(item.Data["value"]!.GetValue<int>() == 1, "PUBLISH_CLONE");
        item.Data["value"] = 5;
        Check(hub.SnapshotOneBot()[0].Data["value"]!.GetValue<int>() == 1, "SUBSCRIBER_CLONE");
        hub.OneBot("i", new()); hub.OneBot("i", new()); hub.OneBot("i", new());
        Check(business.Error is HubGapException && business.Disconnected.IsCancellationRequested && business.DroppedCount == 3 && business.QueuedBytes == 0, "BUSINESS_OVERFLOW");
        Check(diagnostics.DroppedCount == 2 && diagnostics.Error is null, "DIAGNOSTIC_DROP_COUNT");
        using var gap = hub.SubscribeOneBot(0);
        Check(gap.Error is HubGapException && gap.DroppedCount == 2, "REPLAY_GAP");
        using var replay = hub.SubscribeOneBot(2);
        Check((await replay.Reader.ReadAsync()).Sequence == 3 && (await replay.Reader.ReadAsync()).Sequence == 4, "ORDERED_REPLAY");
        hub.OneBot("i", new()); Check((await replay.Reader.ReadAsync()).Sequence == 5, "REPLAY_LIVE");
        using var future = hub.SubscribeOneBot(999);
        Check(future.Error is HubGapException, "INVALID_CURSOR");
        using var qq = hub.SubscribeQq();
        var log = new QqLog(DateTimeOffset.UtcNow, "i", 1, "in", "message", "private", 2, "", 2, "n", "hello");
        hub.Qq(log);
        Check((await qq.Reader.ReadAsync()).Data == log, "QQ_SUBSCRIPTION");
        var last = hub.SnapshotDiagnostics().Last();
        Check(last.Data.Kind == "qq_log" && last.Data.Sequence == last.Sequence && last.Data.Data["summary"]!.GetValue<string>() == "hello", "UNIFIED_CURSOR");
        Check(hub.GetStatistics().OneBot.Retained == 2 && hub.GetStatistics().OneBot.SlowConsumerDisconnects == 1, "BOUNDED_STATS");
        var concurrent = new EventHub(new EventHubOptions { HistoryCapacity = 100, SubscriberCapacity = 100 });
        using var read = concurrent.SubscribeOneBot(0);
        await Task.WhenAll(Enumerable.Range(0, 100).Select(n => Task.Run(() => concurrent.OneBot("i", new JsonObject { ["n"] = n }))));
        for (int i = 1; i <= 100; i++) Check((await read.Reader.ReadAsync()).Sequence == i, "CONCURRENT_ORDER");
    }

    private static async Task HubSecurity()
    {
        var shortSecretSettings = new ClientSettings
        {
            DataDirectory = Path.GetTempPath(), AdminOrigin = "http://127.0.0.1", SignToken = "Tong"
        };
        var brandHub = new EventHub(new EventHubOptions(), shortSecretSettings);
        using var brandEvents = brandHub.SubscribeOneBot(instanceId: "Tong");
        var inbound = Obj("{\"post_type\":\"message\",\"message_type\":\"private\",\"message\":[{\"type\":\"text\",\"data\":{\"text\":\"Tong 入站验收\"}}],\"raw_message\":\"Tong 入站验收\",\"sender\":{\"nickname\":\"Tong\"}}");
        brandHub.OneBot("Tong", inbound);
        Check(brandEvents.Error is null && brandEvents.Reader.TryRead(out var acceptedBrand) &&
            acceptedBrand.InstanceId == "Tong" && JsonNode.DeepEquals(acceptedBrand.Data, inbound), "SHORT_SECRET_BUSINESS_PRESERVED");
        Check(brandHub.GetStatistics().OneBot.Rejected == 0 &&
            JsonNode.DeepEquals(brandHub.SnapshotOneBot("Tong").Single().Data, inbound) &&
            JsonNode.DeepEquals(brandHub.SnapshotDiagnostics("Tong").Single().Data.Data, inbound), "SHORT_SECRET_SNAPSHOTS_PRESERVED");
        var brandLog = new QqLog(DateTimeOffset.UtcNow, "Tong", 1, "in", "message", "private", 2, "Tong", 3, "Tong", "Tong 入站验收");
        brandHub.Qq(brandLog);
        Check(brandHub.SnapshotQq("Tong").Single().Data == brandLog &&
            brandHub.SnapshotDiagnostics("Tong").Last().Data.Data["summary"]!.GetValue<string>() == brandLog.Summary, "SHORT_SECRET_QQ_PRESERVED");
        brandHub.Publish("check", "Tong", new JsonObject
        {
            ["sign_token"] = "Tong", ["message"] = "sign_token=Tong", ["name"] = "Tong"
        });
        var explicitCredentials = brandHub.SnapshotDiagnostics("Tong").Last().Data.Data;
        Check(explicitCredentials["sign_token"]!.GetValue<string>() == "[redacted]" &&
            explicitCredentials["message"]!.GetValue<string>() == "[credential redacted]" &&
            explicitCredentials["name"]!.GetValue<string>() == "Tong", "SHORT_SECRET_EXPLICIT_CREDENTIAL_REDACTED");
        brandHub.Qq(brandLog with { Summary = "sign_token=Tong" });
        Check(brandHub.SnapshotQq("Tong").Last().Data.Summary == "[credential redacted]", "SHORT_SECRET_QQ_CREDENTIAL_REDACTED");
        brandHub.OneBot("Tong", new JsonObject { ["sign_token"] = "Tong" });
        Check(brandEvents.Error is HubGapException forbidden && forbidden.Code == "sensitive_event", "SHORT_SECRET_SENSITIVE_FIELD_REJECTED");

        var options = new EventHubOptions
        {
            HistoryCapacity = 100, SubscriberCapacity = 100, MaxEventBytes = 2048,
            HistoryByteCapacity = 1800, SubscriberByteCapacity = 900, TotalSubscriberByteCapacity = 1800
        };
        var hub = new EventHub(options);
        using var slow = hub.SubscribeOneBot();
        var payload = new JsonObject { ["text"] = new string('x', 400) };
        hub.OneBot("i", payload);
        long firstBytes = slow.QueuedBytes;
        Check(firstBytes > 400 && firstBytes <= 900, "QUEUE_BYTE_CHARGE");
        hub.OneBot("i", payload);
        Check(slow.Error is HubGapException && slow.QueuedBytes == 0 && hub.GetStatistics().OneBot.QueuedBytes == 0, "BYTE_OVERFLOW_RELEASE");
        using var fast = hub.SubscribeOneBot();
        for (int i = 0; i < 8; i++)
        {
            hub.OneBot("i", payload);
            Check((await fast.Reader.ReadAsync()).Data["text"]!.GetValue<string>().Length == 400, "BYTEBOUND_READ");
            Check(fast.QueuedBytes == 0, "READ_RELEASES_BUDGET");
        }
        Check(hub.GetStatistics().OneBot.RetainedBytes <= 1800 && hub.GetStatistics().OneBot.Evicted > 0, "HISTORY_BYTE_EVICTION");
        using var gap = hub.SubscribeOneBot(0);
        Check(gap.Error is HubGapException, "BYTE_EVICTION_CURSOR_GAP");
        using var diagnostics = hub.SubscribeDiagnostics();
        hub.Publish("check", "i", payload); hub.Publish("check", "i", payload);
        Check(diagnostics.Error is null && diagnostics.DroppedCount == 1 && diagnostics.QueuedBytes <= 900, "DIAGNOSTIC_BYTE_DROP");
        diagnostics.Dispose();
        Check(diagnostics.QueuedBytes == 0 && hub.GetStatistics().Diagnostics.QueuedBytes == 0, "DISPOSE_BYTE_RELEASE");

        var totalHub = new EventHub(new EventHubOptions { SubscriberByteCapacity = 900, TotalSubscriberByteCapacity = 900 });
        using var first = totalHub.SubscribeOneBot(); using var second = totalHub.SubscribeOneBot();
        totalHub.OneBot("i", payload);
        Check(totalHub.GetStatistics().OneBot.QueuedBytes <= 900 && new[] { first, second }.Count(x => x.Error is not null) == 1, "TOTAL_QUEUE_BYTE_BOUND");

        var settings = new ClientSettings { DataDirectory = Path.GetTempPath(), AdminOrigin = "http://127.0.0.1", OneBotToken = "test-configured-token", SignToken = "test-sign-secret", HttpEventSecret = "test-hmac-secret" };
        var secure = new EventHub(new EventHubOptions(), settings);
        secure.Publish("check", "i", Obj("{\"nested\":{\"access_token\":\"unknown-value\",\"password\":\"other\",\"tickets\":{\"a1\":\"hidden\"}},\"message\":\"Bearer abc password=def token=xyz test-sign-secret\"}"));
        var safe = secure.SnapshotDiagnostics().Single().Data.Data;
        Check(safe["nested"]!["access_token"]!.GetValue<string>() == "[redacted]" && safe["nested"]!["tickets"]!.GetValue<string>() == "[redacted]", "KEYED_REDACTION");
        Check(!safe.ToJsonString().Contains("unknown-value") && !safe.ToJsonString().Contains("test-sign-secret") &&
            !safe.ToJsonString().Contains("abc") && !safe.ToJsonString().Contains("def") && !safe.ToJsonString().Contains("xyz"), "FREE_TEXT_REDACTION");
        secure.Qq(new QqLog(DateTimeOffset.UtcNow, "i", 1, "in", "message", "private", 2, "n\u001b[31m", 3, "n\u202e", "hello\n\u0000test-configured-token base64://AAAA"));
        var qq = secure.SnapshotQq().Single().Data;
        Check(!qq.ChatName.Any(char.IsControl) && !qq.SenderName.Contains('\u202e') && !qq.Summary.Contains("test-configured-token") &&
            !qq.Summary.Contains("base64://AAAA") && qq.Summary.Contains("\\u000a"), "QQ_SOURCE_SANITIZATION");
        using var business = secure.SubscribeOneBot();
        var protocol = new JsonObject { ["message"] = "hello\n\u001b\u202e" };
        secure.OneBot("i", protocol);
        Check(JsonNode.DeepEquals((await business.Reader.ReadAsync()).Data, protocol), "PROTOCOL_TEXT_UNCHANGED");
        Check(secure.SnapshotDiagnostics().Last().Data.Data["message"]!.GetValue<string>().Contains("\\u001b"), "PROTOCOL_LOG_CONTROL_ESCAPE");
        secure.OneBot("i", new JsonObject { ["message"] = "test-configured-token" });
        Check(business.Error is HubGapException sensitive && sensitive.Code == "sensitive_event" && secure.GetStatistics().OneBot.Rejected == 1, "BUSINESS_SECRET_REJECTED");
        using var recover = secure.SubscribeOneBot(1);
        Check(recover.Error is HubGapException, "REJECTED_EVENT_CURSOR_GAP");
        using var next = secure.SubscribeOneBot();
        secure.OneBot("i", new JsonObject { ["nested"] = new JsonObject { ["authorization"] = "unknown-secret" } });
        Check(next.Error is HubGapException keyed && keyed.Code == "sensitive_event", "BUSINESS_KEYED_SECRET_REJECTED");
        using var oversize = hub.SubscribeOneBot();
        hub.OneBot("i", new JsonObject { ["text"] = new string('x', 4096) });
        Check(oversize.Error is HubGapException large && large.Code == "event_too_large" && hub.GetStatistics().OneBot.Rejected == 1, "OVERSIZE_EVENT_REJECTED");
        hub.Publish("oversize", "i", new JsonObject { ["text"] = new string('x', 4096) });
        Check(hub.GetStatistics().Diagnostics.Rejected >= 1, "OVERSIZE_DIAGNOSTIC_COUNT");
        JsonObject deep = new(); var cursor = deep;
        for (int i = 0; i < 40; i++) { var child = new JsonObject(); cursor["child"] = child; cursor = child; }
        using var depth = secure.SubscribeOneBot(); secure.OneBot("i", deep);
        Check(depth.Error is HubGapException complex && complex.Code == "event_too_complex", "EVENT_DEPTH_REJECTED");
    }

    private static WebApplicationBuilder Builder()
    {
        var builder = WebApplication.CreateBuilder(new WebApplicationOptions { EnvironmentName = "Testing" });
        builder.Logging.ClearProviders();
        builder.WebHost.UseUrls("http://127.0.0.1:0");
        return builder;
    }
    private static async Task Transports()
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        var ct = timeout.Token;
        var posts = Channel.CreateUnbounded<(byte[] Bytes, string Signature, string Self)>();
        var reverseReady = new TaskCompletionSource<JsonObject>(TaskCreationOptions.RunContinuationsAsynchronously);
        int redirect = 0, unexpectedRedirectHits = 0, reverseConnections = 0;
        var receiverBuilder = Builder();
        await using var receiver = receiverBuilder.Build();
        receiver.UseWebSockets();
        receiver.MapPost("/capture", async context =>
        {
            using var buffer = new MemoryStream();
            await context.Request.Body.CopyToAsync(buffer, ct);
            posts.Writer.TryWrite((buffer.ToArray(), context.Request.Headers["X-Signature"].ToString(), context.Request.Headers["X-Self-ID"].ToString()));
            if (Volatile.Read(ref redirect) != 0) { context.Response.StatusCode = 307; context.Response.Headers.Location = "/must-not-follow"; }
            else context.Response.StatusCode = 204;
        });
        receiver.MapPost("/must-not-follow", () => { Interlocked.Increment(ref unexpectedRedirectHits); return Results.NoContent(); });
        receiver.MapGet("/reverse", async context =>
        {
            Interlocked.Increment(ref reverseConnections);
            try
            {
                Check(context.Request.Headers["Authorization"] == "Bearer test-token" && context.Request.Headers["X-Self-ID"] == "42" &&
                    context.Request.Headers["X-Client-Role"] == "Universal", "REVERSE_HEADERS");
                using var ws = await context.WebSockets.AcceptWebSocketAsync();
                var lifecycle = await Receive(ws, ct);
                Check(lifecycle["sub_type"]!.GetValue<string>() == "connect", "REVERSE_CONNECT");
                await Send(ws, "{\"action\":\"get_status\",\"echo\":[1,null]}", ct);
                while (ws.State == WebSocketState.Open)
                {
                    var next = await Receive(ws, ct);
                    if (next.ContainsKey("retcode")) reverseReady.TrySetResult(next);
                }
            }
            catch (Exception e) { reverseReady.TrySetException(e); }
        });
        await receiver.StartAsync(ct);
        string callback = receiver.Urls.Single();
        var builder = Builder();
        builder.Services.AddSingleton(new ClientSettings
        {
            DataDirectory = Path.GetTempPath(), AdminOrigin = "http://127.0.0.1", OneBotInstanceId = "i", OneBotToken = "test-token",
            ReverseWebSocketUrl = callback.Replace("http://", "ws://") + "/reverse", HttpEventUrl = callback + "/capture", HttpEventSecret = "test-secret"
        });
        var fake = new FakeRuntime();
        builder.Services.AddSingleton<IRuntimeManager>(fake);
        builder.Services.AddSingleton(new OneBotTransportOptions { HeartbeatInterval = TimeSpan.FromMilliseconds(200), ReconnectInterval = TimeSpan.FromMilliseconds(100) });
        builder.Services.AddOneBot();
        await using var app = builder.Build();
        app.UseWebSockets(); app.MapOneBot();
        await app.StartAsync(ct);
        try
        {
            using var client = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false, UseProxy = false }) { BaseAddress = new Uri(app.Urls.Single()) };
            using (var missing = await client.GetAsync("/get_status", ct)) Check(missing.StatusCode == HttpStatusCode.Unauthorized, "AUTH_MISSING");
            client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", "wrong");
            using (var wrong = await client.GetAsync("/get_status", ct)) Check(wrong.StatusCode == HttpStatusCode.Forbidden, "AUTH_WRONG");
            client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", "test-token");
            using (var response = await client.GetAsync("/onebot/i/get_login_info?echo=hi", ct))
            {
                var body = Obj(await response.Content.ReadAsStringAsync(ct));
                Check(response.IsSuccessStatusCode && body["echo"]!.GetValue<string>() == "hi" && body["data"]!["user_id"]!.GetValue<int>() == 42, "HTTP_QUERY");
            }
            using (var form = new FormUrlEncodedContent(new Dictionary<string, string> { ["user_id"] = "1", ["message"] = "hello" }))
            using (var response = await client.PostAsync("/send_private_msg", form, ct)) Check(response.IsSuccessStatusCode && Code(Obj(await response.Content.ReadAsStringAsync(ct))) == 0, "HTTP_FORM");
            using (var json = new StringContent("{\"group_id\":2,\"message\":\"hello\",\"echo\":{\"x\":null}}", Encoding.UTF8, "application/json"))
            using (var response = await client.PostAsync("/send_group_msg", json, ct)) Check(Obj(await response.Content.ReadAsStringAsync(ct))["echo"] is JsonObject, "HTTP_JSON_ECHO");
            using (var duplicate = new StringContent("{\"user_id\":1,\"user_id\":2,\"message\":\"x\"}", Encoding.UTF8, "application/json"))
            using (var response = await client.PostAsync("/send_private_msg", duplicate, ct)) Check(response.StatusCode == HttpStatusCode.BadRequest, "DUPLICATE_JSON");
            using (var response = await client.GetAsync("/get_status?x=1&x=2", ct)) Check(response.StatusCode == HttpStatusCode.BadRequest, "DUPLICATE_QUERY");
            using (var conflicting = new StringContent("{\"user_id\":1,\"message\":\"x\"}", Encoding.UTF8, "application/json"))
            using (var response = await client.PostAsync("/send_private_msg?user_id=2", conflicting, ct)) Check(response.StatusCode == HttpStatusCode.BadRequest, "CONFLICTING_PARAMETER_SOURCES");
            using (var conflictingToken = await client.GetAsync("/get_status?access_token=wrong", ct)) Check(conflictingToken.StatusCode == HttpStatusCode.Forbidden, "CONFLICTING_TOKENS");
            client.DefaultRequestHeaders.Authorization = null;
            client.DefaultRequestHeaders.Add("Cookie", "tong_admin=fake-session");
            using (var cookieOnly = await client.GetAsync("/get_status", ct)) Check(cookieOnly.StatusCode == HttpStatusCode.Unauthorized, "ADMIN_COOKIE_NOT_ONEBOT_AUTH");
            using (var queryToken = await client.GetAsync("/get_status?access_token=test-token", ct)) Check(queryToken.IsSuccessStatusCode, "QUERY_TOKEN");
            client.DefaultRequestHeaders.Remove("Cookie");
            client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", "test-token");
            using (var content = new StringContent("{}"))
            using (var response = await client.PostAsync("/get_status", content, ct)) Check((int)response.StatusCode == 406, "CONTENT_TYPE");
            using (var response = await client.GetAsync("/unsupported", ct)) Check(response.StatusCode == HttpStatusCode.NotFound, "HTTP_UNSUPPORTED");
            foreach (string path in new[] { "/api", "/event", "/", "/onebot/i/universal" })
            {
                using var ws = new ClientWebSocket();
                await ws.ConnectAsync(new Uri(app.Urls.Single().Replace("http://", "ws://") + path + "?access_token=test-token"), ct);
                if (path != "/api") Check((await Receive(ws, ct))["sub_type"]!.GetValue<string>() == "connect", "FORWARD_CONNECT");
                if (path != "/event")
                {
                    await Send(ws, "{\"action\":\"get_status\",\"echo\":{\"nested\":[true,null]}}", ct);
                    JsonObject response;
                    do { response = await Receive(ws, ct); } while (!response.ContainsKey("retcode"));
                    Check(Code(response) == 0 && response["echo"]!["nested"] is JsonArray, "WS_ECHO");
                    await Send(ws, "{\"action\":\"unsupported\",\"echo\":null}", ct);
                    do { response = await Receive(ws, ct); } while (!response.ContainsKey("retcode"));
                    Check(Code(response) == 1404 && response.ContainsKey("echo") && response["echo"] is null, "WS_UNSUPPORTED_NULL_ECHO");
                    var preservedEcho = Obj("{\"token\":\"test-token\",\"text\":\"\\u001b\\n\",\"n\":-2147483648}");
                    await Send(ws, new JsonObject { ["action"] = "unknown", ["echo"] = preservedEcho.DeepClone() }.ToJsonString(), ct);
                    do { response = await Receive(ws, ct); } while (!response.ContainsKey("retcode"));
                    Check(Code(response) == 1404 && JsonNode.DeepEquals(response["echo"], preservedEcho), "WS_UNKNOWN_EXACT_SECRET_ECHO");
                    await Send(ws, "{\"action\":\"get_status\",\"params\":[]}", ct);
                    do { response = await Receive(ws, ct); } while (!response.ContainsKey("retcode"));
                    Check(Code(response) == 1400, "WS_INVALID_PARAMS");
                }
                else Check((await Receive(ws, ct))["meta_event_type"]!.GetValue<string>() == "heartbeat", "HEARTBEAT");
                await ws.CloseAsync(WebSocketCloseStatus.NormalClosure, "test_done", ct);
            }
            using (var rejectedWs = new ClientWebSocket())
            {
                rejectedWs.Options.SetRequestHeader("Authorization", "Bearer wrong");
                bool rejected = false;
                try { await rejectedWs.ConnectAsync(new Uri(app.Urls.Single().Replace("http://", "ws://") + "/api"), ct); }
                catch (WebSocketException) { rejected = true; }
                Check(rejected, "WS_INVALID_TOKEN");
            }
            var reverse = await reverseReady.Task.WaitAsync(ct);
            Check(Code(reverse) == 0 && reverse["echo"] is JsonArray, "REVERSE_API");
            var posted = await posts.Reader.ReadAsync(ct);
            Check(posted.Self == "42" && posted.Signature == OneBotTransportService.SignHttpEvent("test-secret", posted.Bytes), "POST_HMAC");
            Check(Obj(Encoding.UTF8.GetString(posted.Bytes))["sub_type"]!.GetValue<string>() == "enable", "POST_ENABLE");
            Check(OneBotTransportService.SignHttpEvent("key", Encoding.UTF8.GetBytes("The quick brown fox jumps over the lazy dog")) ==
                "sha1=de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9", "HMAC_KNOWN_VECTOR");
            Volatile.Write(ref redirect, 1);
            var nodes = app.Services.GetRequiredService<OneBotNodeRegistry>();
            Check(nodes.Snapshot().Any(x => x.Id == "http_api" && x.State == "listening") &&
                nodes.Snapshot().Any(x => x.Id == "forward_ws" && x.State == "listening"), "LISTENING_NODES");
            while (!nodes.Snapshot().Any(x => x.Transport == "http_post" && x.Failures > 0)) await Task.Delay(30, ct);
            Check(unexpectedRedirectHits == 0, "REDIRECT_FOLLOWED");
            string snapshot = JsonSerializer.Serialize(nodes.Snapshot());
            Check(!snapshot.Contains("test-token") && !snapshot.Contains("test-secret") && !snapshot.Contains(callback), "NODE_SECRETS");
            Volatile.Write(ref redirect, 0);
            var disabledBuilder = Builder();
            disabledBuilder.Services.AddSingleton(new ClientSettings { DataDirectory = Path.GetTempPath(), AdminOrigin = "http://127.0.0.1", OneBotInstanceId = "i",
                ReverseWebSocketUrl = callback.Replace("http://", "ws://") + "/reverse" });
            disabledBuilder.Services.AddSingleton<IRuntimeManager>(new FakeRuntime());
            disabledBuilder.Services.AddOneBot();
            await using var disabled = disabledBuilder.Build();
            disabled.UseWebSockets(); disabled.MapOneBot();
            int before = Volatile.Read(ref reverseConnections);
            await disabled.StartAsync(ct);
            try
            {
                using var probe = new HttpClient { BaseAddress = new Uri(disabled.Urls.Single()) };
                using var denied = await probe.GetAsync("/get_status", ct);
                Check(denied.StatusCode == HttpStatusCode.ServiceUnavailable, "UNCONFIGURED_FORWARD_TOKEN");
                var disabledNodes = disabled.Services.GetRequiredService<OneBotNodeRegistry>();
                while (!disabledNodes.Snapshot().Any(x => x.Id == "reverse_ws")) await Task.Delay(10, ct);
                Check(disabledNodes.Snapshot().Single(x => x.Id == "reverse_ws").Error == "token_required" &&
                    before == Volatile.Read(ref reverseConnections), "UNCONFIGURED_REVERSE_TOKEN");
            }
            finally { await disabled.StopAsync(ct); }
        }
        finally { await app.StopAsync(CancellationToken.None); await receiver.StopAsync(CancellationToken.None); }
    }
    private static Task Send(WebSocket socket, string json, CancellationToken ct) => socket.SendAsync(Encoding.UTF8.GetBytes(json), WebSocketMessageType.Text, true, ct);
    private static async Task<JsonObject> Receive(WebSocket socket, CancellationToken ct)
    {
        byte[] chunk = new byte[4096];
        using var buffer = new MemoryStream();
        WebSocketReceiveResult result;
        do
        {
            result = await socket.ReceiveAsync(chunk, ct);
            if (result.MessageType == WebSocketMessageType.Close) throw new OperationCanceledException("socket_closed");
            buffer.Write(chunk, 0, result.Count);
        } while (!result.EndOfMessage);
        return Obj(Encoding.UTF8.GetString(buffer.ToArray()));
    }
    private sealed class FakeRuntime : IRuntimeManager
    {
        public int Calls;
        public string? Action;
        public JsonObject? Parameters;
        public Func<string, JsonObject, CancellationToken, Task<JsonNode?>>? Handler;
        public Task<JsonNode?> InvokeAsync(string id, string action, JsonObject parameters, CancellationToken ct = default)
        {
            Interlocked.Increment(ref Calls); Action = action; Parameters = (JsonObject)parameters.DeepClone();
            if (Handler is not null) return Handler(action, parameters, ct);
            JsonNode data = action switch
            {
                "get_login_info" => new JsonObject { ["user_id"] = 42, ["nickname"] = "test" },
                "get_status" => new JsonObject { ["online"] = true, ["good"] = true },
                "get_version_info" => new JsonObject { ["app_name"] = "test", ["app_version"] = "1", ["protocol_version"] = "v11" },
                "get_friend_list" or "get_group_list" or "get_group_member_list" => new JsonArray(),
                "send_msg" or "send_private_msg" or "send_group_msg" => new JsonObject { ["message_id"] = 7 },
                _ => new JsonObject { ["group_id"] = 123 }
            };
            return Task.FromResult<JsonNode?>(data);
        }
        private static InstanceStatus Status => new("i", "test", Profiles.Linux,
            new DeviceIdentity { Name = "test", Model = "test", GuidHex = "", AndroidId = "", SignDeviceId = "" },
            42, "test", "online", true, true, true, true, null, true);
        public Task<IReadOnlyList<InstanceStatus>> ListAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<InstanceStatus>>([Status]);
        public Task<InstanceStatus> GetStatusAsync(string id, CancellationToken ct = default) => Task.FromResult(Status);
        public Task StartAsync(string id, CancellationToken ct = default) => Task.CompletedTask;
        public Task StopAsync(string id, bool logout = false, CancellationToken ct = default) => Task.CompletedTask;
        public Task<byte[]> GetQrAsync(string id, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<InstanceRecord> SnapshotAsync(string id, bool stopSource, CancellationToken ct = default) => throw new NotSupportedException();
    }
}
