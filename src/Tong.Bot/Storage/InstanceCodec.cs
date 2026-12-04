using System.Text.Json;
using System.Text.Json.Serialization;
using System.Security.Cryptography;
using Tong.Bot.Domain;

namespace Tong.Bot.Storage;

// These DTOs are the complete on-disk/export schema. Never serialize InstanceRecord or a runtime object.
internal static class InstanceCodec
{
    internal static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        AllowDuplicateProperties = false,
        MaxDepth = 8,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull
    };

    internal static byte[] Encode(InstanceRecord record)
    {
        var dto = ToDto(record);
        try
        {
            var bytes = JsonSerializer.SerializeToUtf8Bytes(dto, Json);
            if (bytes.Length > InstanceValidation.MaxRecordBytes)
            {
                CryptographicOperations.ZeroMemory(bytes);
                throw new ClientFault("instance_too_large", 413);
            }
            return bytes;
        }
        finally { ClearTickets(dto); }
    }

    internal static RecordDto ToDto(InstanceRecord record)
    {
        InstanceValidation.Validate(record);
        var device = record.Device;
        var tickets = record.Tickets;
        var copies = new List<byte[]>();
        byte[]? Copy(string name)
        {
            if (!tickets.Values.TryGetValue(name, out var value)) return null;
            var copy = value.ToArray(); copies.Add(copy); return copy;
        }
        try
        {
            var dto = new RecordDto
            {
                SchemaVersion = 1, Id = record.Id, DisplayName = record.DisplayName,
                Profile = record.Profile, ProtocolVersion = record.ProtocolVersion, CreatedAt = record.CreatedAt,
                Device = new DeviceDto
                {
                    Name = device.Name, Model = device.Model, GuidHex = device.GuidHex,
                    AndroidId = device.AndroidId, Qimei = device.Qimei,
                    SignDeviceId = device.SignDeviceId, Bound = device.Bound
                },
                Tickets = new TicketsDto
                {
                    Uin = tickets.Uin, Uid = tickets.Uid, Nickname = tickets.Nickname,
                    A2 = Copy("A2"), A2Key = Copy("A2Key"), D2 = Copy("D2"), D2Key = Copy("D2Key"),
                    A1 = Copy("A1"), A1Key = Copy("A1Key"), NoPicSig = Copy("NoPicSig"), TgtgtKey = Copy("TgtgtKey"),
                    Ksid = Copy("Ksid"), SuperKey = Copy("SuperKey"), StKey = Copy("StKey"), StWeb = Copy("StWeb"),
                    St = Copy("St"), WtSessionTicket = Copy("WtSessionTicket"), WtSessionTicketKey = Copy("WtSessionTicketKey"),
                    RandomKey = Copy("RandomKey"), SKey = Copy("SKey")
                }
            };
            // Validate the snapshot as well as the input (callers own mutable ticket arrays).
            InstanceValidation.Validate(FromDto(dto));
            return dto;
        }
        catch { foreach (var copy in copies) CryptographicOperations.ZeroMemory(copy); throw; }
    }

    internal static InstanceRecord Decode(byte[] bytes)
    {
        if (bytes.Length == 0 || bytes.Length > InstanceValidation.MaxRecordBytes)
            throw new ClientFault("instance_size_invalid", 413);
        try
        {
            return DecodeOwned<RecordDto>(bytes, Restore);
        }
        catch (JsonException) { throw new ClientFault("instance_json_invalid"); }
    }

    // Track allocations even if deserialization fails after some byte[] properties have been read.
    // Successful validation transfers ownership to the returned record; every failure zeroes all decoded tickets.
    internal static InstanceRecord DecodeOwned<T>(byte[] bytes, Func<T, InstanceRecord> restore)
    {
        var converter = new OwnedTicketConverter();
        var options = new JsonSerializerOptions(Json);
        options.Converters.Add(converter);
        try
        {
            var dto = JsonSerializer.Deserialize<T>(bytes, options) ?? throw new JsonException("Null document");
            return restore(dto);
        }
        catch
        {
            foreach (var value in converter.Allocated) CryptographicOperations.ZeroMemory(value);
            throw;
        }
    }

    private sealed class OwnedTicketConverter : JsonConverter<byte[]>
    {
        internal List<byte[]> Allocated { get; } = new();
        public override bool HandleNull => true;
        public override byte[] Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
        {
            if (reader.TokenType != JsonTokenType.String || !reader.TryGetBytesFromBase64(out var value))
                throw new JsonException("Ticket must be base64");
            Allocated.Add(value);
            return value;
        }
        public override void Write(Utf8JsonWriter writer, byte[] value, JsonSerializerOptions options)
            => writer.WriteBase64StringValue(value);
    }

    internal static void ClearTickets(InstanceRecord record)
    {
        foreach (var value in record.Tickets.Values.Values) CryptographicOperations.ZeroMemory(value);
    }

    internal static void ClearTickets(RecordDto? dto)
    {
        if (dto?.Tickets is not { } t) return;
        foreach (var value in new[] { t.A1, t.A1Key, t.A2, t.A2Key, t.D2, t.D2Key, t.NoPicSig, t.TgtgtKey,
            t.Ksid, t.SuperKey, t.StKey, t.StWeb, t.St, t.WtSessionTicket, t.WtSessionTicketKey, t.RandomKey, t.SKey })
            if (value is not null) CryptographicOperations.ZeroMemory(value);
    }

    internal static InstanceRecord Restore(RecordDto dto)
    {
        if (dto.SchemaVersion != 1) throw new ClientFault("instance_version_unsupported", 422);
        var record = FromDto(dto);
        InstanceValidation.Validate(record);
        return record;
    }

    private static InstanceRecord FromDto(RecordDto dto)
    {
        if (dto.Device is null || dto.Tickets is null) throw new ClientFault("instance_invalid");
        var d = dto.Device;
        var t = dto.Tickets;
        var values = new Dictionary<string, byte[]>(StringComparer.Ordinal);
        void Add(string name, byte[]? value) { if (value is not null) values.Add(name, value); }
        Add("A2", t.A2); Add("A2Key", t.A2Key); Add("D2", t.D2); Add("D2Key", t.D2Key);
        Add("A1", t.A1); Add("A1Key", t.A1Key); Add("NoPicSig", t.NoPicSig); Add("TgtgtKey", t.TgtgtKey);
        Add("Ksid", t.Ksid); Add("SuperKey", t.SuperKey); Add("StKey", t.StKey); Add("StWeb", t.StWeb);
        Add("St", t.St); Add("WtSessionTicket", t.WtSessionTicket); Add("WtSessionTicketKey", t.WtSessionTicketKey);
        Add("RandomKey", t.RandomKey); Add("SKey", t.SKey);
        return new InstanceRecord
        {
            Id = dto.Id, DisplayName = dto.DisplayName, Profile = dto.Profile,
            ProtocolVersion = dto.ProtocolVersion, CreatedAt = dto.CreatedAt,
            Device = new DeviceIdentity
            {
                Name = d.Name, Model = d.Model, GuidHex = d.GuidHex, AndroidId = d.AndroidId,
                Qimei = d.Qimei, SignDeviceId = d.SignDeviceId, Bound = d.Bound
            },
            Tickets = new LoginTickets { Uin = t.Uin, Uid = t.Uid, Nickname = t.Nickname, Values = values }
        };
    }

    internal sealed class RecordDto
    {
        public required int SchemaVersion { get; init; }
        public required string Id { get; init; }
        public required string DisplayName { get; init; }
        public required string Profile { get; init; }
        public required string ProtocolVersion { get; init; }
        public required DateTimeOffset CreatedAt { get; init; }
        public required DeviceDto Device { get; init; }
        public required TicketsDto Tickets { get; init; }
    }
    internal sealed class DeviceDto
    {
        public required string Name { get; init; }
        public required string Model { get; init; }
        public required string GuidHex { get; init; }
        public required string AndroidId { get; init; }
        public required string Qimei { get; init; }
        public required string SignDeviceId { get; init; }
        public required bool Bound { get; init; }
    }
    internal sealed class TicketsDto
    {
        public required long Uin { get; init; }
        public required string Uid { get; init; }
        public required string Nickname { get; init; }
        public byte[]? A2 { get; init; }
        public byte[]? A2Key { get; init; }
        public byte[]? D2 { get; init; }
        public byte[]? D2Key { get; init; }
        public byte[]? A1 { get; init; }
        public byte[]? A1Key { get; init; }
        public byte[]? NoPicSig { get; init; }
        public byte[]? TgtgtKey { get; init; }
        public byte[]? Ksid { get; init; }
        public byte[]? SuperKey { get; init; }
        public byte[]? StKey { get; init; }
        public byte[]? StWeb { get; init; }
        public byte[]? St { get; init; }
        public byte[]? WtSessionTicket { get; init; }
        public byte[]? WtSessionTicketKey { get; init; }
        public byte[]? RandomKey { get; init; }
        public byte[]? SKey { get; init; }
    }
}
