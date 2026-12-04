using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Events.EventArgs;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Internal.Events.System;
using Tong.Sign.MacOS;

namespace Lagrange.Core.Common;

public sealed class TongMacSignProvider : BotSignProvider, IDisposable
{
    private readonly TongMacSdkClient _sdk;
    private readonly string _deviceId;
    private readonly long _configuredUin;
    private readonly bool _newDevice;
    private readonly SemaphoreSlim _owner = new(1, 1);
    private readonly CancellationTokenSource _stop = new();
    private readonly HashSet<string> _configuredCommands = new(StringComparer.Ordinal);
    private string? _identity;
    private ulong _connection;
    private long _identityEpoch;
    private uint _shortMode = 1;
    private Task? _refresh;
    private CancellationToken _loginCancellation;
    private bool _disposed;
    private bool _reconnectOnline;
    private bool _bound;
    private bool _profileRejected;
    public TimeSpan RequestTimeout { get; set; } = TimeSpan.FromSeconds(25);
    public string DeviceId => _deviceId;
    public string? ContextId => _sdk.ContextId;
    public Func<string, Task>? ContextCreatedAsync { get; set; }
    public Task<MacSdkStatus> StatusAsync(CancellationToken ct = default) => _sdk.StatusAsync(ct);
    internal long IdentityEpoch => Interlocked.Read(ref _identityEpoch);
    internal CancellationToken Lifetime => _stop.Token;
    internal CancellationToken LoginCancellation => _loginCancellation;

    public TongMacSignProvider(string baseUrl, string accessToken, string deviceId, long configuredUin,
        bool newDevice = false, HttpMessageHandler? handler = null)
    {
        if (configuredUin < 0 || configuredUin > uint.MaxValue) throw new ArgumentOutOfRangeException(nameof(configuredUin));
        if (deviceId.Length is < 1 or > 128 || deviceId.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '-' and not '_'))
            throw new ArgumentException("TONG_MAC_DEVICE_LABEL_INVALID");
        _deviceId = deviceId; _configuredUin = configuredUin; _newDevice = newDevice;
        _sdk = new TongMacSdkClient(baseUrl, accessToken, handler);
    }

    public override bool IsWhiteListCommand(string cmd)
    {
        lock (_configuredCommands)
            return TongMacCommands.Required.Contains(cmd) || _configuredCommands.Contains(cmd);
    }
    public override Task<SsoSecureInfo?> GetSecSign(long uin, string cmd, int seq, ReadOnlyMemory<byte> body)
        => throw new InvalidOperationException("TONG_MAC_EXPLICIT_PACKET_BINDING_REQUIRED");

    public async Task InitializeAsync(CancellationToken ct = default)
    {
        TongMacProfile.Validate(Context.Config.Protocol, Context.AppInfo);
        if (_profileRejected) throw new InvalidOperationException("TONG_MAC_SERVICE_PROFILE_REJECTED");
        await _owner.WaitAsync(ct);
        try { await CreateAndBindAsync(ct); }
        finally { _owner.Release(); }
    }
    private async Task CreateAndBindAsync(CancellationToken ct)
    {
        if (_disposed || _stop.IsCancellationRequested) throw new InvalidOperationException("TONG_MAC_PROVIDER_CLOSED");
        TongMacProfile.Validate(Context.Config.Protocol, Context.AppInfo);
        if (_profileRejected) throw new InvalidOperationException("TONG_MAC_SERVICE_PROFILE_REJECTED");
        if (_sdk.OutcomeUnknown) await _sdk.ReconcileAsync(ct);
        if (_sdk.HasContext && _bound) return;
        var ks = Context.Keystore;
        bool bound = ks.TongMacDeviceId == _deviceId && ks.TongMacProfile == TongMacSdkClient.Profile;
        bool empty = ks.Uin == 0 && ks.Uid.Length == 0 && ks.WLoginSigs.A1.Length == 0
            && ks.WLoginSigs.A2.Length == 0 && ks.WLoginSigs.D2.Length == 0;
        if (!bound && (!_newDevice || !empty || ks.TongMacDeviceId is not null || ks.TongMacProfile is not null))
            throw new InvalidOperationException("TONG_MAC_CACHE_BINDING_REQUIRED: preserve the existing cache and explicitly create a new device");
        if (_configuredUin != 0 && ks.Uin != 0 && ks.Uin != _configuredUin)
            throw new InvalidOperationException("TONG_MAC_CACHED_ACCOUNT_MISMATCH");
        if (!_sdk.HasContext)
        {
            try { await _sdk.CreateAsync(_deviceId, ct); }
            catch (MacSdkException e) when (e.Message is "MACOS_SERVICE_PROFILE_MISMATCH" or "MACOS_SERVICE_POLICY_MISMATCH" or "MACOS_DEVICE_GUID_INVALID")
            { _profileRejected = true; throw; }
        }
        byte[] guid = Convert.FromHexString(_sdk.DeviceGuid!);
        if (bound && !ks.Guid.AsSpan().SequenceEqual(guid))
        {
            await _sdk.CloseAsync(ct);
            throw new InvalidOperationException("TONG_MAC_DEVICE_IDENTITY_MISMATCH");
        }
        if (!bound)
        {
            ks.Guid = guid; ks.TongMacDeviceId = _deviceId; ks.TongMacProfile = TongMacSdkClient.Profile;
            ks.DeviceModel = "Macmini8,1";
        }
        _identity = null; _connection = 0;
        _bound = true;
        if (ContextCreatedAsync is { } created) await created(_sdk.ContextId!);
        Interlocked.Increment(ref _identityEpoch);
        _refresh ??= RefreshLoopAsync();
    }

    internal async Task StartLoginAsync(long uin, bool password, CancellationToken ct)
    {
        await InitializeAsync(ct);
        var ks = Context.Keystore;
        if (ks.WLoginSigs.A1.Length != 0)
        {
            if (ks.Uin <= 0 || (uin != 0 && uin != ks.Uin) || (_configuredUin != 0 && _configuredUin != ks.Uin))
                throw new InvalidOperationException("TONG_MAC_CACHED_ACCOUNT_MISMATCH");
            if (!ks.Uid.StartsWith("u_", StringComparison.Ordinal)) throw new InvalidOperationException("TONG_MAC_CACHED_UID_REQUIRED");
        }
        else
        {
            if (ks.WLoginSigs.D2.Length != 0 || ks.WLoginSigs.A2.Length != 0)
                throw new InvalidOperationException("TONG_MAC_CACHED_SESSION_WITHOUT_A1");
            long account = uin == 0 ? _configuredUin : uin;
            if (password && (account <= 0 || account > uint.MaxValue || (_configuredUin != 0 && account != _configuredUin)))
                throw new InvalidOperationException("TONG_MAC_PASSWORD_ACCOUNT_MISMATCH");
            ks.Uin = password ? account : 0;
            if (password && ks.WLoginSigs.TgtgtKey.Length == 0)
                ks.WLoginSigs.TgtgtKey = System.Security.Cryptography.RandomNumberGenerator.GetBytes(16);
        }
        _loginCancellation = ct;
    }

    internal void ValidateAccount(long uin)
    {
        if (uin <= 0 || uin > uint.MaxValue || (_configuredUin != 0 && uin != _configuredUin)
            || (Context.Keystore.Uin != 0 && Context.Keystore.Uin != uin))
            throw new InvalidOperationException("TONG_MAC_QR_ACCOUNT_MISMATCH");
    }
    internal void LoginCompleted() => _loginCancellation = default;

    private async Task SynchronizeAsync(CancellationToken ct)
    {
        if (_sdk.OutcomeUnknown)
        {
            await _sdk.ReconcileAsync(ct);
            Context.SocketContext.Disconnect();
            throw new IOException("TONG_MAC_HTTP_RECONCILED_RECONNECT_REQUIRED");
        }
        await CreateAndBindAsync(ct);
        MacSdkStatus status;
        try { status = await _sdk.StatusAsync(ct); }
        catch (MacSdkException e) when (e.Status == 404)
        {
            await _sdk.ForgetMissingContextAsync(ct);
            _bound = false;
            Context.SocketContext.Disconnect();
            await CreateAndBindAsync(ct);
            throw new IOException("TONG_MAC_CONTEXT_RECREATED_RECONNECT_REQUIRED");
        }
        if (status.Closed) throw new MacSdkException("TONG_MAC_CONTEXT_CLOSED");
        if (Context.SocketContext.Generation == 0 || !Context.SocketContext.Connected)
            throw new IOException("TONG_MAC_CONNECTION_REQUIRED");
        if (_connection != Context.SocketContext.Generation)
        {
            await _sdk.ResetConnectionAsync(ct);
            _connection = Context.SocketContext.Generation;
        }
        string identity = Context.Keystore.Uin == 0 ? "" : Context.Keystore.Uin.ToString(System.Globalization.CultureInfo.InvariantCulture);
        if (_configuredUin != 0 && identity.Length != 0 && Context.Keystore.Uin != _configuredUin)
            throw new InvalidOperationException("TONG_MAC_ACCOUNT_MISMATCH");
        if (_identity != identity)
        {
            Interlocked.Increment(ref _identityEpoch);
            Context.PacketContext.RetireMacPending();
            await _sdk.UpdateIdentityAsync(identity, ct);
            _identity = identity;
        }
    }
    private async Task<MacSdkStatus> ReadStatusAsync(CancellationToken ct)
    {
        var status = await _sdk.StatusAsync(ct);
        _shortMode = status.ShortMode;
        lock (_configuredCommands)
        {
            _configuredCommands.Clear();
            _configuredCommands.UnionWith(status.Commands);
        }
        return status;
    }
    private async Task EnsureSecurityCoreAsync(CancellationToken ct)
    {
        await SynchronizeAsync(ct);
        // Configuration then device acquisition. The owner decides refresh/backoff.
        for (int i = 0; i < 2; i++)
        {
            var status = await ReadStatusAsync(ct);
            if (!status.SecurityReady) break;
            try
            {
                if (!await _sdk.PollAsync(Context.ServiceContext.GetNewSequence(), new Transport(this), ct)) break;
            }
            catch (MacSdkException e) when (e.Status is >= 400 and < 500 && e.Status != 404)
            {
                // An authenticated protocol rejection is final for that handle.
                // Polling the owner again permits its normal device/backoff decision.
                if (i == 1 && !status.TokenReady) throw;
            }
        }
        if (!(await ReadStatusAsync(ct)).TokenReady) throw new MacSdkException("MACOS_AUTHENTICATED_TOKEN_UNAVAILABLE");
    }
    public async Task EnsureSecurityAsync(CancellationToken ct = default)
    {
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, _stop.Token);
        await _owner.WaitAsync(linked.Token);
        try { await EnsureSecurityCoreAsync(linked.Token); }
        finally { _owner.Release(); }
    }
    internal async Task<MacPrepared> PrepareAsync(BotSsoPacket packet, CancellationToken ct)
    {
        await _owner.WaitAsync(ct);
        try
        {
            if (packet.Command.StartsWith("trpc.o3.", StringComparison.Ordinal))
                throw new InvalidOperationException("TONG_MAC_PREPARED_SECURITY_REQUIRED");
            if ((packet.Command.StartsWith("wtlogin", StringComparison.Ordinal) || packet.Command.StartsWith("trpc.login.", StringComparison.Ordinal))
                && packet.TongOperation is null)
                throw new NotSupportedException("TONG_MAC_LOGIN_ENTRY_UNSUPPORTED: use the wired QR/password/EasyLogin entry");
            await SynchronizeAsync(ct);
            SsoSecureInfo? signature = null;
            // Authenticated command additions are read before classifying every request.
            await ReadStatusAsync(ct);
            if (IsWhiteListCommand(packet.Command))
            {
                await EnsureSecurityCoreAsync(ct);
                var result = await _sdk.SignAsync(packet.Command, packet.Sequence, packet.Data, ct);
                signature = DecodeSignature(packet.Command, result, false);
            }
            return new MacPrepared(signature, _connection, IdentityEpoch, Context.Keystore.Uin);
        }
        finally { _owner.Release(); }
    }
    private SsoSecureInfo DecodeSignature(string command, MacSignature signature, bool security)
    {
        bool shortCommand = TongMacCommands.Short.Contains(command);
        if (shortCommand && _shortMode == 0) throw new InvalidDataException("TONG_MAC_SIGNATURE_BYPASS_UNSUPPORTED");
        int length = shortCommand && _shortMode == 1 ? 28 : 96;
        TongMacSignature.Validate(signature.Sign, length);
        if (signature.Extra.Length == 0 || (!security && signature.Token.Length == 0))
            throw new InvalidDataException("TONG_MAC_SIGNATURE_TUPLE_INVALID");
        return new SsoSecureInfo { SecSign = signature.Sign, SecToken = signature.Token, SecExtra = signature.Extra };
    }
    private sealed class Transport(TongMacSignProvider owner) : IMacQqSecurityTransport, IMacQqReportTransport
    {
        public async Task<byte[]> ExchangeAsync(MacSecurityPacket packet, CancellationToken cancellationToken)
        {
            if (packet.Command != "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey")
                throw new InvalidDataException("TONG_MAC_SECURITY_COMMAND_UNSUPPORTED");
            var signature = owner.DecodeSignature(packet.Command, new(packet.Sign, packet.Token, packet.Extra), true);
            var binding = new MacPrepared(signature, owner._connection, owner.IdentityEpoch, owner.Context.Keystore.Uin);
            var response = await owner.Context.PacketContext.SendMacReportAsync(packet, binding, owner, cancellationToken);
            var result = TongLoginBridge.MacReportResult(response);
            if (result.HostStatus != 0 || result.SsoRetCode != 0)
                throw new MacSecurityHostException(result.HostStatus, result.HostReason, result.SsoRetCode);
            return response.Data.ToArray(); // SSO decoded protocol body, never the encrypted outer frame.
        }
        public async Task<MacReportTransportResult> ExchangeReportAsync(MacSecurityPacket packet, CancellationToken cancellationToken)
        {
            if (packet.Command is not ("trpc.o3.report.Report.SsoReport"
                or "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey"
                or "trpc.o3.ecdh_access.EcdhAccess.SsoSecureAccess") || packet.Body.Length == 0)
                throw new InvalidDataException("TONG_MAC_REPORT_COMMAND_UNSUPPORTED");
            var signature = owner.DecodeSignature(packet.Command, new(packet.Sign, packet.Token, packet.Extra), true);
            var binding = new MacPrepared(signature, owner._connection, owner.IdentityEpoch, owner.Context.Keystore.Uin);
            var response = await owner.Context.PacketContext.SendMacReportAsync(packet, binding, owner, cancellationToken);
            return TongLoginBridge.MacReportResult(response);
        }
    }
    internal async Task DrainReportsAsync(CancellationToken ct)
    {
        await _owner.WaitAsync(ct);
        try
        {
            await SynchronizeAsync(ct);
            // Bounded transport fairness only; all production timing belongs
            // to the SDK. This loop cannot manufacture a report or change due times.
            for (int i = 0; i < 64; i++)
            {
                if (!(await ReadStatusAsync(ct)).ReportReady) break;
                if (!await _sdk.PollReportAsync(Context.ServiceContext.GetNewSequence(), new Transport(this), ct)) break;
            }
        }
        finally { _owner.Release(); }
    }
    private async Task RefreshLoopAsync()
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(10));
        try
        {
            while (await timer.WaitForNextTickAsync(_stop.Token))
            {
                try
                {
                    if (!Context.SocketContext.Connected)
                    {
                        if (!_reconnectOnline || !Context.Config.AutoReconnect || _loginCancellation.IsCancellationRequested) continue;
                        if (!await Context.SocketContext.Connect(_stop.Token)) continue;
                    }
                    await DrainReportsAsync(_stop.Token);
                    await EnsureSecurityAsync(_stop.Token);
                    await DrainReportsAsync(_stop.Token);
                    if (_reconnectOnline)
                    {
                        bool registered;
                        try { registered = (await Context.EventContext.SendEvent<InfoSyncEventResp>(new InfoSyncEventReq())).Message == "register success"; }
                        catch (Exception) when (Context.SocketContext.Connected && !_stop.IsCancellationRequested) { registered = false; }
                        if (!registered)
                        {
                            // Cached QQ tickets may expire independently of SDK tokens.
                            // Only the existing EasyLogin route can renew them; it never
                            // silently falls through to QR/password for Mac.
                            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(_stop.Token);
                            timeout.CancelAfter(TimeSpan.FromMinutes(2));
                            if (!Context.Config.AutoReLogin || Context.Keystore.WLoginSigs.A1.Length == 0
                                || !await Context.Login(timeout.Token))
                                throw new IOException("TONG_MAC_RECONNECT_REGISTER_REJECTED");
                        }
                        Context.IsOnline = true;
                        _reconnectOnline = false;
                        Context.EventInvoker.PostEvent(new BotOnlineEvent(BotOnlineEvent.Reasons.Reconnect));
                    }
                }
                catch (OperationCanceledException) when (_stop.IsCancellationRequested) { break; }
                catch { Context.LogWarning("TongMac", "Security refresh unavailable; required signing remains gated by authenticated owner state"); }
            }
        }
        catch (OperationCanceledException) when (_stop.IsCancellationRequested) { }
    }
    internal void Disconnected()
    {
        _reconnectOnline |= Context.IsOnline;
        Context.IsOnline = false;
    }
    public async Task CloseAsync(CancellationToken ct = default)
    {
        await _stop.CancelAsync();
        Context.PacketContext.RetireMacPending();
        if (_refresh is not null) await _refresh.WaitAsync(ct);
        await _owner.WaitAsync(ct);
        try
        {
            if (_sdk.OutcomeUnknown) await _sdk.ReconcileAsync(ct);
            await _sdk.CloseAsync(ct);
        }
        finally { _owner.Release(); }
    }
    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try { using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(5)); CloseAsync(timeout.Token).GetAwaiter().GetResult(); }
        catch { Context.LogWarning("TongMac", "Owner close was not confirmed; remote state requires reconciliation"); }
        finally { _sdk.Dispose(); }
    }
}

internal sealed record MacPrepared(SsoSecureInfo? Signature, ulong Connection, long IdentityEpoch, long Uin);
