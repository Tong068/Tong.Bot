using System.Reflection;
using System.Text.Json.Nodes;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Interface;
using Tong.Bot.Domain;
using Tong.Bot.Runtime;
using Tong.Bot.Storage;

void Check(bool pass, string name) { if (!pass) throw new Exception(name); Console.WriteLine("PASS " + name); }
var record = new InstanceRecord { Id = "selfcheck", DisplayName = "runtime-check", Profile = Profiles.Linux,
    Device = DeviceFactory.Create(Profiles.Linux), Tickets = new LoginTickets { Uin = 12345, Uid = "u_synthetic",
    Values = InstanceValidation.TicketNames.ToDictionary(x=>x,x=>x.EndsWith("Key") ? new byte[16] : new byte[]{1,2}) } };
var ks = TicketMapper.Restore(record);
var captured = TicketMapper.Capture(record,ks);
Check(captured.Tickets.Values.Count == 17 && captured.Tickets.Values.All(x=>x.Value.SequenceEqual(record.Tickets.Values[x.Key])),"explicit ticket roundtrip");
ks.WLoginSigs.A1[0]=9;
Check(captured.Tickets.Values["A1"][0]==1 && record.Tickets.Values["A1"][0]==1,"snapshot owns ticket buffers");
Check(ks.DeviceName==record.Device.Name && ks.DeviceModel==record.Device.Model,"device name and model independent");
using(var bot=BotFactory.Create(new BotConfig { Protocol=Protocols.Linux, SignProvider=new TongSignProvider("http://127.0.0.1/api/","synthetic",0),AutoReconnect=false },ks,TongSignProvider.Profile54395))
    await bot.QuiesceAsync().WaitAsync(TimeSpan.FromSeconds(2));
Check(true,"idle protocol quiescence completes");
var store = new MemoryStore(record);
var sink = new Sink();
await using var runtime = new RuntimeManager(store,sink,new ClientSettings {DataDirectory="unused",AdminOrigin="http://localhost"});
try { await runtime.StartAsync(record.Id); throw new Exception("accepted missing sign"); } catch(ClientFault e) { Check(e.Code=="sign_not_configured","missing sign fails closed"); }
var status=await runtime.GetStatusAsync(record.Id);
Check(!status.Online && !status.TokenReady && status.State=="error","no simulated online status");
var snapshot=await runtime.SnapshotAsync(record.Id,false);
Check(snapshot.Tickets.Values["A1"][0]==1,"stopped snapshot retains tickets");
await runtime.StopAsync(record.Id,true);
Check((await store.GetAsync(record.Id)).Tickets.Values.Count==0,"logout clears local tickets");
await Task.WhenAll(Enumerable.Range(0,30).Select(_=>runtime.StopAsync(record.Id))).WaitAsync(TimeSpan.FromSeconds(3));
Check(true,"concurrent stopped lifecycle serializes");
// Run the production worker while Stop owns the same lane: cancellation must
// bypass the finalizer's lane wait, instead of Stop and worker waiting forever.
var flags=BindingFlags.Instance|BindingFlags.NonPublic;
var slotType=typeof(RuntimeManager).GetNestedType("Slot",BindingFlags.NonPublic)!;
var runType=typeof(RuntimeManager).GetNestedType("Run",BindingFlags.NonPublic)!;
var slot=Activator.CreateInstance(slotType,true)!;
var run=Activator.CreateInstance(runType,BindingFlags.Instance|BindingFlags.Public|BindingFlags.NonPublic,null,[record],null)!;
slotType.GetField("Current",flags)!.SetValue(slot,run);
var lane=(SemaphoreSlim)slotType.GetField("Gate",flags)!.GetValue(slot)!;
await lane.WaitAsync();
try
{
    var worker=(Task)typeof(RuntimeManager).GetMethod("RunAsync",flags)!.Invoke(runtime,[slot,run])!;
    runType.GetField("Worker",flags)!.SetValue(run,worker);
    await ((Task)typeof(RuntimeManager).GetMethod("StopLockedAsync",flags)!.Invoke(runtime,[record.Id,slot,false])!).WaitAsync(TimeSpan.FromSeconds(3));
    Check(worker.IsCompleted,"stop cancels worker queued on owned lifecycle lane without deadlock");
}
finally { lane.Release(); }
try { await runtime.InvokeAsync(record.Id,"unimplemented",new()); throw new Exception("unknown accepted"); } catch(ClientFault e) { Check(e.Status==501,"unknown action explicit failure"); }
await ReconnectChecks.RunAsync();
Console.WriteLine("PASS runtime offline self-check (no QQ or sign network)");

sealed class MemoryStore(InstanceRecord record): IInstanceStore
{
    private InstanceRecord _record=record;
    public Task<IReadOnlyList<InstanceRecord>> ListAsync(CancellationToken ct=default)=>Task.FromResult<IReadOnlyList<InstanceRecord>>([_record]);
    public Task<InstanceRecord> GetAsync(string id,CancellationToken ct=default)=>Task.FromResult(_record);
    public Task SaveAsync(InstanceRecord record,bool overwrite=true,CancellationToken ct=default) { _record=record; return Task.CompletedTask; }
    public Task DeleteAsync(string id,CancellationToken ct=default)=>Task.CompletedTask;
}
sealed class Sink:IEventSink
{
    public void Qq(QqLog entry) { }
    public void Publish(string kind,string? id,JsonNode data) { }
    public void OneBot(string id,JsonObject data) { }
}
