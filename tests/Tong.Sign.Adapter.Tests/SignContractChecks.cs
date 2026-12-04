using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Services;
using Tong.Sign.MacOS;

// Client-side contracts against synthetic loopback HTTP/SSO peers. No Rust server
// is started and no server cryptography, live QQ login or acceptance is asserted.
internal static class SignContractChecks
{
    private const string Report = "trpc.o3.report.Report.SsoReport";
    private const string Business = "MessageSvc.PbSendMsg";
    private static void Check(bool value, string reason)
    {
        if (!value) throw new InvalidOperationException(reason);
    }

    private static async Task Fails(Func<Task> operation, string expected)
    {
        try { await operation(); }
        catch (Exception ex) when (ex.ToString().Contains(expected, StringComparison.Ordinal)) { return; }
        throw new InvalidOperationException("Expected failure: " + expected);
    }

    private static async Task Until(Func<bool> predicate)
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        while (!predicate()) await Task.Delay(10, timeout.Token);
    }

    private static BotContext Create(TongSignProvider provider) => BotFactory.Create(new BotConfig
    {
        Protocol = Protocols.Linux, SignProvider = provider,
        AutoReconnect = false, AutoReLogin = false, GetOptimumServer = false
    }, TongSignProvider.Profile54395);

    internal static async Task RunAsync()
    {
        (string Name, Func<Task> Run)[] tests =
        [
            ("Linux actual HTTP shape, headers, exact body and callback", HttpShapeAsync),
            ("Linux lost HTTP retries same key and exact body", () => RetryAsync(1)),
            ("Linux exhausted HTTP retries fence new mutations", () => RetryAsync(2)),
            ("Linux unknown create cannot be repeated with a new key", UnknownCreateAsync),
            ("Linux O3 real pump, timeout Unknown, late callback and reconnect", () => O3Async(0)),
            ("Linux O3 nonzero SSO status preserves response length", () => O3Async(-7)),
            ("Linux HTTP 504 must retain Unknown", Linux504Async),
            ("Mac HTTP 504 must retain Unknown", Mac504Async)
        ];
        var failures = new List<Exception>();
        foreach (var test in tests)
        {
            try { await test.Run().WaitAsync(TimeSpan.FromSeconds(30)); Console.WriteLine("PASS " + test.Name); }
            catch (Exception ex)
            {
                failures.Add(new InvalidOperationException(test.Name, ex));
                Console.Error.WriteLine("FAIL " + test.Name + ": " + ex.Message);
            }
        }
        Console.WriteLine($"Additional sign contracts: {tests.Length - failures.Count}/{tests.Length} passed");
        if (failures.Count != 0) Environment.ExitCode = 1;
    }

    private static async Task HttpShapeAsync()
    {
        await using var peer = new LinuxPeer();
        var p = new TongSignProvider(peer.Url, "synthetic-access-token", 123456789);
        using var bot = Create(p);
        await p.StartLoginAsync(true);
        using var socket = await MacIntegrationChecks.Connect(bot);
        await p.ConnectedAsync(bot.ConnectionGeneration);
        byte[] body = [0, 255, 1, 128];
        const string command = "trpc.login.ecdh.EcdhService.SsoKeyExchange";
        var packet = new BotSsoPacket(command, body, int.MaxValue) { TongOperation = "key_exchange" };
        var sending = bot.PacketContext.SendPacket(packet, new ServiceAttribute(command)).AsTask();
        var frame = MacIntegrationChecks.Decode(await MacIntegrationChecks.ReadFrame(socket.GetStream()));
        Check(frame.Body.SequenceEqual(body) && frame.Sign!.SecSign!.Length == 48, "exact signed bytes reach real SSO frame");
        var sign = peer.Calls.Single(c => c.Path == "/api/sign/sec-sign");
        Check(sign.Body.Count == 6 && sign.Body.Select(k => k.Key).Order().SequenceEqual(new[] { "body", "command", "guid", "qua", "seq", "uin" }), "exact six-field sign shape");
        Check(sign.Body["uin"]!.GetValue<long>() == 123456789 && sign.Body["seq"]!.GetValue<int>() == int.MaxValue, "integer uin/seq");
        Check(sign.Body["body"]!.GetValue<string>() == "00ff0180" && sign.Body["qua"]!.GetValue<string>() == TongSignProvider.Qua54395, "body/QUA unchanged");
        Check(sign.Body["guid"]!.GetValue<string>() == Convert.ToHexString(bot.Keystore.Guid).ToLowerInvariant(), "exact device GUID");
        var binding = peer.Actions.Single(a => Op(a) == "bind_login");
        Check(binding["body_sha256"]!.GetValue<string>() == Convert.ToHexString(SHA256.HashData(body)).ToLowerInvariant(), "bound body digest");
        Check(sign.Context == "linux-owner" && sign.Request == "request-1", "lifecycle lives in headers");
        await Until(() => peer.Actions.Any(a => Op(a) == "dispatched"));
        var callback = peer.Actions.Single(a => Op(a) == "dispatched")["callback"]!;
        Check(callback["request_id"]!.GetValue<string>() == sign.Request && JsonNode.DeepEquals(callback["binding"], binding["binding"]), "dispatch callback uses original complete binding");
        await socket.GetStream().WriteAsync(MacIntegrationChecks.Reply(frame.Command, frame.Sequence, [7]));
        Check((await sending).Data.Span.SequenceEqual(new byte[] { 7 }), "actual response correlated");
        await p.CloseAsync();
        Check(peer.Actions.Count(a => Op(a) == "close") == 1, "close exactly once");
    }

    private static async Task RetryAsync(int losses)
    {
        using var handler = new LostLinuxHttp(losses);
        var p = new TongSignProvider("http://127.0.0.1/api/", "synthetic-access-token", 123456789, handler);
        using var bot = Create(p);
        if (losses == 1) await p.StartLoginAsync(true);
        else await Fails(() => p.StartLoginAsync(true), "HTTP_OUTCOME_UNKNOWN");
        Check(handler.Calls.Count == 2, "exactly two HTTP attempts");
        Check(handler.Calls.Select(c => c.Key).Distinct().Count() == 1 && handler.Calls.Select(c => c.Body).Distinct().Count() == 1, "retry key and raw JSON bytes remain identical");
        Check(!bot.IsOnline && !bot.IsConnected, "HTTP retry creates no QQ connection or online state");
        if (losses == 2)
        {
            await Fails(() => p.RetryAsync(), "HTTP_OUTCOME_UNKNOWN");
            Check(handler.Calls.Count == 2 && p.OutcomeUnknown, "uncertain owner cannot issue new-key retry");
            await p.ReconcileAsync();
            Check(handler.Calls.Count == 3 && handler.Calls.Select(c => c.Key).Distinct().Count() == 1 && handler.Calls.Select(c => c.Body).Distinct().Count() == 1,
                "explicit reconciliation uses the original key and exact JSON body");
            Check(!p.OutcomeUnknown && p.ContextId == "linux-owner" && !bot.IsConnected && !bot.IsOnline,
                "recovered create never reconnects or invents QQ success");
        }
    }

    private static async Task O3Async(int retCode)
    {
        await using var peer = new LinuxPeer();
        var p = new TongSignProvider(peer.Url, "synthetic-access-token", 123456789) { RequestTimeout = TimeSpan.FromMilliseconds(180) };
        using var bot = Create(p);
        await p.StartLoginAsync(true);
        using var first = await MacIntegrationChecks.Connect(bot);
        await p.ConnectedAsync(bot.ConnectionGeneration);
        await Fails(() => p.PreparePacketAsync(new BotSsoPacket(Report, new byte[] { 99 }, 1)), "PREPARED_SECURITY_REQUIRED");
        peer.ReportReady = true;
        var report = MacIntegrationChecks.Decode(await MacIntegrationChecks.ReadFrame(first.GetStream()));
        Check(report.Command == Report && report.Body.SequenceEqual(new byte[] { 2, 255 }) && report.Sign!.SecSign!.SequenceEqual(Enumerable.Repeat((byte)0xaa, 48)), "O3 body and signature forwarded unchanged");
        await first.GetStream().WriteAsync(MacIntegrationChecks.Reply(Report, report.Sequence, [4, 5], retCode: retCode));
        await Until(() => peer.Actions.Any(a => Op(a) == "complete_report"));
        var completed = peer.Actions.Single(a => Op(a) == "complete_report");
        Check(completed["outcome"]!["kind"]!.GetValue<string>() == "response" && completed["outcome"]!["sso_retcode"]!.GetValue<int>() == retCode && completed["outcome"]!["body_bytes"]!.GetValue<int>() == 2, "report completion must preserve SSO code and 2-byte body: " + completed["outcome"]!.ToJsonString());
        Check(completed["callback"]!["binding"]!["seq"]!.GetValue<int>() == report.Sequence, "report handle correlates exact response");
        peer.ReportReady = true;
        var timed = MacIntegrationChecks.Decode(await MacIntegrationChecks.ReadFrame(first.GetStream()));
        await Until(() => peer.Actions.Count(a => Op(a) == "complete_report") == 2);
        Check(peer.Actions.Last(a => Op(a) == "complete_report")["outcome"]!["kind"]!.GetValue<string>() == "unknown", "timeout is terminal report Unknown");
        await first.GetStream().WriteAsync(MacIntegrationChecks.Reply(Report, timed.Sequence, [8]));
        await first.GetStream().WriteAsync(MacIntegrationChecks.Reply(Report, timed.Sequence, [8]));
        bot.SocketContext.Disconnect();
        using var second = await MacIntegrationChecks.Connect(bot);
        await p.ConnectedAsync(bot.ConnectionGeneration);
        p.RequestTimeout = TimeSpan.FromSeconds(2);
        var fresh = bot.PacketContext.SendPacket(new BotSsoPacket(Business, new byte[] { 12 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute(Business)).AsTask();
        var wire = MacIntegrationChecks.Decode(await MacIntegrationChecks.ReadFrame(second.GetStream()));
        bot.PacketContext.DispatchPacket(MacIntegrationChecks.Reply(wire.Command, wire.Sequence, [99]), bot.ConnectionGeneration - 1);
        Check(!fresh.IsCompleted, "old connection cannot complete fresh request");
        await second.GetStream().WriteAsync(MacIntegrationChecks.Reply(wire.Command, wire.Sequence, [12]));
        Check((await fresh).Data.Span.SequenceEqual(new byte[] { 12 }), "new connection completes only current packet");
        await Task.Delay(1100); // One complete pump tick must not replay the unknown report.
        Check(peer.Actions.Count(a => Op(a) == "prepare_report") == 2 && peer.Actions.Count(a => Op(a) == "complete_report") == 2 && !second.GetStream().DataAvailable, "late/duplicate/reconnect never replay or complete terminal report");
        Check(peer.Calls.Count(c => c.Path == "/api/sign/sec-sign") == 1, "O3 bypasses ordinary signer (only fresh business signed)");
    }

    private static async Task UnknownCreateAsync()
    {
        using var handler = new LostLinuxHttp(2);
        var p = new TongSignProvider("http://127.0.0.1/api/", "synthetic-access-token", 1, handler);
        using var bot = Create(p);
        await Fails(() => p.StartLoginAsync(true), "HTTP_OUTCOME_UNKNOWN");
        try { await p.StartLoginAsync(true); } catch (Exception) { }
        Check(handler.Calls.Count == 2, "unknown create issued a third request with a new idempotency key");
    }

    private static async Task Linux504Async()
    {
        using var handler = new GatewayTimeoutHttp();
        var p = new TongSignProvider("http://127.0.0.1/api/", "synthetic-access-token", 1, handler);
        using var bot = Create(p);
        try { await p.StartLoginAsync(true); } catch (Exception) { }
        Check(p.OutcomeUnknown, "HTTP 504 returned without fencing Linux outcome as Unknown");
    }

    private static async Task Mac504Async()
    {
        using var handler = new GatewayTimeoutHttp();
        using var sdk = new TongMacSdkClient("http://127.0.0.1/api/", "synthetic-access-token", handler);
        try { await sdk.CreateAsync("synthetic-504"); } catch (Exception) { }
        Check(sdk.OutcomeUnknown, "HTTP 504 discarded pending Mac idempotency operation");
    }

    private sealed class GatewayTimeoutHttp : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage r, CancellationToken ct) => Task.FromResult(
            new HttpResponseMessage(HttpStatusCode.GatewayTimeout) { Content = new StringContent("{\"code\":1504,\"message\":\"HTTP_OUTCOME_UNKNOWN\",\"value\":null}") });
    }

    private sealed class LostLinuxHttp(int losses) : HttpMessageHandler
    {
        internal List<(string Key, string Body)> Calls { get; } = [];
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage r, CancellationToken ct)
        {
            if (r.Method == HttpMethod.Post && r.RequestUri!.AbsolutePath.EndsWith("/contexts", StringComparison.Ordinal))
            {
                Calls.Add((r.Headers.GetValues("Idempotency-Key").Single(), await r.Content!.ReadAsStringAsync(ct)));
                if (Calls.Count <= losses) throw new HttpRequestException("synthetic lost HTTP response");
            }
            return new(HttpStatusCode.OK) { Content = new StringContent("{\"code\":0,\"message\":\"OK\",\"value\":{\"context_id\":\"linux-owner\",\"generation\":1}}") };
        }
    }

    private static string Op(JsonObject action) => action["op"]!.GetValue<string>();
    private sealed record Call(string Path, JsonObject Body, string Key, string Raw, string? Context, string? Request);

    private sealed class LinuxPeer : IAsyncDisposable
    {
        private readonly HttpListener listener = new();
        private readonly Task loop;
        private bool stopping;
        internal ConcurrentQueue<Call> Calls { get; } = new();
        internal ConcurrentQueue<JsonObject> Actions { get; } = new();
        internal volatile bool ReportReady;
        internal string Url { get; }
        private int requests;
        private ulong generation = 1;
        internal LinuxPeer()
        {
            using var port = new TcpListener(IPAddress.Loopback, 0); port.Start();
            Url = $"http://127.0.0.1:{((IPEndPoint)port.LocalEndpoint).Port}/";
            port.Stop(); listener.Prefixes.Add(Url); listener.Start(); loop = ListenAsync();
        }
        private static JsonObject Signature() => new() { ["sec_sign"] = new string('a', 96), ["sec_token"] = "", ["sec_extra"] = "1201ff" };
        private async Task ListenAsync()
        {
            try
            {
                while (listener.IsListening)
                {
                    var c = await listener.GetContextAsync();
                    try
                    {
                        Check(c.Request.Headers["Authorization"] == "Bearer synthetic-access-token", "synthetic HTTP Bearer");
                        string path = c.Request.Url!.AbsolutePath;
                        Check(path.StartsWith("/api/tong/v1/contexts", StringComparison.Ordinal) || path == "/api/sign/sec-sign", "Linux API isolation");
                        JsonObject value;
                        if (c.Request.HttpMethod == "GET") value = new() { ["generation"] = 1, ["security"] = "DisabledForShortUin", ["o3"] = new JsonObject { ["queued"] = ReportReady ? 1 : 0, ["pending"] = null, ["due_in_ms"] = null } };
                        else
                        {
                            Check(c.Request.HttpMethod == "POST" && c.Request.ContentType!.StartsWith("application/json", StringComparison.Ordinal), "POST JSON");
                            string key = c.Request.Headers["Idempotency-Key"]!;
                            Check(!string.IsNullOrWhiteSpace(key) && key.Length <= 128, "idempotency key required");
                            using var reader = new StreamReader(c.Request.InputStream);
                            string raw = await reader.ReadToEndAsync(); var body = JsonNode.Parse(raw)!.AsObject();
                            Calls.Enqueue(new(path, body, key, raw, c.Request.Headers["X-Tong-Context"], c.Request.Headers["X-Tong-Request"]));
                            if (path.EndsWith("/contexts", StringComparison.Ordinal))
                            {
                                Check(body.Count == 3 && body["flow"]!["kind"]!.GetValue<string>() == "password" && body["sdk"]!["kind"]!.GetValue<string>() == "login_service", "context imports no session material");
                                value = new() { ["context_id"] = "linux-owner", ["generation"] = 1 };
                            }
                            else if (path == "/api/sign/sec-sign") value = Signature();
                            else
                            {
                                Check(body.Count == 2 && body["generation"]!.GetValue<ulong>() == 1, "action envelope generation");
                                var action = body["action"]!.AsObject(); Actions.Enqueue(action);
                                value = new() { ["generation"] = 1 };
                                switch (Op(action))
                                {
                                    case "connect": generation = action["connection_generation"]!.GetValue<ulong>(); break;
                                    case "bind_login": case "bind_account": value = new() { ["request_id"] = "request-" + ++requests }; break;
                                    case "prepare_report":
                                        Check(ReportReady, "no idle report mutations"); ReportReady = false;
                                        value = new() { ["request"] = new JsonObject
                                        {
                                            ["request_id"] = "report-" + ++requests, ["command"] = Report, ["body"] = "02ff", ["signature"] = Signature(),
                                            ["binding"] = new JsonObject { ["connection_generation"] = generation, ["seq"] = action["seq"]!.DeepClone(), ["transport_uin"] = 123456789, ["command"] = Report }
                                        } }; break;
                                    case "dispatched": case "complete_report": case "close": break;
                                    default: throw new InvalidOperationException("Unexpected Linux action " + Op(action));
                                }
                            }
                        }
                        byte[] response = Encoding.UTF8.GetBytes(new JsonObject { ["code"] = 0, ["message"] = "OK", ["value"] = value }.ToJsonString());
                        c.Response.ContentType = "application/json"; c.Response.ContentLength64 = response.Length;
                        await c.Response.OutputStream.WriteAsync(response); c.Response.Close();
                    }
                    catch { c.Response.Abort(); throw; }
                }
            }
            catch (Exception ex) when (stopping && ex is HttpListenerException or ObjectDisposedException) { }
        }
        public async ValueTask DisposeAsync()
        {
            stopping = true; listener.Stop(); listener.Close(); await loop;
        }
    }
}
