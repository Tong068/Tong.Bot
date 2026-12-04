using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Events.EventArgs;
using Lagrange.Core.Internal.Context;
using Lagrange.Core.Internal.Logic;
using Lagrange.Core.Internal.Network;
using Tong.Bot.Runtime;

internal static class ReconnectChecks
{
    private const BindingFlags Hidden=BindingFlags.Instance|BindingFlags.NonPublic;
    private static void Check(bool condition,string text)
    { if(!condition) throw new Exception(text); Console.WriteLine("PASS "+text); }
    internal static async Task RunAsync()
    {
        var classify=typeof(RuntimeManager).GetMethod("IsReconnectable",BindingFlags.Static|BindingFlags.NonPublic)!;
        Check((bool)classify.Invoke(null,[new IOException("TONG_SOCKET_DISCONNECTED_BEFORE_SEND")])!,"restoring transport failure eligible for bounded reconnect");
        Check(!(bool)classify.Invoke(null,[new IOException("TONG_MAC_DEVICE_IDENTITY_MISMATCH")])! &&
            !(bool)classify.Invoke(null,[new IOException("TONG_HTTP_OUTCOME_UNKNOWN")])!,"identity and unknown HTTP failures not retried");
        using var http=new IdleSign();
        using var bot=BotFactory.Create(new BotConfig { Protocol=Protocols.Linux,SignProvider=new TongSignProvider("http://127.0.0.1/api/","synthetic",0,http),AutoReconnect=false },TongSignProvider.Profile54395);
        var diagnostics=new ConcurrentQueue<BotTransportDiagnosticEvent>();
        bot.EventInvoker.RegisterEvent<BotTransportDiagnosticEvent>((_,e)=>{diagnostics.Enqueue(e);});
        using var first=await Connect(bot);
        ulong firstGeneration=bot.ConnectionGeneration;
        var sendLane=(SemaphoreSlim)typeof(SocketContext).GetField("_tongSend",Hidden)!.GetValue(bot.SocketContext)!;
        var pendingField=typeof(PacketContext).GetField("_tongPending",Hidden)!;
        var pending=pendingField.GetValue(bot.PacketContext)!;
        await sendLane.WaitAsync();
        TcpClient? second=null;
        try
        {
            // A heartbeat captures its old generation, then waits before writing any bytes.
            var logic=bot.EventContext.GetLogic<WtExchangeLogic>();
            typeof(WtExchangeLogic).GetMethod("OnHeartBeat",Hidden)!.Invoke(logic,[null]);
            await Until(()=> (int)pending.GetType().GetProperty("Count")!.GetValue(pending)! == 1);
            bot.SocketContext.Disconnect();
            second=await Connect(bot);
            Check(bot.ConnectionGeneration>firstGeneration,"new QQ socket has strictly newer generation");
        }
        finally { sendLane.Release(); }
        using(second)
        {
            await Until(()=>diagnostics.Any(x=>x.Code=="QQ_ALIVE_FAILED"));
            Check(bot.IsConnected,"late heartbeat failure does not disconnect replacement socket");
            Check(!second!.GetStream().DataAvailable,"old heartbeat never sent on replacement socket");
            var bytes=new byte[]{1,2,3};
            int count=await bot.SocketContext.SendTongFrame(bytes,bot.ConnectionGeneration);
            var received=new byte[3]; await second.GetStream().ReadExactlyAsync(received);
            Check(count==3 && received.SequenceEqual(bytes),"replacement socket still sends current bound bytes");
        }
        await bot.QuiesceAsync().WaitAsync(TimeSpan.FromSeconds(3));
    }
    private static async Task<TcpClient> Connect(BotContext bot)
    {
        using var listener=new TcpListener(IPAddress.Loopback,0); listener.Start();
        var accept=listener.AcceptTcpClientAsync();
        var client=(ClientListener)typeof(SocketContext).GetField("_client",Hidden)!.GetValue(bot.SocketContext)!;
        if(!await client.Connect("127.0.0.1",(ushort)((IPEndPoint)listener.LocalEndpoint).Port)) throw new Exception("loopback connect");
        typeof(SocketContext).GetProperty("Generation",Hidden)!.SetValue(bot.SocketContext,client.ConnectionGeneration);
        return await accept;
    }
    private static async Task Until(Func<bool> condition)
    { using var timeout=new CancellationTokenSource(TimeSpan.FromSeconds(3)); while(!condition()) await Task.Delay(10,timeout.Token); }
    private sealed class IdleSign:HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request,CancellationToken ct)
            => Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content=new StringContent(new JsonObject {
                ["code"]=0,["value"]=new JsonObject{["generation"]=1,["security"]="DisabledForShortUin"} }.ToJsonString()) });
    }
}
