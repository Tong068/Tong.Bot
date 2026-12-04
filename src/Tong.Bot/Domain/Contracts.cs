using System.Text.Json.Nodes;

namespace Tong.Bot.Domain;

public static class Profiles
{
    public const string Linux = "linux-x64-3.2.35-54395";
    public const string Mac = "macos-x64-7.0.3-54395";
    public static bool Valid(string profile) => profile is Linux or Mac;
}

// Explicit persisted DTOs; no runtime, transport or sign secrets belong here.
public sealed record DeviceIdentity
{
    public required string Name { get; init; }
    public required string Model { get; init; }
    public required string GuidHex { get; init; }
    public required string AndroidId { get; init; }
    public string Qimei { get; init; } = "";
    public required string SignDeviceId { get; init; }
    public bool Bound { get; init; }
}
public sealed record LoginTickets
{
    public long Uin { get; init; }
    public string Uid { get; init; } = "";
    public string Nickname { get; init; } = "";
    public Dictionary<string, byte[]> Values { get; init; } = new();
}
public sealed record InstanceRecord
{
    public required string Id { get; init; }
    public required string DisplayName { get; init; }
    public required string Profile { get; init; }
    public string ProtocolVersion { get; init; } = "54395";
    public required DeviceIdentity Device { get; init; }
    public LoginTickets Tickets { get; init; } = new();
    public DateTimeOffset CreatedAt { get; init; } = DateTimeOffset.UtcNow;
}
public sealed record InstanceStatus(string Id, string DisplayName, string Profile, DeviceIdentity Device,
    long Uin, string Nickname, string State, bool Connected, bool Online, bool TokenReady,
    bool SignHealthy, string? Error, bool HasTickets);
public sealed record QqLog(DateTimeOffset Time, string InstanceId, long Account, string Direction,
    string Kind, string ChatType, long ChatId, string ChatName, long SenderId, string SenderName,
    string Summary, string? Code = null);
public sealed record DiagnosticEvent(long Sequence, DateTimeOffset Time, string Kind, string? InstanceId, JsonNode Data);
public sealed record ActionDescriptor(string Action, string Description, JsonObject Parameters, JsonObject Example, JsonObject Returns);
public sealed class ClientFault(string code, int status = 400) : Exception(code)
{
    public string Code { get; } = code;
    public int Status { get; } = status;
}

public interface IInstanceStore
{
    Task<IReadOnlyList<InstanceRecord>> ListAsync(CancellationToken ct = default);
    Task<InstanceRecord> GetAsync(string id, CancellationToken ct = default);
    Task SaveAsync(InstanceRecord record, bool overwrite = true, CancellationToken ct = default);
    Task DeleteAsync(string id, CancellationToken ct = default);
}
public interface IRuntimeManager
{
    Task<IReadOnlyList<InstanceStatus>> ListAsync(CancellationToken ct = default);
    Task<InstanceStatus> GetStatusAsync(string id, CancellationToken ct = default);
    Task StartAsync(string id, CancellationToken ct = default);
    Task StopAsync(string id, bool logout = false, CancellationToken ct = default);
    Task<byte[]> GetQrAsync(string id, CancellationToken ct = default);
    Task<InstanceRecord> SnapshotAsync(string id, bool stopSource, CancellationToken ct = default);
    Task<JsonNode?> InvokeAsync(string id, string action, JsonObject parameters, CancellationToken ct = default);
}
public interface IEventSink
{
    void Qq(QqLog entry);
    void Publish(string kind, string? instanceId, JsonNode data);
    void OneBot(string instanceId, JsonObject data);
}
public interface IActionDispatcher
{
    IReadOnlyList<ActionDescriptor> Catalog { get; }
    Task<JsonObject> DispatchAsync(string instanceId, string action, JsonObject parameters, JsonNode? echo = null, CancellationToken ct = default);
}
public sealed class ClientSettings
{
    public required string DataDirectory { get; init; }
    public string? SignUrl { get; init; }
    public string? SignToken { get; init; }
    public required string AdminOrigin { get; init; }
    public bool SecureCookie { get; init; }
    public string? OneBotToken { get; init; }
    public string? OneBotInstanceId { get; init; }
    public string? ReverseWebSocketUrl { get; init; }
    public string? HttpEventUrl { get; init; }
    public string? HttpEventSecret { get; init; }
}
