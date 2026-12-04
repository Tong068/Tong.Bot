using System.Collections.Frozen;
using System.Text;
using Tong.Bot.Domain;

namespace Tong.Bot.Storage;

public static class InstanceValidation
{
    public const int MaxRecordBytes = 256 * 1024;
    public const int MaxTicketBytes = 16 * 1024;
    public const int MaxTotalTicketBytes = 128 * 1024;
    // Explicit BotKeystore.WLoginSigs byte fields. No PsKey/domain dictionaries or State.
    public static IReadOnlySet<string> TicketNames { get; } = new[]
    {
        "A2", "A2Key", "D2", "D2Key", "A1", "A1Key", "NoPicSig", "TgtgtKey",
        "Ksid", "SuperKey", "StKey", "StWeb", "St", "WtSessionTicket",
        "WtSessionTicketKey", "RandomKey", "SKey"
    }.ToFrozenSet(StringComparer.Ordinal);
    private static readonly UTF8Encoding StrictUtf8 = new(false, true);

    public static void ValidateDeviceName(string name) => Text(name, 1, 64, "device_name_invalid");

    // Call with validated records. API preflight may use this predicate, but commit must check under a store lock.
    public static bool HasIdentityConflict(InstanceRecord left, InstanceRecord right)
        => left.Device.GuidHex.Equals(right.Device.GuidHex, StringComparison.OrdinalIgnoreCase)
        || (left.Tickets.Uin != 0 && left.Tickets.Uin == right.Tickets.Uin)
        || (left.Tickets.Uid.Length != 0 && left.Tickets.Uid == right.Tickets.Uid)
        || (left.Profile == right.Profile && left.Device.SignDeviceId == right.Device.SignDeviceId);

    public static void ValidateId(string id)
    {
        if (string.IsNullOrEmpty(id) || id.Length > 64 || !LowerOrDigit(id[0])
            || id.Any(c => !LowerOrDigit(c) && c is not '_' and not '-'))
            throw new ClientFault("instance_id_invalid");
        if (id is "con" or "prn" or "aux" or "nul" ||
            (id.Length == 4 && (id.StartsWith("com", StringComparison.Ordinal) || id.StartsWith("lpt", StringComparison.Ordinal)) && id[3] is >= '1' and <= '9'))
            throw new ClientFault("instance_id_invalid");
    }

    public static void ValidateModel(string profile, string model)
    {
        Text(model, 1, 64, "device_model_invalid");
        // TongMacSignProvider.CreateAndBindAsync and Tong.sign macos/device_provider.rs.
        if (profile == Profiles.Mac && model != DeviceFactory.MacModel)
            throw new ClientFault("mac_device_model_invalid");
    }

    public static void Validate(InstanceRecord record)
    {
        if (record is null) throw new ClientFault("instance_invalid");
        ValidateId(record.Id);
        Text(record.DisplayName, 1, 128, "instance_name_invalid");
        if (!Profiles.Valid(record.Profile)) throw new ClientFault("profile_invalid");
        if (record.ProtocolVersion != "54395") throw new ClientFault("protocol_version_unsupported", 422);
        if (record.CreatedAt == default || record.CreatedAt < DateTimeOffset.UnixEpoch)
            throw new ClientFault("instance_timestamp_invalid");
        var d = record.Device ?? throw new ClientFault("device_invalid");
        // Existing device names are accepted and retained; only newly generated names use Tong-xxxx.
        ValidateDeviceName(d.Name);
        ValidateModel(record.Profile, d.Model);
        if (!Hex(d.GuidHex, 32) || !Hex(d.AndroidId, 16)) throw new ClientFault("device_identity_invalid");
        if (d.Qimei is null || (d.Qimei.Length != 0 && !Hex(d.Qimei, 16) && !Hex(d.Qimei, 32) && !Hex(d.Qimei, 36)))
            throw new ClientFault("device_qimei_invalid");
        if (string.IsNullOrEmpty(d.SignDeviceId) || d.SignDeviceId.Length > 128 ||
            d.SignDeviceId.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '-' and not '_'))
            throw new ClientFault("sign_device_id_invalid");
        var t = record.Tickets ?? throw new ClientFault("tickets_invalid");
        if (t.Uin < 0 || t.Uin > uint.MaxValue) throw new ClientFault("account_invalid");
        Text(t.Uid, 0, 128, "uid_invalid");
        if (t.Uid.Length != 0 && (!t.Uid.StartsWith("u_", StringComparison.Ordinal) || t.Uid.Length < 3 ||
            t.Uid.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '_' and not '-')))
            throw new ClientFault("uid_invalid");
        Text(t.Nickname, 0, 256, "nickname_invalid");
        if (t.Values is null || t.Values.Count > TicketNames.Count) throw new ClientFault("tickets_invalid");
        var total = 0;
        foreach (var (name, value) in t.Values)
        {
            if (!TicketNames.Contains(name)) throw new ClientFault("ticket_field_forbidden");
            if (value is null || value.Length > MaxTicketBytes) throw new ClientFault("ticket_size_invalid");
            if (name is "A1Key" or "A2Key" or "D2Key" or "TgtgtKey" or "RandomKey" && value.Length is not (0 or 16))
                throw new ClientFault("ticket_key_size_invalid");
            total += value.Length;
        }
        if (total > MaxTotalTicketBytes) throw new ClientFault("tickets_too_large", 413);
    }

    private static bool LowerOrDigit(char c) => c is >= 'a' and <= 'z' or >= '0' and <= '9';
    private static bool Hex(string? value, int length) => value is not null && value.Length == length && value.All(char.IsAsciiHexDigit);

    private static void Text(string value, int min, int max, string error)
    {
        if (value is null || value.Length < min || value.Length > max || value.Any(char.IsControl)
            || (min > 0 && string.IsNullOrWhiteSpace(value))) throw new ClientFault(error);
        try { if (StrictUtf8.GetByteCount(value) > max) throw new ClientFault(error); }
        catch (EncoderFallbackException) { throw new ClientFault(error); }
    }
}
