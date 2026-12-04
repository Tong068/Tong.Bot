using System.Security.Cryptography;
using Tong.Bot.Domain;

namespace Tong.Bot.Storage;

public static class DeviceFactory
{
    public const string MacModel = "Macmini8,1";
    private const string Alphabet = "abcdefghijklmnopqrstuvwxyz0123456789";

    public static string NewId() => Convert.ToHexStringLower(RandomNumberGenerator.GetBytes(16));

    // Generate once, then persist. Loading or exporting must never regenerate identity.
    public static DeviceIdentity Create(string profile, string? model = null)
    {
        if (!Profiles.Valid(profile)) throw new ClientFault("profile_invalid");
        var suffix = new char[4];
        for (var i = 0; i < suffix.Length; i++)
            suffix[i] = Alphabet[RandomNumberGenerator.GetInt32(Alphabet.Length)];
        return CreateNamed(profile, "Tong-" + new string(suffix), model);
    }

    public static DeviceIdentity CreateNamed(string profile, string name, string? model = null)
    {
        if (!Profiles.Valid(profile)) throw new ClientFault("profile_invalid");
        InstanceValidation.ValidateDeviceName(name);
        model ??= profile == Profiles.Mac ? MacModel : name;
        InstanceValidation.ValidateModel(profile, model);
        var guid = NewId();
        return new DeviceIdentity
        {
            Name = name, Model = model, GuidHex = guid,
            AndroidId = Convert.ToHexStringLower(RandomNumberGenerator.GetBytes(8)),
            Qimei = "", SignDeviceId = guid, Bound = false
        };
    }
}
