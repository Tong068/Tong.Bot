using System.Buffers.Binary;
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
using Lagrange.Core.Internal.Network;
using Lagrange.Core.Internal.Packets.Struct;
using Lagrange.Core.Services;

static void Check(bool value,string message) { if(!value) throw new Exception(message); }
static async Task Fails(Func<Task> f,string contains)
{
    try { await f(); } catch(Exception e) when(e.ToString().Contains(contains,StringComparison.Ordinal)) { return; }
    throw new Exception("Expected failure: "+contains);
}
static async Task WaitFor(Func<bool> condition)
{
    using var timeout=new CancellationTokenSource(TimeSpan.FromSeconds(3));
    while(!condition()) await Task.Delay(10,timeout.Token);
}
int count=0;
if (args.Length != 0) throw new ArgumentException("Offline suite accepts no URLs, tokens or live-test flags.");
_ = Task.Run(async () =>
{
    await Task.Delay(TimeSpan.FromSeconds(90));
    Console.Error.WriteLine("FAIL offline suite exceeded its 90-second deadline");
    Environment.Exit(2);
});
count += await MacIntegrationChecks.RunAsync();
count += await EasyLoginChecks.RunAsync();
var http=new FakeHttp();
var provider=new TongSignProvider("http://127.0.0.1:18080/api/","synthetic-access-token",123456789,http);
using var context=BotFactory.Create(new BotConfig {Protocol=Protocols.Linux,SignProvider=provider,AutoReconnect=false,AutoReLogin=false,GetOptimumServer=false},TongSignProvider.Profile54395);
provider.ValidateProfile();
await provider.StartLoginAsync(true);
typeof(SocketContext).GetProperty("Generation",BindingFlags.Instance|BindingFlags.NonPublic)!.SetValue(context.SocketContext,1UL);
await provider.ConnectedAsync(1);
var body=new byte[] {0,255,1,2,3};
var packet=new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoKeyExchange",body,11);
TongLoginBridge.Bind(context,new KeyExchangeEventReq(),packet);
Check(packet.TongOperation=="key_exchange","Explicit event binding");
var sign=await provider.PreparePacketAsync(packet);
Check(sign!.SecSign!.Length==48 && sign.SecToken!.Length==0,"Cold signature");
Check(http.Signs==1 && http.LastSign!["body"]!.GetValue<string>()=="00ff010203","Exact signing body");
Check(!http.Actions.Contains("dispatched"),"HTTP signing is not dispatch"); count++;
var fetch=new BotSsoPacket("wtlogin.trans_emp",body,12); TongLoginBridge.Bind(context,new TransEmp31EventReq(null),fetch);
var poll=new BotSsoPacket("wtlogin.trans_emp",body,13); TongLoginBridge.Bind(context,new TransEmp12EventReq(),poll);
Check(fetch.TongOperation=="qr_fetch" && poll.TongOperation=="qr_poll","QR operation distinction");
var continuation=new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoNTLoginPasswordLogin",body,14);
TongLoginBridge.Bind(context,new PasswordLoginEventReq("synthetic",("proof","rand","sid")),continuation);
Check(continuation.TongOperation=="captcha_continue","Captcha operation distinction"); count++;

http.FailSign=true;
await Fails(()=>context.PacketContext.SendPacket(new BotSsoPacket("MessageSvc.PbSendMsg",body,15),new ServiceAttribute("MessageSvc.PbSendMsg")).AsTask(),"SIGN_TEST_FAILURE");
Check(!http.Actions.Contains("dispatched"),"Failure never becomes unsigned send"); http.FailSign=false; count++;
await Fails(()=>provider.GetSecSign(123456789,"wtlogin.trans_emp",1,body),"EXPLICIT_PACKET_BINDING");
await Fails(()=>provider.PreparePacketAsync(new BotSsoPacket("wtlogin.trans_emp",body,16)),"LOGIN_OPERATION_REQUIRED"); count++;

// Real SsoPacker outgoing bytes: no compression/re-encoding after the signing layer.
var packer=new SsoPacker(context);
var binary=packer.BuildProtocol12(packet,sign); byte[] encoded=binary.ToArray(); binary.Dispose();
int head=BinaryPrimitives.ReadInt32BigEndian(encoded);
int length=BinaryPrimitives.ReadInt32BigEndian(encoded.AsSpan(head));
Check(length==body.Length+4 && encoded.AsSpan(head+4).SequenceEqual(body),"Protocol12 exact signed byte layer"); count++;

// Loopback socket sends a prepared security request through the actual PacketContext.
// No QQ host is contacted. Its bounded timeout must produce dispatched then Unknown, with no recursive sign.
using var listener=new TcpListener(IPAddress.Loopback,0); listener.Start();
var accept=listener.AcceptTcpClientAsync();
var client=(ClientListener)typeof(SocketContext).GetField("_client",BindingFlags.Instance|BindingFlags.NonPublic)!.GetValue(context.SocketContext)!;
Check(await client.Connect("127.0.0.1",checked((ushort)((IPEndPoint)listener.LocalEndpoint).Port)),"Loopback connect");
using var remote=await accept;
provider.RequestTimeout=TimeSpan.FromMilliseconds(120);
int previousSigns=http.Signs;
var securityBinding=new JsonObject { ["connection_generation"]=1UL,["seq"]=101,["transport_uin"]=123456789L,["command"]="trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey" };
var security=new BotSsoPacket("trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey",body,101) {TongPrepared=new TongPrepared("security-test",securityBinding,sign,true,false)};
await Fails(()=>context.PacketContext.SendPacket(security,new ServiceAttribute(security.Command,RequestType.D2Auth,EncryptType.NoEncrypt)).AsTask(),"TimeoutException");
Check(http.Signs==previousSigns && http.Actions.TakeLast(2).SequenceEqual(new[]{"dispatched","timed_out"}),"Prepared security bypass and dispatch order");
byte[] received=new byte[8192]; int read=await remote.GetStream().ReadAsync(received);
Check(read>0 && received.AsSpan(0,read).EndsWith(body),"Prepared body sent unchanged"); count++;
var dispatch=typeof(PacketContext).GetMethod("DispatchTong",BindingFlags.Instance|BindingFlags.NonPublic)!;
dispatch.Invoke(context.PacketContext,[new BotSsoPacket(security.Command,body,101),2UL]);
dispatch.Invoke(context.PacketContext,[new BotSsoPacket("wrong.command",body,101),1UL]);
Check(!http.Actions.Contains("complete_security"),"Old connection/wrong command rejected");
dispatch.Invoke(context.PacketContext,[new BotSsoPacket(security.Command,body,101),1UL]);
await WaitFor(()=>http.Actions.Contains("complete_security")); count++;

// Explicit verification bridge reaches the same actual transport, including policy-selected null.
foreach(string policy in new[]{"fixed_list","required"})
{
    int before=http.Signs;
    var callerBytes=body.ToArray();
    var sms=new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoNTLoginGetSms",callerBytes);
    int dispatchedBefore=http.Actions.Count(v=>v=="verification_dispatched");
    var sending=provider.SendVerificationAsync("send_sms",policy,sms,
        response=>Task.FromResult(new JsonObject{["kind"]="sms_sent"}),EncryptType.NoEncrypt);
    await WaitFor(()=>http.Actions.Count(v=>v=="verification_dispatched")>dispatchedBefore);
    callerBytes[0]=99; // Mutating the original caller buffer must not alter prepared/sent bytes.
    dispatch.Invoke(context.PacketContext,[new BotSsoPacket(sms.Command,body,sms.Sequence),1UL]);
    await sending;
    Check(http.Signs==before,"Verification must not recurse into ordinary signing");
    Check(http.Actions.Last()=="complete_verification","Verification completion mapping");
    int size=await remote.GetStream().ReadAsync(received);
    Check(size>0 && received.AsSpan(0,size).EndsWith(body),"Verification immutable bytes received");
    count++;
}
{
    var sms=new BotSsoPacket("trpc.login.ecdh.EcdhService.SsoNTLoginCheckSms",body);
    int before=http.Actions.Count(v=>v=="verification_dispatched");
    var pending=provider.SendVerificationAsync("check_sms","required",sms,
        _=>throw new InvalidDataException("synthetic decoder rejected response"),EncryptType.NoEncrypt);
    await WaitFor(()=>http.Actions.Count(v=>v=="verification_dispatched")>before);
    dispatch.Invoke(context.PacketContext,[new BotSsoPacket(sms.Command,body,sms.Sequence),1UL]);
    await Fails(()=>pending,"synthetic decoder rejected response");
    Check(http.Actions.Last()=="verification_timed_out","Decoder failure preserves Unknown");
    count++;
}

// Malformed required signatures cannot turn into null.
await Fails(()=>Task.FromResult(TongSignProvider.DecodeSignature(new JsonObject{["sec_sign"]="",["sec_token"]="",["sec_extra"]="01"})),"SIGNATURE_INVALID"); count++;
using(var wrong=BotFactory.Create(new BotConfig {Protocol=Protocols.Linux,AutoReconnect=false,AutoReLogin=false,GetOptimumServer=false,SignProvider=new TongSignProvider("http://localhost/api/","synthetic",1,new FakeHttp())}))
    await Fails(()=>Task.Run(()=>((TongSignProvider)wrong.Config.SignProvider!).ValidateProfile()),"PROFILE_MISMATCH"); count++;

await provider.CloseAsync();
Console.WriteLine($"PASS {count} adapter/contract checks (synthetic and loopback only)");
await SignContractChecks.RunAsync();

sealed class FakeHttp:HttpMessageHandler
{
    public System.Collections.Concurrent.ConcurrentQueue<string> Actions {get;}=new();
    public int Signs {get;private set;}
    public bool FailSign {get;set;}
    public JsonObject? LastSign {get;private set;}
    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req,CancellationToken ct)
    {
        JsonObject value=new();
        string path=req.RequestUri!.AbsolutePath;
        if(req.Method==HttpMethod.Get) value=new(){["security"]="DisabledForShortUin",["generation"]=1};
        else
        {
            var body=JsonNode.Parse(await req.Content!.ReadAsStringAsync(ct))!.AsObject();
            if(path.EndsWith("/contexts",StringComparison.Ordinal)) value=new(){["context_id"]="synthetic-owner",["generation"]=1};
            else if(path.EndsWith("sec-sign",StringComparison.Ordinal))
            {
                Signs++;LastSign=body;
                if(FailSign) return new HttpResponseMessage(HttpStatusCode.Conflict){Content=new StringContent("{\"code\":2409,\"message\":\"SIGN_TEST_FAILURE\",\"value\":null}")};
                value=new(){["sec_sign"]=new string('a',96),["sec_token"]="",["sec_extra"]="1201ff"};
            }
            else {
                var action=body["action"]!.AsObject();string op=action["op"]!.GetValue<string>();Actions.Enqueue(op);
                if(op=="prepare_verification") value=new(){["verification_id"]=Guid.NewGuid().ToString(),["body"]=action["body"]!.DeepClone(),
                    ["command"]=action["binding"]!["command"]!.DeepClone(),["signature"]=action["policy"]!.GetValue<string>()=="required"
                        ? new JsonObject{["sec_sign"]=new string('a',96),["sec_token"]="",["sec_extra"]="1201ff"}:null};
                else value=op.StartsWith("bind_",StringComparison.Ordinal)?new(){["request_id"]=Guid.NewGuid().ToString()}:new(){["generation"]=1};
            }
        }
        return new HttpResponseMessage(HttpStatusCode.OK){Content=new StringContent(new JsonObject{["code"]=0,["message"]="OK",["value"]=value}.ToJsonString())};
    }
}
