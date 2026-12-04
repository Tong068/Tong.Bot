namespace Tong.Bot.OneBot;

// Persisted backend-only configuration. Never serialize this record to an admin response/event.
public sealed record OneBotConnection
{
    public required string Id { get; init; }
    public required string Name { get; init; }
    public required string InstanceId { get; init; }
    public required string Kind { get; init; }
    public bool Enabled { get; init; }
    public string Host { get; init; } = "127.0.0.1";
    public int Port { get; init; } = 3001;
    public string Url { get; init; } = "";
    public string AccessToken { get; init; } = "";
    public string HttpSecret { get; init; } = "";
    public int HeartbeatSeconds { get; init; } = 15;
    public int ReconnectSeconds { get; init; } = 3;
    public int RequestTimeoutSeconds { get; init; } = 15;
    public bool ReportSelfMessage { get; init; } = true;
    public long Revision { get; init; } = 1;
}

public sealed record OneBotConnectionView(string Id, string Name, string InstanceId, string Kind, bool Enabled,
    string Host, int Port, string Url, bool HasAccessToken, bool HasHttpSecret, int HeartbeatSeconds,
    int ReconnectSeconds, int RequestTimeoutSeconds, bool ReportSelfMessage, long Revision, OneBotNodeStatus? Status);

public interface IOneBotConnectionStore
{
    IReadOnlyList<OneBotConnection> Snapshot();
    Task<OneBotConnection> SaveAsync(OneBotConnection config, long? expectedRevision, CancellationToken ct = default);
    Task DeleteAsync(string id, long revision, CancellationToken ct = default);
}

public interface IOneBotConnectionManager
{
    // Await stop/dispose of the previous generation before starting its replacement.
    Task ApplyAsync(string id, CancellationToken ct = default);
}
