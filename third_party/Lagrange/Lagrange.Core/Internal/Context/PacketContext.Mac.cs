using System.Collections.Concurrent;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Services;
using Tong.Sign.MacOS;

namespace Lagrange.Core.Internal.Context;

internal partial class PacketContext
{
    private sealed record MacPending(string Command, MacPrepared Binding, TaskCompletionSource<BotSsoPacket> Source);
    private readonly ConcurrentDictionary<int, MacPending> _macPending = new();
    private readonly ConcurrentDictionary<(ulong, int), string> _macRetired = new();

    internal void RetireMacPending(ulong? connection = null)
    {
        foreach (var (sequence, pending) in _macPending)
            if ((connection is null || pending.Binding.Connection == connection) && _macPending.TryRemove(sequence, out _))
                pending.Source.TrySetException(new IOException("TONG_MAC_CONNECTION_OR_IDENTITY_CHANGED_OUTCOME_UNKNOWN"));
    }
    private async Task<BotSsoPacket> SendMacPacket(BotSsoPacket packet, ServiceAttribute options, TongMacSignProvider signer)
    {
        using var ct = CancellationTokenSource.CreateLinkedTokenSource(signer.Lifetime, signer.LoginCancellation);
        var owned = new BotSsoPacket(packet.Command, packet.Data.ToArray(), packet.Sequence) { TongOperation = packet.TongOperation };
        var binding = await signer.PrepareAsync(owned, ct.Token);
        return await SendMacFrameAsync(owned, options, binding, signer, ct.Token);
    }
    internal Task<BotSsoPacket> SendMacSecurityAsync(MacSecurityPacket packet, MacPrepared binding, TongMacSignProvider signer, CancellationToken ct)
    {
        var owned = new BotSsoPacket(packet.Command, packet.Body.ToArray(), packet.Sequence);
        return SendMacFrameAsync(owned, new ServiceAttribute(packet.Command, RequestType.D2Auth,
            _keystore.WLoginSigs.D2.Length == 0 ? EncryptType.EncryptEmpty : EncryptType.EncryptD2Key), binding, signer, ct);
    }
    internal Task<BotSsoPacket> SendMacReportAsync(MacSecurityPacket packet, MacPrepared binding, TongMacSignProvider signer, CancellationToken ct)
    {
        var owned = new BotSsoPacket(packet.Command, packet.Body.ToArray(), packet.Sequence);
        return SendMacFrameAsync(owned, new ServiceAttribute(packet.Command, RequestType.D2Auth,
            _keystore.WLoginSigs.D2.Length == 0 ? EncryptType.EncryptEmpty : EncryptType.EncryptD2Key), binding, signer, ct, true);
    }
    private async Task<BotSsoPacket> SendMacFrameAsync(BotSsoPacket packet, ServiceAttribute options, MacPrepared binding,
        TongMacSignProvider signer, CancellationToken ct, bool report = false)
    {
        ct.ThrowIfCancellationRequested();
        // Bound quarantine storage. Sequence numbers never repeat; a new socket
        // generation safely retires all of these records before accepting more.
        if (_macRetired.Count >= 65536)
        {
            _context.SocketContext.Disconnect();
            throw new IOException("TONG_MAC_RESPONSE_QUARANTINE_RECONNECT_REQUIRED");
        }
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(signer.RequestTimeout);
        packet.TongTransportUin = binding.Uin;
        ReadOnlyMemory<byte> frame = options.RequestType switch
        {
            RequestType.D2Auth => _servicePacker.BuildProtocol12(_ssoPacker.BuildProtocol12(packet, binding.Signature), options, binding.Uin),
            RequestType.Simple => _servicePacker.BuildProtocol13(packet, _ssoPacker.BuildProtocol13(packet, binding.Signature), options),
            _ => throw new NotSupportedException("TONG_MAC_REQUEST_TYPE")
        };
        var pending = new MacPending(packet.Command, binding, new(TaskCreationOptions.RunContinuationsAsynchronously));
        if (!_macPending.TryAdd(packet.Sequence, pending)) throw new InvalidOperationException("TONG_MAC_SEQUENCE_COLLISION");
        string phase = report ? "security_or_report_send" : packet.TongOperation is not null ? "login_send" : "business_send";
        try
        {
            int sent = await _context.SocketContext.SendTongFrame(frame, binding.Connection,
                () => signer.IdentityEpoch == binding.IdentityEpoch && _keystore.Uin == binding.Uin, deadline.Token);
            if (sent != frame.Length) throw new IOException("TONG_MAC_SEND_OUTCOME_UNKNOWN");
            phase = report ? "security_or_report_response" : packet.TongOperation is not null ? "login_response" : "business_response";
            var response = await pending.Source.Task.WaitAsync(deadline.Token);
            if (!report && response.RetCode != 0) throw new IOException("TONG_MAC_SSO_REJECTED");
            return response;
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested && deadline.IsCancellationRequested)
        {
            Diagnostic("TONG_MAC_TRANSPORT_TIMEOUT_OUTCOME_UNKNOWN");
            throw new TimeoutException("TONG_MAC_TRANSPORT_TIMEOUT_OUTCOME_UNKNOWN");
        }
        catch (Exception e)
        {
            string code = e.Message;
            if (code.Length is 0 or > 100 || !code.All(c => c is >= 'A' and <= 'Z' or >= '0' and <= '9' or '_')) code = "QQ_TRANSPORT_FAILURE";
            Diagnostic(code);
            throw;
        }
        finally
        {
            // Transport timeout/cancel never completes the SDK handle. Old replies
            // are quarantined until its owner resets/expires the query.
            _macRetired[(binding.Connection, packet.Sequence)] = packet.Command;
            _macPending.TryRemove(packet.Sequence, out _);
        }
        void Diagnostic(string code) => _context.EventInvoker.PostEvent(new Lagrange.Core.Events.EventArgs.BotTransportDiagnosticEvent(
            code,phase,binding.Connection,_context.SocketContext.Generation,_context.IsConnected,
            signer.IdentityEpoch == binding.IdentityEpoch,_keystore.Uin == binding.Uin,deadline.IsCancellationRequested));
    }
    private bool DispatchMac(BotSsoPacket packet, ulong connection)
    {
        if (_macPending.TryGetValue(packet.Sequence, out var p))
        {
            if (p.Command == packet.Command && p.Binding.Connection == connection
                && SignProvider is TongMacSignProvider signer && p.Binding.IdentityEpoch == signer.IdentityEpoch
                && p.Binding.Uin == _keystore.Uin
                && ((ICollection<KeyValuePair<int, MacPending>>)_macPending).Remove(new(packet.Sequence, p)))
            {
                _macRetired[(connection, packet.Sequence)] = packet.Command;
                p.Source.TrySetResult(packet);
            }
            return true;
        }
        return _macRetired.ContainsKey((connection, packet.Sequence));
    }
    internal void MacConnectionChanged()
    {
        RetireMacPending();
        _macRetired.Clear(); // generation filter rejects every reply from retired sockets
    }
}
