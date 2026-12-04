using System.Buffers.Binary;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using Lagrange.Core.Common;
using Lagrange.Core.Internal.Network;

namespace Lagrange.Core.Internal.Context;

internal class SocketContext : IClientListener, IDisposable
{
    private const string Tag = nameof(SocketContext);
    
    public uint HeaderSize => 4;
    
    public bool Connected => _client.Connected;
    internal ulong Generation { get; private set; }
    private readonly SemaphoreSlim _tongSend = new(1, 1);
    internal async Task<int> SendTongFrame(ReadOnlyMemory<byte> bytes, ulong generation, Func<bool>? bindingValid = null, CancellationToken ct = default)
    {
        await _tongSend.WaitAsync(ct);
        int sent = 0;
        try
        {
            ct.ThrowIfCancellationRequested();
            if (!Connected) throw new IOException("TONG_SOCKET_DISCONNECTED_BEFORE_SEND");
            if (Generation != generation) throw new IOException("TONG_CONNECTION_GENERATION_CHANGED_BEFORE_SEND");
            if (bindingValid?.Invoke() == false) throw new IOException("TONG_PACKET_BINDING_CHANGED_BEFORE_SEND");
            while (sent < bytes.Length)
            {
                if (!Connected || Generation != generation || bindingValid?.Invoke() == false)
                { Disconnect(); throw new IOException("TONG_CONNECTION_CHANGED_OUTCOME_UNKNOWN"); }
                int n;
                try { n = await _client.Send(bytes[sent..], cancellationToken: ct); }
                catch (OperationCanceledException) { Disconnect(); throw; }
                catch { Disconnect(); return sent; }
                if (n <= 0) { Disconnect(); return sent; }
                sent += n;
            }
            return sent;
        }
        finally { _tongSend.Release(); }
    }
    
    private readonly ClientListener _client;
    
    private readonly BotConfig _config;
    
    private readonly BotContext _context;
    
    public SocketContext(BotContext context)
    {
        _client = new CallbackClientListener(this);
        _config = context.Config;
        _context = context;
    }

    public uint GetPacketLength(ReadOnlySpan<byte> header) => BinaryPrimitives.ReadUInt32BigEndian(header);

    public void OnRecvPacket(ReadOnlySpan<byte> packet) => _context.PacketContext.DispatchPacket(packet);
    public void OnRecvPacket(ReadOnlySpan<byte> packet, ulong generation) => _context.PacketContext.DispatchPacket(packet, generation);

    public void OnDisconnect()
    {
        if (_config.SignProvider is TongSignProvider) _context.PacketContext.TongDisconnected(Generation);
        if (_config.SignProvider is TongMacSignProvider mac)
        {
            _context.PacketContext.RetireMacPending(Generation);
            mac.Disconnected();
        }
    }

    public void OnSocketError(Exception e, ReadOnlyMemory<byte> data)
    {
        string code = e switch {
            SocketException s => "QQ_SOCKET_" + s.SocketErrorCode.ToString().ToUpperInvariant(),
            OperationCanceledException => "QQ_SOCKET_CANCELLED",
            ObjectDisposedException => "QQ_SOCKET_DISPOSED",
            EndOfStreamException => "QQ_SOCKET_REMOTE_CLOSED",
            InvalidDataException => "QQ_SOCKET_INVALID_FRAME",
            _ => "QQ_SOCKET_RECEIVE_FAILED"
        };
        _context.EventInvoker.PostEvent(new Lagrange.Core.Events.EventArgs.BotTransportDiagnosticEvent(
            code,"socket",Generation,Generation,Connected,true,true,false));
    }
    
    public async Task<bool> Connect(CancellationToken ct = default)
    {
        if (_client.Connected) return true;
        
        var servers = await ResolveDns(ct);
        if (_config.GetOptimumServer) await SortServers(servers, ct);
        bool connected = await _client.Connect(servers[0], ct);
        
        if (connected)
        {
            Generation = _client.ConnectionGeneration;
            if (_config.SignProvider is TongMacSignProvider) _context.PacketContext.MacConnectionChanged();
            if (_config.SignProvider is TongSignProvider tong)
            {
                try { await tong.ConnectedAsync(Generation); }
                catch { Disconnect(); throw; }
            }
            _context.LogInfo(Tag, "Connected to the server {0}", servers[0]);
        }
        else _context.LogError(Tag, "Failed to connect to the server {0}", null,servers[0]);
        
        return connected;
    }
    
    public void Disconnect() => _client.Disconnect();
    
    public ValueTask<int> Send(ReadOnlyMemory<byte> packet) => _client.Send(packet);
    
    private async Task SortServers(string[] servers, CancellationToken ct)
    {
        using var ping = new Ping();
        var sorted = new List<(long, string)>(servers.Length);
        
        foreach (var server in servers)
        {
            var latency = await ping.SendPingAsync(server, 1000).WaitAsync(ct);
            if (latency.Status == IPStatus.Success)
            {
                sorted.Add((latency.RoundtripTime, server));
                _context.LogDebug(Tag, "Server: {0} Latency: {1}ms", server, latency.RoundtripTime);
            }
        }
        
        sorted.Sort((a, b) => a.Item1.CompareTo(b.Item1));
        for (int i = 0; i < sorted.Count; i++) servers[i] = sorted[i].Item2;
    }
    
    private async Task<string[]> ResolveDns(CancellationToken ct)
    {
        string host = _config.UseIPv6Network ? "msfwifiv6.3g.qq.com" : "msfwifi.3g.qq.com";
        var entry = await Dns.GetHostEntryAsync(host, _config.UseIPv6Network ? AddressFamily.InterNetworkV6 : AddressFamily.InterNetwork, ct);
        var result = new string[entry.AddressList.Length];

        for (int i = 0; i < entry.AddressList.Length; i++) result[i] = entry.AddressList[i].ToString();

        return result;
    }
    
    public void Dispose()
    {
        _client.Disconnect();
    }
}
