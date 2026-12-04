using System.Collections.Concurrent;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Services;

namespace Lagrange.Core.Internal.Context;

internal partial class PacketContext
{
    private sealed record TongPending(BotSsoPacket Request,ulong Connection,TaskCompletionSource<BotSsoPacket> Response);
    private readonly ConcurrentDictionary<int,TongPending> _tongPending=new();
    private readonly ConcurrentDictionary<(ulong,int),byte> _tongRetired=new();
    private readonly ConcurrentDictionary<int,Task> _tongLate=new();
    internal async Task DrainTongLateAsync()
    {
        RetireTongPending();
        await Task.WhenAll(_tongLate.Values);
    }
    internal void RetireTongPending()
    {
        foreach(var item in _tongPending)
            if(_tongPending.TryRemove(item.Key,out var pending)) { _tongRetired[(pending.Connection,item.Key)]=0; pending.Response.TrySetCanceled(); }
    }

    private async Task<BotSsoPacket> SendTongPacket(BotSsoPacket packet,ServiceAttribute options,TongSignProvider signer)
    {
        if (_tongRetired.Count >= 65536) { _context.SocketContext.Disconnect(); throw new IOException("TONG_RESPONSE_QUARANTINE_RESTART_REQUIRED"); }
        // Own bytes throughout signing and framing, even if the original caller reuses its buffer.
        packet = new BotSsoPacket(packet.Command,packet.Data.ToArray(),packet.Sequence) {
            TongOperation=packet.TongOperation,TongTransportUin=packet.TongTransportUin,
            TongPrepared=packet.TongPrepared,TongDecoder=packet.TongDecoder,TongOriginal=packet };
        var signature=await signer.PreparePacketAsync(packet);
        packet.TongOriginal.TongPrepared=packet.TongPrepared;
        if (signature==null && (packet.TongOperation!=null || signer.IsWhiteListCommand(packet.Command))
            && packet.TongPrepared is not { Verification:true, Signature:null })
            throw new InvalidOperationException("TONG_REQUIRED_SIGNATURE_MISSING");
        ReadOnlyMemory<byte> frame=options.RequestType switch {
            RequestType.D2Auth => _servicePacker.BuildProtocol12(_ssoPacker.BuildProtocol12(packet,signature),options,packet.TongTransportUin),
            RequestType.Simple => _servicePacker.BuildProtocol13(packet,_ssoPacker.BuildProtocol13(packet,signature),options),
            _ => throw new NotSupportedException("TONG_REQUEST_TYPE")
        };
        var pending=new TongPending(packet,packet.TongConnectionGeneration == 0 ? _context.SocketContext.Generation : packet.TongConnectionGeneration,new TaskCompletionSource<BotSsoPacket>(TaskCreationOptions.RunContinuationsAsynchronously));
        if (!_tongPending.TryAdd(packet.Sequence,pending)) throw new InvalidOperationException("TONG_PENDING_SEQUENCE_COLLISION");
        bool dispatched=false;
        try
        {
            int sent=await _context.SocketContext.SendTongFrame(frame,pending.Connection);
            if (sent>0) { dispatched=true; await signer.DispatchedAsync(packet); }
            if (sent!=frame.Length) throw new IOException("TONG_PARTIAL_OR_FAILED_SEND");
            var response=await pending.Response.Task.WaitAsync(signer.RequestTimeout);
            if (response.RetCode!=0 && packet.TongPrepared is not {Report:true}) throw new InvalidOperationException("TONG_SSO_REMOTE_ERROR");
            return response;
        }
        catch
        {
            if (packet.TongPrepared is {Report:true})
            {
                _tongRetired[(pending.Connection,packet.Sequence)]=0;
                _tongPending.TryRemove(packet.Sequence,out _);
                throw;
            }
            if (dispatched)
            {
                await signer.TimedOutAsync(packet);
                // Unknown stays pending. A matching late response may complete it, never retransmit it.
                if (packet.TongPrepared != null) _tongLate[packet.Sequence] = ProcessLateAsync(pending,signer);
                else _tongPending.TryRemove(packet.Sequence,out _);
            }
            else _tongPending.TryRemove(packet.Sequence,out _);
            throw;
        }
    }
    private async Task ProcessLateAsync(TongPending pending,TongSignProvider signer)
    {
        try
        {
            var response=await pending.Response.Task;
            if (response.RetCode==0) await signer.LateResponseAsync(pending.Request,response);
        }
        catch { _context.LogWarning("Tong.sign","Late callback rejected; explicit resolution required"); }
        finally { _tongLate.TryRemove(pending.Request.Sequence,out _); }
    }
    internal void TongDisconnected(ulong connection)
    {
        foreach(var pending in _tongPending.Values)
            if(pending.Connection==connection) pending.Response.TrySetException(new IOException("TONG_CONNECTION_LOST"));
    }
    private bool DispatchTong(BotSsoPacket packet, ulong connection)
    {
        if (!_tongPending.TryGetValue(packet.Sequence,out var pending)) return _tongRetired.ContainsKey((connection,packet.Sequence));
        if (pending.Connection!=connection || pending.Connection!=_context.SocketContext.Generation || pending.Request.Command!=packet.Command)
            return true; // unrelated/stale packet must not satisfy the request
        if (_tongPending.TryRemove(packet.Sequence,out pending)) { _tongRetired[(connection,packet.Sequence)]=0; pending.Response.TrySetResult(packet); }
        return true;
    }
}
