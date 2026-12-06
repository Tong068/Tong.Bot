// Runs only packet builders. No sockets, signer, credentials or persisted accounts.
using System.Reflection;
using System.Text.Json;
using Lagrange.Core;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Internal.Packets.Struct;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Services;
using Lagrange.Core.Utility.Cryptography;

var ks = BotKeystore.CreateEmpty();
ks.Guid = Convert.FromHexString("00112233445566778899aabbccddeeff");
ks.DeviceName = "Synthetic";
ks.WLoginSigs.RandomKey = Enumerable.Repeat((byte)9, 16).ToArray();
ks.WLoginSigs.A1 = "synthetic-A1"u8.ToArray();
ks.WLoginSigs.TgtgtKey = Enumerable.Repeat((byte)7, 16).ToArray();
ks.State.QrSig = "synthetic-qr-signature"u8.ToArray();
var secret = new byte[28]; secret[3] = 24; secret.AsSpan(4).Fill(1);
typeof(BotKeystore).GetField("<Secp192K1>k__BackingField", BindingFlags.Instance | BindingFlags.NonPublic)!
    .SetValue(ks, new EcdhProvider(EllipticCurve.Secp192K1, secret));
using var bot = BotFactory.Create(new BotConfig { Protocol = Protocols.MacOs, AutoReconnect = false, AutoReLogin = false, GetOptimumServer = false }, ks, TongMacProfile.AppInfo);
var wt = new WtLogin(bot);
var shared = (byte[])typeof(WtLogin).GetField("_shareKey", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(wt)!;
var vectors = new SortedDictionary<string, string>();
void Add(string name, ReadOnlySpan<byte> data) => vectors[name] = Convert.ToHexString(data).ToLowerInvariant();
Add("ecdh_public", ks.Secp192K1.PackPublic(true)); Add("ecdh_shared", shared);
var qr = wt.BuildTransEmp31(null).ToArray();
var poll = wt.BuildTransEmp12().ToArray();
Add("qr", qr); Add("poll", poll);
ks.Uin = 12345678;
var ownedQr = wt.BuildTransEmp31(null).ToArray(); Add("qr_owned", ownedQr);
var ownedPoll = wt.BuildTransEmp12().ToArray(); Add("poll_owned", ownedPoll);
Add("qr_device", wt.BuildTransEmp31("synthetic-device-challenge"u8.ToArray()).Span);
ks.State.KeyExchangeSession = ("synthetic-session-ticket"u8.ToArray(), Enumerable.Repeat((byte)9, 32).ToArray());
var (devicePacket, _) = await bot.ServiceContext.Resolve(new UnusualEasyLoginEventReq("synthetic-device-proof"u8.ToArray()));
Add("device_login", devicePacket.Data.Span);
var a1 = wt.BuildOicq09().ToArray(); Add("a1", a1);
// Deliberately validate these offsets against the reference's actual bytes.
foreach (var packet in new[] { qr, poll, ownedQr, ownedPoll, a1 })
{
    if (packet[22] != 0x33 || packet[23] != 0x74 || packet[28] != 1 || packet[29] != 1)
        throw new Exception("Unexpected reference OICQ layout");
    _ = TeaProvider.Decrypt(packet.AsSpan(75, packet.Length - 76), shared);
}
var raw = new byte[96]; raw[87] = 1; raw[95] = 2;
var sign = new byte[96]; byte previous = 0;
for (int left = 47; left >= 0; left--)
{
    sign[left] = (byte)(raw[left] ^ previous); previous = sign[left];
    int right = 95 - left; sign[right] = (byte)(raw[right] ^ previous); previous = sign[right];
}
var signature = new SsoSecureInfo { SecSign = sign, SecToken = [0xaa, 0xbb], SecExtra = [0x12, 1, 0x66] };
var sso = new SsoPacker(bot); var service = new ServicePacker(bot);
foreach (var (name, command, uin, body) in new[] {
    ("sso_qr", "wtlogin.trans_emp", 0L, qr),
    ("sso_qr_owned", "wtlogin.trans_emp", 12345678L, ownedQr),
    ("sso_a1", "wtlogin.login", 12345678L, a1),
    ("sso_security", "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey", 0L, new byte[]{1,2,3}),
    ("sso_report", "trpc.o3.report.Report.SsoReport", 12345678L, new byte[]{4,5,6}) })
{
    ks.Uin = uin;
    var packet = new BotSsoPacket(command, body, 77);
    Add(name, service.BuildProtocol12(sso.BuildProtocol12(packet, signature), new ServiceAttribute(command, RequestType.D2Auth, EncryptType.EncryptEmpty)).Span);
}
ks.Uin = 0;
var alive = new BotSsoPacket("Heartbeat.Alive", new byte[]{0,0,0,4}, 78);
Add("alive", service.BuildProtocol13(alive, sso.BuildProtocol13(alive, null), new ServiceAttribute(alive.Command, RequestType.Simple, EncryptType.NoEncrypt)).Span);
ResponseVectors.Export(bot, wt, shared, vectors);
File.WriteAllText(args.Single(), JsonSerializer.Serialize(vectors, new JsonSerializerOptions { WriteIndented = true }) + "\n");
Console.WriteLine("PASS reference builders: ECDH, QR/poll/A1, cold security/report SSO and Alive; synthetic bytes only");
