using Lagrange.Core.Common;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

internal static class TicketMapper
{
    internal static BotKeystore Restore(InstanceRecord record)
    {
        var t = record.Tickets;
        byte[] V(string key, int empty = 0) => t.Values.TryGetValue(key, out var value) ? value.ToArray() : new byte[empty];
        return new BotKeystore {
            Uin = t.Uin, Uid = t.Uid, BotInfo = new BotInfo(0, 0, t.Nickname),
            Guid = Convert.FromHexString(record.Device.GuidHex), AndroidId = record.Device.AndroidId,
            Qimei = record.Device.Qimei, DeviceName = record.Device.Name, DeviceModel = record.Device.Model,
            TongMacDeviceId = record.Profile == Profiles.Mac && record.Device.Bound ? record.Device.SignDeviceId : null,
            TongMacProfile = record.Profile == Profiles.Mac && record.Device.Bound ? Profiles.Mac : null,
            WLoginSigs = new WLoginSigs {
                A1 = V("A1"), A1Key = V("A1Key",16), A2 = V("A2"), A2Key = V("A2Key",16),
                D2 = V("D2"), D2Key = V("D2Key",16), NoPicSig = V("NoPicSig"), TgtgtKey = V("TgtgtKey"),
                Ksid = V("Ksid"), SuperKey = V("SuperKey"), StKey = V("StKey"), StWeb = V("StWeb"), St = V("St"),
                WtSessionTicket = V("WtSessionTicket"), WtSessionTicketKey = V("WtSessionTicketKey"),
                RandomKey = V("RandomKey",16), SKey = V("SKey")
            }
        };
    }
    internal static InstanceRecord Capture(InstanceRecord record, BotKeystore ks)
    {
        var s = ks.WLoginSigs;
        var values = new Dictionary<string, byte[]> {
            ["A1"] = s.A1.ToArray(), ["A1Key"] = s.A1Key.ToArray(), ["A2"] = s.A2.ToArray(), ["A2Key"] = s.A2Key.ToArray(),
            ["D2"] = s.D2.ToArray(), ["D2Key"] = s.D2Key.ToArray(), ["NoPicSig"] = s.NoPicSig.ToArray(),
            ["TgtgtKey"] = s.TgtgtKey.ToArray(), ["Ksid"] = s.Ksid.ToArray(), ["SuperKey"] = s.SuperKey.ToArray(),
            ["StKey"] = s.StKey.ToArray(), ["StWeb"] = s.StWeb.ToArray(), ["St"] = s.St.ToArray(),
            ["WtSessionTicket"] = s.WtSessionTicket.ToArray(), ["WtSessionTicketKey"] = s.WtSessionTicketKey.ToArray(),
            ["RandomKey"] = s.RandomKey.ToArray(), ["SKey"] = s.SKey.ToArray()
        };
        return record with {
            Device = record.Device with { GuidHex = Convert.ToHexStringLower(ks.Guid) },
            Tickets = new LoginTickets { Uin = ks.Uin, Uid = ks.Uid, Nickname = ks.BotInfo?.Name ?? record.Tickets.Nickname, Values = values }
        };
    }
}
