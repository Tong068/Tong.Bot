using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Events;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Services;

namespace Lagrange.Core.Common;

// No QQ credentials, tickets, cache or token are sent to Tong.sign.
public sealed partial class TongSignProvider : BotSignProvider, IDisposable
{
    public const string Qua54395 = "V1_LNX_NQ_3.2.35_54395_GW_B";
    private readonly HttpClient _http;
    private readonly long _configuredUin;
    private readonly SemaphoreSlim _actions = new(1, 1);
    private readonly SemaphoreSlim _security = new(1, 1);
    private string? _contextId;
    private ulong _generation = 1;
    private bool _uncertain;
    private bool _closed;
    private bool _disposed;
    private (string Path, string Key, string Body, string? RequestId)? _pendingHttp;
    public TimeSpan RequestTimeout { get; set; } = TimeSpan.FromSeconds(30);

    public TongSignProvider(string baseUrl, string accessToken, long configuredUin, HttpMessageHandler? handler = null)
    {
        if (configuredUin < 0 || configuredUin > uint.MaxValue) throw new ArgumentOutOfRangeException(nameof(configuredUin));
        _configuredUin = configuredUin;
        _http = handler == null ? new HttpClient() : new HttpClient(handler);
        _http.BaseAddress = Tong.Sign.MacOS.TongMacSdkClient.NormalizeBaseUrl(baseUrl);
        _http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", accessToken);
        _http.Timeout = TimeSpan.FromSeconds(20);
    }

    public static BotAppInfo Profile54395 => new()
    {
        Os = "Linux", Kernel = "Linux", VendorOs = "linux", Qua = Qua54395,
        CurrentVersion = "3.2.35-54395", PtVersion = "2.0.0", SsoVersion = 19,
        PackageName = "com.tencent.qq", ApkSignatureMd5 = "com.tencent.qq"u8.ToArray(),
        AppId = 1600001615, SubAppId = 537403759, AppClientVersion = 54395,
        SdkInfo = new WtLoginSdkInfo { SdkBuildTime = 0, SdkVersion = "nt.wtlogin.0.0.1", MiscBitMap = 32764, SubSigMap = 0, MainSigMap = (Sig)169742560 }
    };
    public void ValidateProfile()
    {
        var p = Context.AppInfo;
        if (Context.Config.Protocol != Protocols.Linux || p.Qua != Qua54395 || p.CurrentVersion != "3.2.35-54395"
            || p.AppId != 1600001615 || p.SubAppId != 537403759 || p.AppClientVersion != 54395 || p.SsoVersion != 19
            || p.Os != "Linux" || p.Kernel != "Linux" || p.VendorOs != "linux" || p.PackageName != "com.tencent.qq"
            || p.PtVersion != "2.0.0" || !p.ApkSignatureMd5.AsSpan().SequenceEqual("com.tencent.qq"u8)
            || p.SdkInfo.SdkVersion != "nt.wtlogin.0.0.1" || p.SdkInfo.MiscBitMap != 32764 || p.SdkInfo.SubSigMap != 0
            || p.SdkInfo.SdkBuildTime != 0 || (uint)p.SdkInfo.MainSigMap != 169742560)
            throw new NotSupportedException("TONG_PROFILE_MISMATCH: complete 54395 BotAppInfo required");
    }
    public override bool IsWhiteListCommand(string cmd) => TongCommands.Signed.Contains(cmd);
    public override Task<SsoSecureInfo?> GetSecSign(long uin, string cmd, int seq, ReadOnlyMemory<byte> body)
        => throw new InvalidOperationException("TONG_EXPLICIT_PACKET_BINDING_REQUIRED");

    internal async Task StartLoginAsync(bool passwordLogin)
    {
        ValidateProfile();
        if (_contextId != null) throw new InvalidOperationException("TONG_EXPLICIT_RETRY_REQUIRED");
        if (Context.Keystore.WLoginSigs.A1.Length != 0)
        {
            // A1 and the cached QQ session remain local. Reauthenticate through a NEW
            // LoginService SDK; an existing D2 never implies restored signing state.
            long account = Context.Keystore.Uin;
            if (account <= 0 || account > uint.MaxValue || (_configuredUin != 0 && _configuredUin != account))
                throw new InvalidOperationException("TONG_CACHED_ACCOUNT_MISMATCH");
            string uid = Context.Keystore.Uid;
            if (!uid.StartsWith("u_", StringComparison.Ordinal) || uid.Length is < 3 or > 128
                || uid.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '_' and not '-'))
                throw new NotSupportedException("TONG_CACHED_NT_UID_REQUIRED");
            await CreateAsync(new JsonObject { ["kind"] = "easy", ["uin"] = account },
                new JsonObject { ["kind"] = "login_service" });
            return;
        }
        if (Context.Keystore.WLoginSigs.D2.Length != 0 || Context.Keystore.WLoginSigs.A2.Length != 0)
            throw new NotSupportedException("TONG_CACHED_SESSION_WITHOUT_A1_UNSUPPORTED");
        Context.Keystore.Uin = passwordLogin ? _configuredUin : 0;
        await CreateAsync(passwordLogin
            ? new JsonObject { ["kind"] = "password", ["uin"] = _configuredUin }
            : new JsonObject { ["kind"] = "qr", ["configured_uin"] = _configuredUin == 0 ? null : JsonValue.Create(_configuredUin), ["account_push"] = false },
            new JsonObject { ["kind"] = "login_service" });
        if (passwordLogin && Context.Keystore.State.KeyExchangeSession != null)
            await ActionAsync(new JsonObject { ["op"] = "use_cached_login_key" });
    }
    // AccountPush is explicit; callers must construct its real protocol material themselves.
    public async Task CreateAsync(JsonObject flow, JsonObject sdk)
    {
        ValidateProfile();
        await _actions.WaitAsync();
        try
        {
            if (_uncertain) throw new InvalidOperationException("TONG_HTTP_OUTCOME_UNKNOWN");
            if (_contextId != null || _closed) throw new InvalidOperationException("TONG_CONTEXT_ALREADY_CREATED_OR_CLOSED");
            var value = await PostAsync("tong/v1/contexts", new JsonObject {
                ["device_id"] = Convert.ToHexString(Context.Keystore.Guid).ToLowerInvariant(), ["flow"] = flow.DeepClone(), ["sdk"] = sdk.DeepClone() });
            _contextId = Text(value, "context_id");
            _generation = value["generation"]!.GetValue<ulong>();
            if (ContextCreatedAsync is { } created) await created(_contextId);
            _pump ??= PumpAsync();
        }
        finally { _actions.Release(); }
    }
    internal Task ConnectedAsync(ulong generation) => ActionAsync(new JsonObject { ["op"] = "connect", ["connection_generation"] = generation });
    public Task<bool> ConnectAsync() => Context.SocketContext.Connect();
    public Task<JsonObject> CancelAsync() => ActionAsync(new JsonObject { ["op"]="cancel" });
    public Task<JsonObject> RetryAsync() => ActionAsync(new JsonObject { ["op"]="retry" });
    public Task<JsonObject> RebuildSameSdkAsync() => ActionAsync(new JsonObject { ["op"]="rebuild_same_sdk" });
    public Task<JsonObject> StartNextAsync(JsonObject flow,JsonObject sdk) => ActionAsync(new JsonObject { ["op"]="start_next",["flow"]=flow.DeepClone(),["sdk"]=sdk.DeepClone() });
    public async Task<JsonObject> StatusAsync()
    {
        using var response = await _http.GetAsync(ContextPath);
        return await ReadAsync(response);
    }
    private string ContextPath => "tong/v1/contexts/" + (_contextId ?? throw new InvalidOperationException("TONG_CONTEXT_REQUIRED"));
    public async Task<JsonObject> ActionAsync(JsonObject action)
    {
        bool lifecycle = Text(action,"op") is "connect" or "cancel" or "close" or "retry" or "start_next" or "rebuild_same_sdk" or "initialize_account";
        if (lifecycle) await _reportLane.WaitAsync();
        try { return await ActionCoreAsync(action); }
        finally { if (lifecycle) _reportLane.Release(); }
    }
    private async Task<JsonObject> ActionCoreAsync(JsonObject action)
    {
        await _actions.WaitAsync();
        try
        {
            if ((_uncertain || _closed) && Text(action,"op") != "close") throw new InvalidOperationException("TONG_HTTP_OUTCOME_UNKNOWN_OR_CLOSED");
            var value = await PostAsync(ContextPath + "/actions", new JsonObject { ["generation"] = _generation, ["action"] = action.DeepClone() });
            if (value["generation"] != null) _generation = value["generation"]!.GetValue<ulong>();
            if (Text(action,"op") is "cancel" or "close" or "retry" or "start_next" or "rebuild_same_sdk")
                Context.PacketContext.RetireTongPending();
            return value;
        }
        finally { _actions.Release(); }
    }
    internal async Task<SsoSecureInfo?> PreparePacketAsync(BotSsoPacket packet)
    {
        if (packet.TongPrepared != null) { packet.TongConnectionGeneration=packet.TongPrepared.Binding["connection_generation"]!.GetValue<ulong>(); packet.TongTransportUin=packet.TongPrepared.Binding["transport_uin"]!.GetValue<long>(); return packet.TongPrepared.Signature; } // already signed security/verification
        if (packet.Sequence < 0) throw new InvalidOperationException("TONG_SEQUENCE_OUT_OF_RANGE");
        if (packet.Command.StartsWith("trpc.o3.", StringComparison.Ordinal)) throw new InvalidOperationException("TONG_PREPARED_SECURITY_REQUIRED");
        if (packet.TongOperation == null && (packet.Command.StartsWith("wtlogin", StringComparison.Ordinal) || packet.Command.StartsWith("trpc.login.", StringComparison.Ordinal)))
            throw new NotSupportedException("TONG_LOGIN_OPERATION_REQUIRED_OR_UNSUPPORTED");
        if (packet.TongOperation == null && !IsWhiteListCommand(packet.Command)) return null;
        await EnsureSecurityAsync();
        packet.TongConnectionGeneration=Context.SocketContext.Generation;
        long transportUin = packet.TongTransportUin ?? (packet.TongOperation is "qr_fetch" or "qr_poll" ? 0 : Context.Keystore.Uin);
        packet.TongTransportUin=transportUin;
        var binding = Binding(packet, transportUin);
        var action = new JsonObject { ["op"] = packet.TongOperation == null ? "bind_account" : "bind_login",
            ["binding"] = binding.DeepClone(), ["body_sha256"] = Convert.ToHexString(SHA256.HashData(packet.Data.Span)).ToLowerInvariant() };
        if (packet.TongOperation != null) action["operation"] = packet.TongOperation;
        var bound = await ActionAsync(action);
        string requestId = Text(bound,"request_id");
        JsonObject signature;
        await _actions.WaitAsync();
        try
        {
            if (_uncertain) throw new InvalidOperationException("TONG_HTTP_OUTCOME_UNKNOWN");
            signature = await PostAsync("sign/sec-sign", new JsonObject {
                ["uin"] = transportUin, ["command"] = packet.Command,
                ["seq"] = packet.Sequence, ["body"] = Convert.ToHexString(packet.Data.Span).ToLowerInvariant(),
                ["guid"] = Convert.ToHexString(Context.Keystore.Guid).ToLowerInvariant(), ["qua"] = Context.AppInfo.Qua }, requestId);
        }
        finally { _actions.Release(); }
        var secInfo = DecodeSignature(signature);
        if (packet.TongOperation != null) packet.TongPrepared = new TongPrepared(requestId,binding,secInfo,false,false);
        return secInfo;
    }
    private JsonObject Binding(BotSsoPacket p, long uin) => new() {
        ["connection_generation"] = p.TongConnectionGeneration == 0 ? Context.SocketContext.Generation : p.TongConnectionGeneration, ["seq"] = p.Sequence, ["command"] = p.Command, ["transport_uin"] = uin };
    internal async Task DispatchedAsync(BotSsoPacket p)
    {
        if (p.TongPrepared is not { } h) return;
        await ActionAsync(h.Verification ? new JsonObject { ["op"]="verification_dispatched",["verification_id"]=h.Id }
            : new JsonObject { ["op"]="dispatched",["callback"]=h.Callback() });
    }
    internal async Task TimedOutAsync(BotSsoPacket p)
    {
        if (p.TongPrepared is not { } h) return;
        await ActionAsync(h.Verification ? new JsonObject { ["op"]="verification_timed_out",["verification_id"]=h.Id }
            : new JsonObject { ["op"]="timed_out",["callback"]=h.Callback() });
    }
    internal async Task CompleteLoginAsync(BotSsoPacket p, JsonObject outcome)
    {
        var h = p.TongPrepared ?? throw new InvalidOperationException("TONG_REQUEST_HANDLE_REQUIRED");
        await ActionAsync(new JsonObject { ["op"]="complete_login",["callback"]=h.Callback(),["outcome"]=outcome });
    }
    public async Task InitializeAccountAsync()
    {
        await ActionAsync(new JsonObject { ["op"]="initialize_account" });
        await EnsureSecurityAsync();
    }
    public async Task EnsureSecurityAsync()
    {
        await _security.WaitAsync();
        try
        {
            var status = await StatusAsync();
            if (Text(status,"security") != "RequestDue") return;
            var result = await ActionAsync(new JsonObject { ["op"]="prepare_security",
                ["connection_generation"]=Context.SocketContext.Generation,["seq"]=Context.ServiceContext.GetNewSequence() });
            var binding = (JsonObject)result["binding"]!.DeepClone();
            var packet = new BotSsoPacket(Text(result,"command"),Convert.FromHexString(Text(result,"body")),binding["seq"]!.GetValue<int>()) {
                TongPrepared = new TongPrepared(Text(result,"request_id"),binding,DecodeSignature((JsonObject)result["signature"]!),true,false) };
            // Direct prepared path. No normal provider recursion and no body re-encoding.
            var response = await Context.PacketContext.SendPacket(packet,new ServiceAttribute(packet.Command,RequestType.D2Auth,
                Context.Keystore.WLoginSigs.D2.Length == 0 ? EncryptType.EncryptEmpty : EncryptType.EncryptD2Key));
            await CompleteSecurityAsync(packet,response);
        }
        finally { _security.Release(); }
    }
    internal Task<JsonObject> CompleteSecurityAsync(BotSsoPacket p, BotSsoPacket response) => ActionAsync(new JsonObject {
        ["op"]="complete_security",["callback"]=p.TongPrepared!.Callback(),["response"]=Convert.ToHexString(response.Data.Span).ToLowerInvariant() });

    // Raw explicit bridges for caller-owned, already encoded/decoded flows absent from stock Milky.
    // The decoder must verify the response and select SmsContinuation from its challenge context.
    public async Task SendLoginAsync(string operation, BotSsoPacket packet, long transportUin,
        Func<BotSsoPacket,Task<JsonObject>> decode, EncryptType encryption)
    {
        packet.Sequence = Context.ServiceContext.GetNewSequence(); packet.TongOperation=operation; packet.TongTransportUin=transportUin;
        packet.TongDecoder=decode;
        var response = await Context.PacketContext.SendPacket(packet,new ServiceAttribute(packet.Command,RequestType.D2Auth,encryption));
        try { await CompleteLoginAsync(packet,await decode(response)); }
        catch { await TimedOutAsync(packet); throw; }
    }
    public async Task<string> SendVerificationAsync(string operation, string policy, BotSsoPacket packet,
        Func<BotSsoPacket,Task<JsonObject>> decode, EncryptType encryption)
    {
        await EnsureSecurityAsync();
        packet.Sequence = Context.ServiceContext.GetNewSequence();
        // Snapshot before the HTTP preparation; callers may reuse their input array while awaiting.
        packet = new BotSsoPacket(packet.Command,packet.Data.ToArray(),packet.Sequence);
        var binding = Binding(packet,Context.Keystore.Uin);
        var result = await ActionAsync(new JsonObject { ["op"]="prepare_verification",["operation"]=operation,["policy"]=policy,
            ["binding"]=binding.DeepClone(),["body"]=Convert.ToHexString(packet.Data.Span).ToLowerInvariant() });
        if (Text(result,"body") != Convert.ToHexString(packet.Data.Span).ToLowerInvariant() || Text(result,"command") != packet.Command)
            throw new InvalidOperationException("TONG_PREPARED_BYTES_MISMATCH");
        // null means FixedList explicitly chose unsigned; Required must never fall back to null.
        var signature = result["signature"] is JsonObject s ? DecodeSignature(s) : null;
        if (policy=="required" && signature==null) throw new InvalidOperationException("TONG_REQUIRED_SIGNATURE_MISSING");
        string verificationId = Text(result,"verification_id");
        packet.TongPrepared=new TongPrepared(verificationId,binding,signature,false,true); packet.TongDecoder=decode;
        var response=await Context.PacketContext.SendPacket(packet,new ServiceAttribute(packet.Command,RequestType.D2Auth,encryption));
        try { await CompleteVerificationAsync(verificationId,await decode(response)); }
        catch { await TimedOutAsync(packet); throw; }
        return verificationId;
    }
    public Task<JsonObject> CompleteVerificationAsync(string id, JsonObject outcome) => ActionAsync(new JsonObject { ["op"]="complete_verification",["verification_id"]=id,["outcome"]=outcome });
    public Task<JsonObject> SmsReceivedAsync(string sendId) => ActionAsync(new JsonObject { ["op"]="sms_received",["verification_id"]=sendId });
    public Task<JsonObject> UplinkSmsSentAsync(string infoId) => ActionAsync(new JsonObject { ["op"]="uplink_sms_sent",["verification_id"]=infoId });
    public Task<JsonObject> VerificationDispatchedAsync(string id) => ActionAsync(new JsonObject { ["op"]="verification_dispatched",["verification_id"]=id });
    internal async Task<string> BeginCaptchaAsync()
    {
        var r=await ActionAsync(new JsonObject { ["op"]="begin_verification",["operation"]="captcha" }); string key=Text(r,"verification_id");
        return key;
    }
    internal async Task LateResponseAsync(BotSsoPacket request, BotSsoPacket response)
    {
        if (request.TongPrepared is not { } h) return;
        if (h.Security) await CompleteSecurityAsync(request,response);
        else if (request.TongDecoder != null)
        {
            var outcome=await request.TongDecoder(response);
            if (h.Verification) await CompleteVerificationAsync(h.Id,outcome); else await CompleteLoginAsync(request,outcome);
        }
        else
        {
            var decoded=await Context.ServiceContext.Resolve(response);
            await TongLoginBridge.CompleteAsync(Context,request,decoded);
        }
    }
    public async Task CloseAsync()
    {
        await _pumpStop.CancelAsync();
        if (_pump is not null) await _pump;
        if (_closed) return;
        if (_uncertain)
        {
            await ReconcileAsync();
            if (_contextId is not null)
            {
                var status=await StatusAsync();
                _generation=status["generation"]!.GetValue<ulong>();
            }
        }
        if (_contextId==null) return;
        await ActionAsync(new JsonObject { ["op"]="close" }); _closed=true;
    }
    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try { CloseAsync().GetAwaiter().GetResult(); }
        catch { Context.LogWarning("Tong.sign", "TONG_CLOSE_UNCONFIRMED"); }
        finally { _http.Dispose(); }
    }
    internal static string Text(JsonObject obj,string key) => obj[key]?.GetValue<string>() ?? throw new InvalidOperationException("TONG_RESPONSE_FIELD_MISSING");
    public static SsoSecureInfo DecodeSignature(JsonObject value)
    {
        var sign=Convert.FromHexString(Text(value,"sec_sign")); var token=Convert.FromHexString(Text(value,"sec_token")); var extra=Convert.FromHexString(Text(value,"sec_extra"));
        if (sign.Length!=48 || extra.Length==0) throw new InvalidOperationException("TONG_SIGNATURE_INVALID");
        return new SsoSecureInfo { SecSign=sign,SecToken=token,SecExtra=extra };
    }
    private async Task<JsonObject> PostAsync(string path, JsonObject body, string? requestId=null)
    {
        string id=Guid.NewGuid().ToString(); string json=body.ToJsonString();
        _pendingHttp=(path,id,json,requestId);
        for (int attempt=0;;attempt++)
        {
            using var request=new HttpRequestMessage(HttpMethod.Post,path) { Content=new StringContent(json,Encoding.UTF8,"application/json") };
            request.Headers.Add("Idempotency-Key",id);
            if (requestId!=null) { request.Headers.Add("X-Tong-Context",_contextId); request.Headers.Add("X-Tong-Request",requestId); }
            try { using var response=await _http.SendAsync(request); var result=await ReadAsync(response); _pendingHttp=null; return result; }
            catch (Exception e) when (e is HttpRequestException or TaskCanceledException or System.Text.Json.JsonException)
            {
                if (attempt==0) continue; // same HTTP ID/content only; never retries QQ transport
                _uncertain=true; throw new InvalidOperationException("TONG_HTTP_OUTCOME_UNKNOWN",e);
            }
        }
    }
    private static async Task<JsonObject> ReadAsync(HttpResponseMessage response)
    {
        if ((int)response.StatusCode == 504) throw new HttpRequestException("TONG_HTTP_OUTCOME_UNKNOWN");
        var text=await response.Content.ReadAsStringAsync();
        var root=JsonNode.Parse(text) as JsonObject ?? throw new InvalidOperationException("TONG_RESPONSE_INVALID");
        if (!response.IsSuccessStatusCode || root["code"]?.GetValue<int>()!=0)
            throw new InvalidOperationException(root["message"]?.GetValue<string>() is { } code && code.Length is > 0 and <= 100
                && code.All(c => c is >= 'A' and <= 'Z' or >= '0' and <= '9' or '_') ? "TONG_" + code : "TONG_HTTP_REJECTED");
        return root["value"] as JsonObject ?? throw new InvalidOperationException("TONG_RESPONSE_INVALID");
    }
    public async Task ReconcileAsync()
    {
        await _actions.WaitAsync();
        try
        {
            if (!_uncertain || _pendingHttp is not { } pending) return;
            using var request=new HttpRequestMessage(HttpMethod.Post,pending.Path) { Content=new StringContent(pending.Body,Encoding.UTF8,"application/json") };
            request.Headers.Add("Idempotency-Key",pending.Key);
            if (pending.RequestId is not null) { request.Headers.Add("X-Tong-Context",_contextId); request.Headers.Add("X-Tong-Request",pending.RequestId); }
            using var response=await _http.SendAsync(request);
            var value=await ReadAsync(response);
            if (pending.Path.EndsWith("/contexts",StringComparison.Ordinal)) _contextId=Text(value,"context_id");
            if (value["generation"] is not null) _generation=value["generation"]!.GetValue<ulong>();
            _pendingHttp=null; _uncertain=false;
            Context.InterruptTransport(); // recovered sign/prepare replies are never dispatched again
        }
        finally { _actions.Release(); }
    }
}
internal sealed record TongPrepared(string Id,JsonObject Binding,SsoSecureInfo? Signature,bool Security,bool Verification,bool Report=false)
{
    internal JsonObject Callback() => new() { ["request_id"]=Id,["binding"]=Binding.DeepClone() };
}
