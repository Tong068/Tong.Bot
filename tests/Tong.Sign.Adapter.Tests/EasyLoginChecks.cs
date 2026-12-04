using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Internal.Logic;
using Lagrange.Core.Internal.Network;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Utility;
using Lagrange.Core.Utility.Cryptography;
using LoginWire = Lagrange.Core.Internal.Packets.Login.NTLoginCommon;

// Synthetic tickets and responses only. No QQ endpoint or real keystore is used.
internal static class EasyLoginChecks
{
    private const long Account = 123456789;
    private const string Command = "trpc.login.ecdh.EcdhService.SsoNTLoginEasyLogin";

    internal static async Task<int> RunAsync()
    {
        int count = 0;
        var http = new RecordingHttp();
        using (var bot = Create(new TongSignProvider("http://localhost/api/", "synthetic", 0, http)))
        {
            var provider = (TongSignProvider)bot.Config.SignProvider!;
            var tickets = bot.Keystore.WLoginSigs;
            await provider.StartLoginAsync(false);
            Check(bot.Keystore.Uin == Account, "cached identity retained");
            var created = http.Created!;
            Check(created.Count == 3 && created["flow"]!.AsObject().Count == 2, "context imports no tickets");
            Check(created["flow"]!["kind"]!.GetValue<string>() == "easy"
                && created["flow"]!["uin"]!.GetValue<long>() == Account
                && created["sdk"]!["kind"]!.GetValue<string>() == "login_service", "fresh signing SDK");
            Check(tickets.A1.SequenceEqual(new byte[] { 1, 2, 3, 4 }) && tickets.D2.Length != 0,
                "no local ticket clearing to bypass the guard");
            Check(http.Actions.IsEmpty, "context creation does not report login success or restore a login key");
            count++;

            await ExchangeAndDecodeAsync(bot, provider, http);
            count++;

            var unusual = new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoNTLoginEasyLoginUnusualDevice", new byte[] { 0 }, 19);
            TongLoginBridge.Bind(bot, new UnusualEasyLoginEventReq(), unusual);
            Check(unusual.TongOperation == null, "no unusual continuation without decoded confirmation proof");
            await Fails(() => provider.PreparePacketAsync(unusual), "LOGIN_OPERATION_REQUIRED_OR_UNSUPPORTED");
            count++;
        }

        foreach (string problem in new[] { "account", "uid", "d2-only" })
        {
            var invalidHttp = new RecordingHttp();
            using var bot = Create(new TongSignProvider("http://localhost/api/", "synthetic", Account, invalidHttp));
            string expected;
            switch (problem)
            {
                case "account": bot.Keystore.Uin = Account + 1; expected = "CACHED_ACCOUNT_MISMATCH"; break;
                case "uid": bot.Keystore.Uid = ""; expected = "CACHED_NT_UID_REQUIRED"; break;
                default: bot.Keystore.WLoginSigs.A1 = []; expected = "CACHED_SESSION_WITHOUT_A1_UNSUPPORTED"; break;
            }
            await Fails(() => ((TongSignProvider)bot.Config.SignProvider!).StartLoginAsync(false), expected);
            Check(invalidHttp.Requests == 0, "invalid local recovery fails before HTTP");
        }
        count++;

        var shutdownHttp = new RecordingHttp();
        using (var bot = Create(new TongSignProvider("http://localhost/api/", "synthetic", Account, shutdownHttp)))
        {
            await ((TongSignProvider)bot.Config.SignProvider!).StartLoginAsync(false);
            await bot.Logout();
            Check(shutdownHttp.Actions.Last() == "close", "graceful logout releases the signing owner");
        }
        Check(shutdownHttp.Actions.Count(action => action == "close") == 1, "disposal cannot close the same owner twice");
        count++;

        var challengeHttp = new RecordingHttp();
        using (var bot = Create(new TongSignProvider("http://localhost/api/", "synthetic", Account, challengeHttp)))
        {
            var provider = (TongSignProvider)bot.Config.SignProvider!;
            await provider.StartLoginAsync(false);
            await ExchangeAndDecodeAsync(bot, provider, challengeHttp, NTLoginRetCode.LOGIN_ERROR_UNUSUAL_DEVICE);
            Check(challengeHttp.LastOutcome!["kind"]!.GetValue<string>() == "rejected"
                && !challengeHttp.Actions.Contains("initialize_account"), "unmapped challenge cannot initialize account");
        }
        count++;

        // Actual LoginCore must send KX, never run Online merely because D2/A2 exist.
        // A silent loopback peer yields a bounded timeout and an Unknown notification.
        var transportHttp = new RecordingHttp();
        using (var bot = Create(new TongSignProvider("http://localhost/api/", "synthetic", Account, transportHttp)))
        using (var listener = new TcpListener(IPAddress.Loopback, 0))
        {
            listener.Start();
            var accept = listener.AcceptTcpClientAsync();
            var client = (ClientListener)typeof(SocketContext).GetField("_client", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(bot.SocketContext)!;
            Check(await client.Connect("127.0.0.1", checked((ushort)((IPEndPoint)listener.LocalEndpoint).Port)), "loopback connected");
            using var peer = await accept;
            SetConnection(bot);
            var provider = (TongSignProvider)bot.Config.SignProvider!;
            provider.RequestTimeout = TimeSpan.FromMilliseconds(120);
            await Fails(() => bot.EventContext.GetLogic<WtExchangeLogic>().Login(Account, null, CancellationToken.None), "TimeoutException");
            Check(transportHttp.BoundOperations.SequenceEqual(new[] { "key_exchange" }), "cached session enters real key exchange");
            Check(!transportHttp.Actions.Contains("initialize_account") && !bot.IsOnline, "no simulated SDK/account restoration");
            Check(transportHttp.Actions.TakeLast(2).SequenceEqual(new[] { "dispatched", "timed_out" }), "real transport retains Unknown");
        }
        count++;

        return count;
    }

    private static BotContext Create(TongSignProvider provider)
    {
        var bot = BotFactory.Create(new BotConfig { Protocol = Protocols.Linux, SignProvider = provider, AutoReconnect = false, AutoReLogin = false, GetOptimumServer = false }, TongSignProvider.Profile54395);
        bot.Keystore.Uin = Account;
        bot.Keystore.Uid = "u_synthetic_cached_identity";
        bot.Keystore.WLoginSigs.A1 = [1, 2, 3, 4];
        bot.Keystore.WLoginSigs.A2 = [5, 6];
        bot.Keystore.WLoginSigs.D2 = [7, 8];
        bot.Keystore.WLoginSigs.D2Key = new byte[16];
        return bot;
    }

    private static async Task ExchangeAndDecodeAsync(BotContext bot, TongSignProvider provider, RecordingHttp? http,
        NTLoginRetCode state = NTLoginRetCode.LOGIN_SUCCESS)
    {
        SetConnection(bot);
        await provider.ConnectedAsync(1);
        var kx = new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoKeyExchange", "synthetic exchange bytes"u8.ToArray(), 1);
        TongLoginBridge.Bind(bot, new KeyExchangeEventReq(), kx);
        await provider.PreparePacketAsync(kx);
        await provider.DispatchedAsync(kx);
        await TongLoginBridge.CompleteAsync(bot, kx, new KeyExchangeEventResp([], []));
        byte[] sessionKey = Enumerable.Repeat((byte)42, 32).ToArray();
        bot.Keystore.State.KeyExchangeSession = (new byte[] { 21, 22 }, sessionKey);
        var evt = new EasyLoginEventReq();
        var (packet, _) = await bot.ServiceContext.Resolve(evt);
        packet.Sequence = 2;
        TongLoginBridge.Bind(bot, evt, packet);
        Check(packet.TongOperation == "easy_login" && packet.Command == Command, "EasyLogin real service binding");
        var encoded = ProtoHelper.Deserialize<NTLoginForwardRequest>(packet.Data.Span);
        var plain = ProtoHelper.Deserialize<LoginWire>(AesGcmProvider.Decrypt(encoded.Buffer, sessionKey));
        Check(ProtoHelper.Deserialize<NTLoginEasyLoginReqBody>(plain.Body.Span).A1.SequenceEqual(bot.Keystore.WLoginSigs.A1), "A1 stays in caller-encrypted body");
        var signature = await provider.PreparePacketAsync(packet);
        Check(signature?.SecSign?.Length == 48 && signature.SecToken?.Length == 0, "legal cold EasyLogin signature");
        if (http != null)
        {
            Check(http.LastSign!["body"]!.GetValue<string>() == Convert.ToHexString(packet.Data.Span).ToLowerInvariant(), "exact encoded bytes signed");
            Check(!http.Actions.Contains("initialize_account"), "not initialized on HTTP signing");
        }
        await provider.DispatchedAsync(packet);
        var response = new LoginWire
        {
            // Real success replies omit ErrorInfo; decoding them must still save A1/D2.
            Head = new NTLoginHead
            {
                ErrorInfo = state == NTLoginRetCode.LOGIN_SUCCESS
                    ? null!
                    : new NTLoginErrorInfo { ErrCode = (ulong)state }
            },
            Body = ProtoHelper.Serialize(new NTLoginEasyLoginRspBody {
                Tickets = new NTLoginTickets { A1 = [9, 10], A2 = [11], D2 = [12], D2Key = new byte[16] },
                SecProtect = new NTLoginSecProtect { UnusualDeviceCheckSig = [77] } })
        };
        var forward = new NTLoginForwardRequest { Buffer = AesGcmProvider.Encrypt(ProtoHelper.Serialize(response).Span, sessionKey), Type = 1 };
        var decoded = await bot.ServiceContext.Resolve(new BotSsoPacket(Command, ProtoHelper.Serialize(forward), 2));
        Check(decoded is EasyLoginEventResp easy && easy.State == state, "real AES-GCM/protobuf response decoder");
        Check(bot.Keystore.WLoginSigs.A1.SequenceEqual(state == NTLoginRetCode.LOGIN_SUCCESS ? new byte[] { 9, 10 } : new byte[] { 1, 2, 3, 4 }), "only successful responses replace local tickets");
        await TongLoginBridge.CompleteAsync(bot, packet, decoded);
        if (http != null)
        {
            Check(http.LastOutcome!["kind"]!.GetValue<string>() == (state == NTLoginRetCode.LOGIN_SUCCESS ? "succeeded" : "rejected"), "real decoded response completes matching login");
            Check(!http.Actions.Contains("initialize_account"), "success and SDK initialization remain separate");
        }
    }

    private static void SetConnection(BotContext bot) => typeof(SocketContext).GetProperty("Generation", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(bot.SocketContext, 1UL);
    private static void Check(bool value, string reason) { if (!value) throw new Exception(reason); }
    private static async Task Fails(Func<Task> action, string text)
    {
        try { await action(); }
        catch (Exception e) when (e.ToString().Contains(text, StringComparison.Ordinal)) { return; }
        throw new Exception("Expected: " + text);
    }

    private sealed class RecordingHttp : HttpMessageHandler
    {
        internal int Requests;
        internal JsonObject? Created;
        internal JsonObject? LastSign;
        internal JsonObject? LastOutcome;
        internal ConcurrentQueue<string> Actions { get; } = new();
        internal ConcurrentQueue<string> BoundOperations { get; } = new();
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            Interlocked.Increment(ref Requests);
            JsonObject value = new();
            string path = request.RequestUri!.AbsolutePath;
            if (request.Method == HttpMethod.Get) { value["security"] = "DisabledForShortUin"; value["generation"] = 1; }
            else
            {
                var body = JsonNode.Parse(await request.Content!.ReadAsStringAsync(ct))!.AsObject();
                if (path.EndsWith("/contexts", StringComparison.Ordinal))
                {
                    Created = body;
                    value = new() { ["context_id"] = "synthetic-owner", ["generation"] = 1 };
                }
                else if (path.EndsWith("/sec-sign", StringComparison.Ordinal))
                {
                    LastSign = body;
                    value = new() { ["sec_sign"] = new string('a', 96), ["sec_token"] = "", ["sec_extra"] = "1201ff" };
                }
                else
                {
                    var action = body["action"]!.AsObject();
                    string op = action["op"]!.GetValue<string>();
                    Actions.Enqueue(op);
                    if (op == "bind_login") BoundOperations.Enqueue(action["operation"]!.GetValue<string>());
                    if (op == "complete_login") LastOutcome = action["outcome"]!.AsObject();
                    value = op.StartsWith("bind_", StringComparison.Ordinal)
                        ? new() { ["request_id"] = Guid.NewGuid().ToString() } : new() { ["generation"] = 1 };
                }
            }
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(new JsonObject { ["code"] = 0, ["message"] = "OK", ["value"] = value }.ToJsonString()) };
        }
    }
}
