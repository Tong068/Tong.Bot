using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Internal.Network;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Internal.Packets.Struct;
using Lagrange.Core.Services;
using Lagrange.Core.Utility;
using Lagrange.Core.Utility.Binary;
using Lagrange.Core.Utility.Cryptography;
using Tong.Sign.MacOS;

// Actual provider + HTTP + SSO + loopback socket. This peer tests the client
// contract; cryptographic token acceptance is separately tested in Rust.
internal static class MacIntegrationChecks
{
    private const string Security = "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey";
    private const string GuidHex = "00112233445566778899aabbccddeeff";
    private static readonly byte[] Short = Convert.FromHexString("3228c8c1436efbbf11e5ff1c3231a5f4d4c557bf65f15226b8283799");
    private static void Check(bool ok, string reason) { if (!ok) throw new Exception("Mac integration: " + reason); }
    private static async Task Fails(Func<Task> action, string text)
    {
        try { await action(); } catch (Exception e) when (e.ToString().Contains(text, StringComparison.Ordinal)) { return; }
        throw new Exception("Mac integration expected: " + text);
    }
    private static BotContext Create(TongMacSignProvider p, BotKeystore? ks = null) => BotFactory.Create(
        new BotConfig { Protocol = Protocols.MacOs, SignProvider = p, AutoReconnect = false, AutoReLogin = false, GetOptimumServer = false },
        ks ?? BotKeystore.CreateEmpty(), TongMacProfile.AppInfo);

    public static async Task<int> RunAsync()
    {
        int checks = 0;
        foreach (int invalid in new[] { 1, 2, 3, 4, 5 })
        {
            var rejectedProvider = new TongMacSignProvider("http://127.0.0.1/", "synthetic-access-token", "policy-rejected", 0, true, new PolicyHttp(invalid));
            using var rejectedBot = Create(rejectedProvider);
            await Fails(() => rejectedProvider.InitializeAsync(), "MACOS_SERVICE_POLICY_MISMATCH");
            await Fails(() => rejectedProvider.InitializeAsync(), "TONG_MAC_SERVICE_PROFILE_REJECTED");
            Check(rejectedBot.Keystore.TongMacDeviceId is null, "rejected service cannot bind keystore");
            checks++;
        }
        TongMacProfile.Validate(Protocols.MacOs, TongMacProfile.AppInfo);
        await Fails(() => Task.Run(() => TongMacProfile.Validate(Protocols.Linux, TongSignProvider.Profile54395)), "PROFILE_MISMATCH");
        Check(TongMacProfile.AppInfo.AppClientVersion == 13172 && TongMacProfile.AppInfo.SsoVersion == 5, "native WT fields"); checks++;
        foreach (string field in new[] { "Qua", "CurrentVersion", "Kernel", "VendorOs", "PackageName", "PtVersion", "SubAppId", "AppId", "AppClientVersion", "SsoVersion", "QrCodeMiscBitMap", "QrCodeTlvVersion" })
        {
            var profile = JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(TongMacProfile.AppInfo))!;
            profile[field] = profile[field]!.ToJsonString().StartsWith('"') ? JsonValue.Create("unsupported") : JsonValue.Create(1);
            var invalid = System.Text.Json.JsonSerializer.Deserialize<BotAppInfo>(profile.ToJsonString())!;
            await Fails(() => Task.Run(() => TongMacProfile.Validate(Protocols.MacOs, invalid)), "PROFILE_MISMATCH");
        }
        checks++;
        Check(TongMacSdkClient.NormalizeBaseUrl("http://127.0.0.1:123/api/").AbsolutePath == "/api/", "API base path");
        await Fails(() => Task.Run(() => TongMacSdkClient.NormalizeBaseUrl("http://127.0.0.1/api/api/")), "REQUIRES_ROOT_OR_API"); checks++;
        TongMacSignature.Validate(Short, 28); TongMacSignature.Validate(Long(), 96);
        byte[] broken = Short.ToArray(); broken[24] ^= 1;
        await Fails(() => Task.Run(() => TongMacSignature.Validate(broken, 28)), "SHORT_SIGNATURE_STRUCTURE");
        await Fails(() => Task.Run(() => TongMacSignature.Validate(new byte[96], 96)), "LONG_SIGNATURE_STRUCTURE");
        await Fails(() => Task.Run(() => TongMacSignature.Validate(new byte[48], 96)), "SIGNATURE_LENGTH"); checks++;

        await using var http = new Peer();
        var p = new TongMacSignProvider(http.Url + "api/", "synthetic-access-token", "client-test", 0, true);
        using var bot = Create(p);
        await p.InitializeAsync();
        Check(Convert.ToHexString(bot.Keystore.Guid).Equals(GuidHex, StringComparison.OrdinalIgnoreCase), "SDK GUID binding");
        string saved = System.Text.Json.JsonSerializer.Serialize(bot.Keystore);
        Check(saved.Contains("TongMacDeviceId", StringComparison.Ordinal), "binding serialized"); checks++;
        var bad = System.Text.Json.JsonSerializer.Deserialize<BotKeystore>(saved)!; bad.Guid[0] ^= 1;
        using (var mismatch = Create(new TongMacSignProvider(http.Url, "synthetic-access-token", "client-test", 0), bad))
            await Fails(() => ((TongMacSignProvider)mismatch.Config.SignProvider!).InitializeAsync(), "IDENTITY_MISMATCH");
        using (var old = Create(new TongMacSignProvider(http.Url, "synthetic-access-token", "old-device", 0)))
            await Fails(() => ((TongMacSignProvider)old.Config.SignProvider!).InitializeAsync(), "CACHE_BINDING_REQUIRED"); checks++;
        using (var resumed = Create(new TongMacSignProvider(http.Url, "synthetic-access-token", "client-test", 0), System.Text.Json.JsonSerializer.Deserialize<BotKeystore>(saved)))
        {
            await ((TongMacSignProvider)resumed.Config.SignProvider!).InitializeAsync();
            Check(resumed.Keystore.Guid.SequenceEqual(bot.Keystore.Guid), "persistent restart identity");
        }
        checks++;

        using var socket = await Connect(bot);
        http.Ready = false; http.Stage = 0;
        var ensure = p.EnsureSecurityAsync();
        for (int stage = 1; stage <= 2; stage++)
        {
            var wire = Decode(await ReadFrame(socket.GetStream()));
            Check(wire.Command == Security && wire.Body.SequenceEqual(new byte[] { (byte)stage, 0, 255 }), "precise security body/command");
            Check(wire.Sign!.SecSign!.SequenceEqual(Long()) && wire.Sign.SecToken!.Length == 0 && wire.Sign.SecExtra!.SequenceEqual(new byte[] { 10, 0 }), "precise security tuple");
            Check(wire.SubAppId == 537403747 && wire.Guid == GuidHex && wire.Version == "7.0.3-54395", "actual SSO profile/identity");
            await socket.GetStream().WriteAsync(Reply(wire.Command, wire.Sequence, [(byte)(stage + 10)]));
        }
        await ensure;
        Check(http.Completions == 2 && http.Signs == 0, "config/token transport bypasses ordinary signer"); checks += 2;

        var bodies = Enumerable.Range(0, 8).Select(i => new byte[] { 1, (byte)i, 255 }).ToArray();
        var requests = bodies.Select(b => bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", b,
            bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg", RequestType.D2Auth, EncryptType.EncryptEmpty)).AsTask()).ToArray();
        var seq = new HashSet<int>();
        for (int i = 0; i < requests.Length; i++)
        {
            var wire = Decode(await ReadFrame(socket.GetStream()));
            Check(seq.Add(wire.Sequence) && bodies.Any(b => b.SequenceEqual(wire.Body)), "concurrent sequence and immutable bodies");
            Check(wire.Sign!.SecSign!.SequenceEqual(Long()) && wire.Sign.SecToken!.SequenceEqual(new byte[] { 42 }), "Mac long owner tuple");
            await socket.GetStream().WriteAsync(Reply(wire.Command, wire.Sequence, wire.Body));
        }
        await Task.WhenAll(requests); checks++;
        Check(!p.IsWhiteListCommand("AvatarInfoSvr.QQHeadUrlReq"), "short classifier alone does not require signing");
        const string shortCommand = "trpc.group.long_msg_interface.MsgService.SsoRecvLongMsg";
        var shortRequest = bot.PacketContext.SendPacket(new BotSsoPacket(shortCommand, new byte[] { 1 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute(shortCommand)).AsTask();
        var shortWire = Decode(await ReadFrame(socket.GetStream())); Check(shortWire.Sign!.SecSign!.SequenceEqual(Short), "short branch");
        await socket.GetStream().WriteAsync(Reply(shortWire.Command, shortWire.Sequence, [1])); await shortRequest; checks++;

        const string reportCommand = "trpc.o3.report.Report.SsoReport";
        await Fails(() => bot.PacketContext.SendPacket(new BotSsoPacket(reportCommand, new byte[] { 2 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute(reportCommand)).AsTask(), "PREPARED_SECURITY_REQUIRED");
        Check(!socket.GetStream().DataAvailable, "arbitrary report payload never sent");
        http.ReportReady = true;
        var report = p.DrainReportsAsync(default);
        var reportWire = Decode(await ReadFrame(socket.GetStream()));
        Check(reportWire.Command == reportCommand && reportWire.Sign!.SecSign!.Length == 96 && reportWire.Body.SequenceEqual(new byte[] { 2, 255 }), "SDK report uses bound signed SSO path");
        var reserve = ProtoHelper.Serialize(new MacO3ResponseReserve { Status = new() { Code1 = -8, Code2 = -9 } }).ToArray();
        await socket.GetStream().WriteAsync(Reply(reportWire.Command, reportWire.Sequence, [2], reserve: reserve)); await report;
        Check(http.ReportCompletions == 1 && http.ReportOutcome?["host_status"]!.GetValue<int>() == -8
            && http.ReportOutcome?["sso_ret_code"]!.GetValue<int>() == 0 && http.ReportOutcome?["response"]!.GetValue<string>() == "02", "reserve failure and SSO status remain distinct");
        await socket.GetStream().WriteAsync(Reply(reportWire.Command, reportWire.Sequence, [2]));
        Check(http.ReportCompletions == 1, "duplicate report response cannot complete twice"); checks += 3;
        int polls = http.ReportPolls;
        await p.DrainReportsAsync(default);
        Check(http.ReportPolls == polls, "idle report status does not consume mutation ledger"); checks++;
        foreach (var (ret, firstCode, secondCode, expected) in new[] { (-7, -8, -9, -7), (0, -8, -9, -8), (0, 0, -9, -9), (0, 0, 0, 0) })
        {
            var result = TongLoginBridge.MacReportResult(new BotSsoPacket("trpc.o3.report.Report.SsoReport", new byte[] { 77 }, 1, ret, string.Empty)
                { TongMacTrpcCode1 = firstCode, TongMacTrpcCode2 = secondCode });
            Check(result.HostStatus == expected && result.SsoRetCode == ret && result.Body.SequenceEqual(new byte[] { 77 }), "SSO and reserve priority");
        }
        checks++;

        int previousSigns = http.Signs;
        var unsigned = bot.PacketContext.SendPacket(new BotSsoPacket("Heartbeat.Alive", new byte[] { 0, 0, 0, 4 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("Heartbeat.Alive")).AsTask();
        var unsignedWire = Decode(await ReadFrame(socket.GetStream()));
        Check(unsignedWire.Sign is null && http.Signs == previousSigns, "unsigned command");
        await socket.GetStream().WriteAsync(Reply(unsignedWire.Command, unsignedWire.Sequence, [0])); await unsigned; checks++;

        bot.Keystore.Uin = 42; http.Ready = false; http.Stage = 1;
        var identitySign = bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 8 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask();
        var identityQuery = Decode(await ReadFrame(socket.GetStream())); Check(identityQuery.Command == Security && http.Identity == "42", "identity triggers authenticated acquisition");
        await socket.GetStream().WriteAsync(Reply(Security, identityQuery.Sequence, [12]));
        var identityBusiness = Decode(await ReadFrame(socket.GetStream()));
        await socket.GetStream().WriteAsync(Reply(identityBusiness.Command, identityBusiness.Sequence, [8])); await identitySign; checks++;

        p.RequestTimeout = TimeSpan.FromMilliseconds(200);
        var timed = bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 9 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask();
        var timedWire = Decode(await ReadFrame(socket.GetStream()));
        await socket.GetStream().WriteAsync(Reply("wrong.command", timedWire.Sequence, [9]));
        await Fails(() => timed, "TimeoutException");
        await socket.GetStream().WriteAsync(Reply(timedWire.Command, timedWire.Sequence, [9]));
        await socket.GetStream().WriteAsync(Reply(timedWire.Command, timedWire.Sequence, [9])); checks++;
        var disconnect = bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 10 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask();
        await ReadFrame(socket.GetStream()); bot.SocketContext.Disconnect();
        await Fails(() => disconnect, "OUTCOME_UNKNOWN"); checks++;
        using var second = await Connect(bot);
        ulong generation = bot.SocketContext.Generation;
        p.RequestTimeout = TimeSpan.FromSeconds(2);
        var reconnected = bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 11 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask();
        var fresh = Decode(await ReadFrame(second.GetStream()));
        bot.PacketContext.DispatchPacket(Reply(fresh.Command, fresh.Sequence, [99]), generation - 1);
        Check(!reconnected.IsCompleted, "old generation rejected");
        await second.GetStream().WriteAsync(Reply(fresh.Command, fresh.Sequence, [11]));
        Check((await reconnected).Data.Span.SequenceEqual(new byte[] { 11 }), "new generation accepted"); checks++;
        // Definitive service restart: old owner disappears; do not reuse the old QQ connection.
        http.Missing = true;
        await Fails(() => p.EnsureSecurityAsync(), "CONTEXT_RECREATED_RECONNECT_REQUIRED");
        Check(!bot.SocketContext.Connected && bot.Keystore.Guid.SequenceEqual(Convert.FromHexString(GuidHex)), "service restart fenced and identity retained"); checks++;
        using var third = await Connect(bot);
        http.Ready = true;
        using var cancelled = new CancellationTokenSource();
        await p.StartLoginAsync(42, true, cancelled.Token);
        var cancelRequest = bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 12 }, bot.ServiceContext.GetNewSequence()), new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask();
        await ReadFrame(third.GetStream()); cancelled.Cancel();
        await Fails(() => cancelRequest, "Canceled"); checks++;
        bot.Keystore.WLoginSigs.A1 = [1];
        bot.Keystore.State.KeyExchangeSession = (new byte[] { 1 }, new byte[16]);
        await Fails(() => bot.ServiceContext.Resolve(new UnusualEasyLoginEventReq()).AsTask(), "PROOF_REQUIRED");
        var (unusual, _) = await bot.ServiceContext.Resolve(new UnusualEasyLoginEventReq([77]));
        var forward = ProtoHelper.Deserialize<NTLoginForwardRequest>(unusual.Data.Span);
        var common = ProtoHelper.Deserialize<NTLoginCommon>(AesGcmProvider.Decrypt(forward.Buffer, new byte[16]));
        var unusualBody = ProtoHelper.Deserialize<NTLoginEasyLoginUnusualDeviceReqBody>(common.Body.Span);
        Check(unusualBody.UnusualDeviceCheckSucceedSig.SequenceEqual(new byte[] { 77 }), "real unusual proof encoding"); checks++;
        await Fails(() => bot.ServiceContext.Resolve(new UnusualPasswordLoginEventReq([77])).AsTask(), "PROOF_REQUIRED");
        bot.Keystore.State.MacPasswordA1 = [61, 62];
        var (passwordConfirmation, _) = await bot.ServiceContext.Resolve(new UnusualPasswordLoginEventReq([78]));
        var passwordForward = ProtoHelper.Deserialize<NTLoginForwardRequest>(passwordConfirmation.Data.Span);
        var passwordCommon = ProtoHelper.Deserialize<NTLoginCommon>(AesGcmProvider.Decrypt(passwordForward.Buffer, new byte[16]));
        var passwordBody = ProtoHelper.Deserialize<NTLoginPasswordLoginUnusualDeviceReqBody>(passwordCommon.Body.Span);
        Check(passwordBody.A1.SequenceEqual(new byte[] { 61, 62 }) && passwordBody.UnusualDeviceCheckSucceedSig.SequenceEqual(new byte[] { 78 }), "password continuation keeps exact attempt A1 and proof"); checks++;
        await Fails(() => p.PrepareAsync(new BotSsoPacket("wtlogin.exchange_emp", new byte[] { 1 }, bot.ServiceContext.GetNewSequence()), default), "LOGIN_ENTRY_UNSUPPORTED"); checks++;
        checks += await UnreadyChecks();
        checks += await RetryChecks();
        checks += await LoginEntryChecks();
        Console.WriteLine($"Mac actual client integration: {checks} checks passed (synthetic HTTP contract; Rust crypto reported separately)");
        return checks;
    }

    private static async Task<int> UnreadyChecks()
    {
        await using var http = new Peer { NoRequests = true };
        var provider = new TongMacSignProvider(http.Url, "synthetic-access-token", "unready", 42, true);
        using var bot = Create(provider);
        await provider.InitializeAsync();
        byte[] originalGuid = bot.Keystore.Guid.ToArray();
        await Fails(() => Task.Run(() => provider.ValidateAccount(43)), "ACCOUNT_MISMATCH");
        Check(bot.Keystore.Uin == 0 && bot.Keystore.Guid.SequenceEqual(originalGuid), "account rejection precedes cache mutation");
        using var peer = await Connect(bot);
        await Fails(() => bot.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg", new byte[] { 1 }, bot.ServiceContext.GetNewSequence()),
            new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask(), "AUTHENTICATED_TOKEN_UNAVAILABLE");
        Check(http.Signs == 0 && !peer.GetStream().DataAvailable, "unready or expired owner never sends business");
        return 2;
    }

    private static async Task<int> LoginEntryChecks()
    {
        foreach (string flow in new[] { "qr", "password", "easy" })
        {
            await using var http = new Peer { Ready = true };
            var provider = new TongMacSignProvider(http.Url, "synthetic-access-token", "entry-" + flow, flow == "qr" ? 0 : 42, true);
            using var bot = Create(provider);
            await provider.InitializeAsync();
            if (flow == "easy")
            {
                bot.Keystore.Uin = 42; bot.Keystore.Uid = "u_synthetic"; bot.Keystore.WLoginSigs.A1 = [1, 2, 3];
                bot.Keystore.WLoginSigs.A2 = [4]; bot.Keystore.WLoginSigs.D2 = [5];
            }
            using var remote = await Connect(bot);
            using var cancel = new CancellationTokenSource();
            var login = flow == "password" ? bot.Login(42, "synthetic-test-password", cancel.Token) : bot.Login(cancel.Token);
            var wire = Decode(await ReadFrame(remote.GetStream()));
            Check(wire.Command == (flow == "qr" ? "wtlogin.trans_emp" : "trpc.login.ecdh.EcdhService.SsoKeyExchange"), "actual " + flow + " login entry");
            Check(wire.Sign is not null, "actual login must use Mac signature");
            if (flow == "qr") Check(BinaryPrimitives.ReadInt32BigEndian(wire.Body.AsSpan(20)) == 13172, "actual QR WtLogin version");
            cancel.Cancel();
            await Fails(() => login, "Canceled");
            Check(login.IsCanceled, "public Mac login preserves task cancellation semantics");
            Check(!bot.IsOnline && !bot.SocketContext.Connected, "cancelled login retires its socket and cannot be online");
        }
        return 3;
    }

    private static async Task<int> RetryChecks()
    {
        using var h = new LostHttp();
        using var sdk = new TongMacSdkClient("http://127.0.0.1/", "synthetic-access-token", h);
        await Fails(() => sdk.CreateAsync("lost"), "OUTCOME_UNKNOWN");
        Check(h.Keys.Distinct().Count() == 1 && h.Bodies.Distinct().Count() == 1, "lost HTTP retry retains exact operation");
        await sdk.ReconcileAsync(); Check(sdk.HasContext && !sdk.OutcomeUnknown && h.Keys.Count == 3 && h.Keys.Distinct().Count() == 1 && h.Bodies.Distinct().Count() == 1, "unknown HTTP reconciliation retains the original key and exact body");
        using var rejectedHttp = new LostHttp(true);
        using var rejected = new TongMacSdkClient("http://127.0.0.1/", "synthetic-access-token", rejectedHttp);
        await Fails(() => rejected.CreateAsync("lost-rejected"), "OUTCOME_UNKNOWN");
        await Fails(() => rejected.ReconcileAsync(), "SYNTHETIC_REJECTION");
        Check(!rejected.OutcomeUnknown && !rejected.HasContext, "definitive rejection clears unknown without inventing success");
        return 3;
    }

    private sealed class LostHttp(bool reject = false) : HttpMessageHandler
    {
        internal List<string> Keys = []; internal List<string> Bodies = [];
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Keys.Add(request.Headers.GetValues("idempotency-key").Single()); Bodies.Add(await request.Content!.ReadAsStringAsync(cancellationToken));
            if (Keys.Count <= 2) throw new HttpRequestException("synthetic lost response");
            if (reject) return new(HttpStatusCode.BadRequest) { Content = new StringContent("{\"code\":1400,\"message\":\"SYNTHETIC_REJECTION\"}") };
            return new(HttpStatusCode.OK) { Content = new StringContent(new JsonObject { ["code"] = 0, ["value"] = Created() }.ToJsonString()) };
        }
    }
    private static JsonObject Created() => new()
    {
        ["detection_policy"] = TongMacSdkClient.DetectionPolicy, ["detection_policy_revision"] = TongMacSdkClient.DetectionPolicyRevision,
        ["context_id"] = "synthetic-context", ["boot_id"] = "synthetic-boot", ["profile"] = TongMacSdkClient.Profile,
        ["qua"] = TongMacSdkClient.Qua, ["guid"] = GuidHex, ["connection_generation"] = 1
    };

    private sealed class PolicyHttp(int invalid) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            var value = Created();
            if (invalid == 1) value.Remove("detection_policy");
            if (invalid == 2) value["detection_policy"] = "reference-semantics";
            if (invalid == 3) value["detection_policy_revision"] = 0;
            if (invalid == 4) value["detection_policy_revision"] = "1";
            if (invalid == 5) value["detection_policy"] = new JsonObject();
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) {
                Content = new StringContent(new JsonObject { ["code"] = 0, ["value"] = value }.ToJsonString())
            });
        }
    }
    private sealed class Peer : IAsyncDisposable
    {
        private readonly HttpListener _listener = new();
        private readonly Task _loop;
        private volatile bool _stopping;
        internal string Url;
        internal bool Ready, Missing, NoRequests, ReportReady;
        internal int ReportCompletions, ReportPolls;
        internal JsonNode? ReportOutcome;
        internal int Stage, Signs, Completions;
        internal string Identity = "";
        private ulong _generation = 1;
        private readonly Dictionary<string, string> _ledger = new();
        internal Peer()
        {
            using var port = new TcpListener(IPAddress.Loopback, 0); port.Start(); int n = ((IPEndPoint)port.LocalEndpoint).Port; port.Stop();
            Url = $"http://127.0.0.1:{n}/"; _listener.Prefixes.Add(Url); _listener.Start(); _loop = Run();
        }
        private async Task Run()
        {
            try
            {
                while (_listener.IsListening)
                {
                    var c = await _listener.GetContextAsync();
                    try
                    {
                        Check(c.Request.Headers["Authorization"] == "Bearer synthetic-access-token", "HTTP auth");
                        Check(c.Request.Url!.AbsolutePath.StartsWith("/api/tong/macos/v1/contexts", StringComparison.Ordinal), "Mac API isolation");
                        JsonNode value;
                        if (c.Request.HttpMethod == "GET")
                        {
                            if (Missing) { c.Response.StatusCode = 404; await Write(c, new JsonObject { ["code"] = 1404, ["message"] = "CONTEXT_OR_HANDLE_NOT_FOUND" }); continue; }
                            value = new JsonObject { ["closed"] = false, ["token_ready"] = Ready, ["short_mode"] = 1,
                                ["connection_generation"] = _generation, ["configured_commands"] = new JsonArray(),
                                ["security_ready"] = !Ready && !NoRequests, ["report_ready"] = ReportReady };
                        }
                        else
                        {
                            Check(c.Request.HttpMethod == "POST" && c.Request.ContentType!.StartsWith("application/json", StringComparison.Ordinal), "Mac POST JSON");
                            using var reader = new StreamReader(c.Request.InputStream);
                            string json = await reader.ReadToEndAsync();
                            var input = JsonNode.Parse(json)!;
                            string key = c.Request.Headers["idempotency-key"]!;
                            Check(!string.IsNullOrWhiteSpace(key) && key.Length <= 128, "Mac idempotency key required");
                            string[] fields = input["op"]?.GetValue<string>() switch
                            {
                                null => ["device_id"],
                                "identity" => ["op", "uin"],
                                "connection_reset" or "close" => ["op"],
                                "next" or "report_next" => ["op", "seq"],
                                "complete" => ["handle", "op", "response"],
                                "report_complete" => ["handle", "op", "outcome"],
                                "sign" => ["body", "command", "op", "seq"],
                                _ => throw new InvalidOperationException("Unknown Mac contract action")
                            };
                            Check(input.AsObject().Select(k => k.Key).Order().SequenceEqual(fields.Order()), "Mac exact HTTP fields; no Linux generation envelope or imported material");
                            if (_ledger.TryGetValue(key, out var prior)) Check(prior == json, "HTTP idempotency binding"); else _ledger.Add(key, json);
                            switch (input["op"]?.GetValue<string>())
                            {
                                case null: Missing = false; _generation = 1; value = Created(); break;
                                case "identity": Identity = input["uin"]!.GetValue<string>(); value = new JsonObject { ["updated"] = true }; break;
                                case "connection_reset": value = new JsonObject { ["connection_generation"] = ++_generation }; break;
                                case "next":
                                    value = Ready || NoRequests ? new JsonObject { ["request"] = null } : new JsonObject { ["request"] = new JsonObject {
                                        ["handle"] = "handle-" + (++Stage), ["command"] = Security, ["seq"] = input["seq"]!.GetValue<int>(),
                                        ["body"] = Convert.ToHexString(new byte[] { (byte)Stage, 0, 255 }), ["sign"] = Convert.ToHexString(Long()),
                                        ["token"] = "", ["extra"] = "0A00", ["connection_generation"] = _generation } }; break;
                                case "complete":
                                    Check(input["response"]!.GetValue<string>() == Convert.ToHexString(new byte[] { (byte)(Stage + 10) }), "exact inner security response");
                                    Completions++; if (Stage == 2) Ready = true;
                                    value = new JsonObject { ["authenticated"] = true, ["token_installed"] = Ready }; break;
                                case "report_next":
                                    ReportPolls++;
                                    value = !ReportReady ? new JsonObject { ["request"] = null } : new JsonObject { ["request"] = new JsonObject {
                                        ["handle"] = "report-owned", ["kind"] = "report", ["command"] = "trpc.o3.report.Report.SsoReport",
                                        ["seq"] = input["seq"]!.GetValue<int>(), ["body"] = "02FF", ["sign"] = Convert.ToHexString(Long()),
                                        ["token"] = "", ["extra"] = "0A00", ["connection_generation"] = _generation } };
                                    ReportReady = false; break;
                                case "report_complete":
                                    Check(input["handle"]!.GetValue<string>() == "report-owned", "report ownership");
                                    ReportCompletions++; ReportOutcome = input["outcome"]!.DeepClone();
                                    value = new JsonObject { ["local_submitted"] = true, ["host_success"] = false, ["sso_ret_code"] = 0,
                                        ["callback_success"] = false, ["authenticated"] = false, ["business_accepted"] = null,
                                        ["unknown"] = false, ["reason"] = 999 }; break;
                                case "sign":
                                    Check(Ready, "no unready token signing"); Signs++;
                                    string command = input["command"]!.GetValue<string>();
                                    value = new JsonObject { ["sign"] = Convert.ToHexString(TongMacCommands.Short.Contains(command) ? Short : Long()),
                                        ["token"] = "2A", ["extra"] = "0A00", ["seq"] = input["seq"]!.GetValue<int>(), ["connection_generation"] = _generation }; break;
                                case "close": value = new JsonObject { ["closed"] = true }; break;
                                default: throw new Exception("Unexpected Mac operation");
                            }
                        }
                        await Write(c, new JsonObject { ["code"] = 0, ["value"] = value });
                    }
                    catch { c.Response.Abort(); throw; }
                }
            }
            catch (Exception e) when (_stopping && e is HttpListenerException or ObjectDisposedException) { }
        }
        private static async Task Write(HttpListenerContext c, JsonObject obj)
        {
            byte[] data = Encoding.UTF8.GetBytes(obj.ToJsonString()); c.Response.ContentType = "application/json";
            c.Response.ContentLength64 = data.Length; await c.Response.OutputStream.WriteAsync(data); c.Response.Close();
        }
        public async ValueTask DisposeAsync() { _stopping = true; _listener.Stop(); _listener.Close(); await _loop; }
    }
    internal static async Task<TcpClient> Connect(BotContext bot)
    {
        using var listener = new TcpListener(IPAddress.Loopback, 0); listener.Start(); var accept = listener.AcceptTcpClientAsync();
        var client = (ClientListener)typeof(SocketContext).GetField("_client", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(bot.SocketContext)!;
        Check(await client.Connect("127.0.0.1", (ushort)((IPEndPoint)listener.LocalEndpoint).Port), "loopback connection");
        typeof(SocketContext).GetProperty("Generation", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(bot.SocketContext, client.ConnectionGeneration);
        bot.PacketContext.MacConnectionChanged(); return await accept;
    }
    internal static async Task<byte[]> ReadFrame(NetworkStream stream)
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        byte[] head = new byte[4]; await stream.ReadExactlyAsync(head, timeout.Token);
        byte[] frame = new byte[BinaryPrimitives.ReadInt32BigEndian(head)]; head.CopyTo(frame, 0);
        await stream.ReadExactlyAsync(frame.AsMemory(4), timeout.Token); return frame;
    }
    internal sealed record Wire(string Command, int Sequence, byte[] Body, SsoSecureInfo? Sign, int SubAppId, string Guid, string Version);
    internal static Wire Decode(byte[] frame)
    {
        var r = new BinaryPacket(frame); r.Read<int>(); Check(r.Read<int>() == 12, "protocol12"); byte enc = r.Read<byte>();
        r.ReadBytes(Prefix.Int32 | Prefix.WithPrefix); r.Read<byte>(); r.ReadString(Prefix.Int32 | Prefix.WithPrefix);
        var bytes = r.ReadBytes().ToArray();
        if (enc != 0) bytes = TeaProvider.Decrypt(bytes, new byte[16]);
        var sso = new BinaryPacket(bytes); var head = new BinaryPacket(sso.ReadBytes(Prefix.Int32 | Prefix.WithPrefix));
        int seq = head.Read<int>(); int sub = head.Read<int>(); head.Read<int>(); head.Skip(12);
        head.ReadBytes(Prefix.Int32 | Prefix.WithPrefix); string command = head.ReadString(Prefix.Int32 | Prefix.WithPrefix);
        head.ReadBytes(Prefix.Int32 | Prefix.WithPrefix); string guid = head.ReadString(Prefix.Int32 | Prefix.WithPrefix);
        head.ReadBytes(Prefix.Int32 | Prefix.WithPrefix); string version = head.ReadString(Prefix.Int16 | Prefix.WithPrefix);
        var reserve = ProtoHelper.Deserialize<SsoReserveFields>(head.ReadBytes(Prefix.Int32 | Prefix.WithPrefix));
        return new(command, seq, sso.ReadBytes(Prefix.Int32 | Prefix.WithPrefix).ToArray(), reserve.SecInfo, sub, guid, version);
    }
    internal static byte[] Reply(string command, int seq, byte[] body, int retCode = 0, byte[]? reserve = null)
    {
        using var h = new BinaryPacket(128); h.Write(seq); h.Write(retCode); h.Write("", Prefix.Int32 | Prefix.WithPrefix);
        h.Write(command, Prefix.Int32 | Prefix.WithPrefix); h.Write(ReadOnlySpan<byte>.Empty, Prefix.Int32 | Prefix.WithPrefix);
        h.Write(0); h.Write(reserve is null ? ReadOnlySpan<byte>.Empty : reserve, Prefix.Int32 | Prefix.WithPrefix);
        using var frame = new BinaryPacket(256); frame.EnterLengthBarrier<int>(); frame.Write(12); frame.Write((byte)0); frame.Write((byte)0);
        frame.Write("0", Prefix.Int32 | Prefix.WithPrefix); frame.Write(h.CreateReadOnlySpan(), Prefix.Int32 | Prefix.WithPrefix);
        frame.Write(body, Prefix.Int32 | Prefix.WithPrefix); frame.ExitLengthBarrier<int>(true); return frame.ToArray();
    }
    private static byte[] Long()
    {
        byte[] raw = Enumerable.Range(0, 96).Select(i => (byte)i).ToArray();
        BinaryPrimitives.WriteUInt64BigEndian(raw.AsSpan(80), 1); BinaryPrimitives.WriteUInt64BigEndian(raw.AsSpan(88), 2);
        byte previous = 0;
        for (int left = 47; left >= 0; left--)
        {
            raw[left] ^= previous; previous = raw[left]; int right = 95 - left; raw[right] ^= previous; previous = raw[right];
        }
        return raw;
    }
}
