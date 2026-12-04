using System.Net.Sockets;
using System.Runtime.CompilerServices;
using Lagrange.Core.Utility.Extension;

namespace Lagrange.Core.Internal.Network;

internal abstract partial class ClientListener : IClientListener
{
    /// <summary>
    /// Socket connected
    /// </summary>
    public bool Connected => Session?.Socket.Connected ?? false;

    public abstract uint HeaderSize { get; }

    protected SocketSession? Session;
    private long _connectionSerial;
    public ulong ConnectionGeneration => Session?.Generation ?? 0;

    /// <summary>
    /// Construct a tcp client
    /// </summary>
    protected ClientListener() { }

    private async Task<bool> InternalConnectAsync(SocketSession session, string uri, ushort port, CancellationToken ct)
    {
        try
        {
            await session.Socket.ConnectAsync(uri, port, ct);
            session.Generation = checked((ulong)Interlocked.Increment(ref _connectionSerial));
            _ = ReceiveLoop(session);
            return true;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { RemoveSession(session); throw; }
        catch (Exception e)
        {
            RemoveSession(session);
            OnSocketError(e);
            return false;
        }
    }

    /// <summary>
    /// Connect to the server
    /// </summary>
    public Task<bool> Connect(string uri, CancellationToken ct = default)
    {
        bool isIPv6 = uri.Contains("::");
        ushort port = (ushort)(isIPv6 ? 14000 : 8080);
        
        SocketSession? previousSession = Session, createdSession = null;
        if (previousSession != null || // The client has been connected
            Interlocked.CompareExchange(ref Session, createdSession = new SocketSession(isIPv6), null) != null) // Another connect request before this request
        {
            createdSession?.Dispose();
            return Task.FromResult(false);
        }

        return InternalConnectAsync(createdSession, uri, port, ct);
    }
    
    public Task<bool> Connect(string uri, ushort port, CancellationToken ct = default)
    {
        SocketSession? previousSession = Session, createdSession = null;
        if (previousSession != null || // The client has been connected
            Interlocked.CompareExchange(ref Session, createdSession = new SocketSession(), null) != null) // Another connect request before this request
        {
            createdSession?.Dispose();
            return Task.FromResult(false);
        }

        return InternalConnectAsync(createdSession, uri, port, ct);
    }

    /// <summary>
    /// Disconnect
    /// </summary>
    /// <returns></returns>
    public void Disconnect()
    {
        if (Session is { } session) RemoveSession(session);
    }

    /// <summary>
    /// Send data
    /// </summary>
    /// <param name="buffer"></param>
    /// <param name="timeout"></param>
    /// <returns></returns>
    public async ValueTask<int> Send(ReadOnlyMemory<byte> buffer, SocketFlags flags = SocketFlags.None, int timeout = -1, CancellationToken cancellationToken = default)
    {
        try
        {
            var session = Session; // Send the data
            if (session == null) return -1;

            CancellationTokenSource? userCts;
            CancellationTokenSource? linkedCts;
            CancellationToken token;
            if (timeout == -1 && !cancellationToken.CanBeCanceled)
            {
                userCts = null;
                linkedCts = null;
                token = session.Token;
            }
            else
            {
                userCts = timeout == -1 ? null : new CancellationTokenSource(timeout);
                linkedCts = CancellationTokenSource.CreateLinkedTokenSource(session.Token, cancellationToken, userCts?.Token ?? default);
                token = linkedCts.Token;
            }
            
            try
            {
                return await session.Socket.SendAsync(buffer, flags, token);
            }
            finally
            {
                userCts?.Dispose();
                linkedCts?.Dispose();
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { throw; }
        catch (Exception e)
        {
            OnSocketError(e, buffer);
            return -1;
        }
    }

    /// <summary>
    /// Receive the data
    /// </summary>
    private async Task ReceiveLoop(SocketSession session, CancellationToken token = default)
    {
        try
        {
            await Task.CompletedTask.ForceAsync();
            var socket = session.Socket;
            byte[] buffer = new byte[Math.Max(HeaderSize, 2048)];
            int headerSize = (int)HeaderSize;
            while (true)
            {
                await socket.ReceiveFullyAsync(buffer.AsMemory(0, headerSize), token);
                int packetLength = (int)GetPacketLength(buffer.AsSpan(0, headerSize));
                if (packetLength > 1024 * 1024 * 64) // limit to 64MiB
                {
                    throw new InvalidDataException($"PackageLength was too long({packetLength}).");
                }
                if (packetLength > buffer.Length)
                {
                    byte[] newBuffer = new byte[packetLength];
                    Unsafe.CopyBlock(ref newBuffer[0], ref buffer[0], (uint)headerSize);
                    buffer = newBuffer;
                }
                await socket.ReceiveFullyAsync(buffer.AsMemory(headerSize, packetLength - headerSize), token);
                
                try
                {
                    var packet = new byte[packetLength];
                    buffer.AsSpan(0, packetLength).CopyTo(packet);
                    OnRecvPacket(packet, session.Generation);
                }
                catch (Exception e)
                {
                    OnSocketError(e, buffer.AsMemory(0, packetLength));
                    throw;
                }
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {

        }
        catch (SocketException e) when (e.SocketErrorCode == SocketError.OperationAborted)
        {

        }
        catch (Exception e)
        {
            OnSocketError(e);
        }
        finally
        {
            RemoveSession(session);
        }
    }

    private void RemoveSession(SocketSession session)
    {
        if (Interlocked.CompareExchange(ref Session, null, session) == session)
        {
            session.Dispose();
            OnDisconnect();
        }
    }

    public abstract uint GetPacketLength(ReadOnlySpan<byte> header);

    public abstract void OnRecvPacket(ReadOnlySpan<byte> packet);
    public virtual void OnRecvPacket(ReadOnlySpan<byte> packet, ulong generation) => OnRecvPacket(packet);

    public abstract void OnDisconnect();

    public abstract void OnSocketError(Exception e, ReadOnlyMemory<byte> data = default);
}
