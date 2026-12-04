using System.Net;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using Tong.Bot.Domain;
using Tong.Bot.Security;
using Tong.Bot.Storage;

namespace Tong.Bot.OneBot;

public sealed class FileOneBotConnectionStore : IOneBotConnectionStore, IDisposable
{
    public const int Limit = 32;
    private const int MaxBytes = 256 * 1024;
    private readonly string _path;
    private readonly SemaphoreSlim _write = new(1);
    private readonly FileStream _owner;
    private readonly object _sync = new();
    private OneBotConnection[] _connections;
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web)
    { UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow, AllowDuplicateProperties = false, MaxDepth = 8 };
    private sealed record Document(int Version, OneBotConnection[] Connections);

    public FileOneBotConnectionStore(ClientSettings settings)
    {
        var root = Path.GetFullPath(settings.DataDirectory);
        RejectLinks(root);
        Directory.CreateDirectory(root);
        PrivatePermissions.Directory(root);
        _path = Path.Combine(root, "onebot-connections.json");
        var lockPath = Path.Combine(root, ".onebot-connections.lock");
        RejectLinks(lockPath);
        _owner = new FileStream(lockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
        try
        {
            PrivatePermissions.File(lockPath);
            RejectLinks(_path);
            _connections = [];
            if (File.Exists(_path))
            {
                PrivatePermissions.File(_path);
                if (new FileInfo(_path).Length > MaxBytes) throw new InvalidOperationException("ONEBOT_CONFIG_TOO_LARGE");
                byte[] bytes = File.ReadAllBytes(_path);
                try
                {
                    var saved = JsonSerializer.Deserialize<Document>(bytes, Json) ?? throw new InvalidOperationException("ONEBOT_CONFIG_INVALID");
                    if (saved.Version != 1 || saved.Connections is null || saved.Connections.Length > Limit)
                        throw new InvalidOperationException("ONEBOT_CONFIG_VERSION");
                    foreach (var item in saved.Connections) Validate(item);
                    if (saved.Connections.Select(x => x.Id).Distinct().Count() != saved.Connections.Length)
                        throw new InvalidOperationException("ONEBOT_CONFIG_DUPLICATE");
                    foreach (var item in saved.Connections) ValidateConflicts(item, saved.Connections);
                    _connections = saved.Connections;
                }
                finally { CryptographicOperations.ZeroMemory(bytes); }
            }
        }
        catch { _owner.Dispose(); throw; }
    }
    public IReadOnlyList<OneBotConnection> Snapshot() { lock (_sync) return _connections.ToArray(); }

    public async Task<OneBotConnection> SaveAsync(OneBotConnection config, long? expectedRevision, CancellationToken ct = default)
    {
        await _write.WaitAsync(ct);
        try
        {
            var all = Snapshot();
            var previous = all.FirstOrDefault(x => x.Id == config.Id);
            if (expectedRevision is null ? previous is not null : previous is null || previous.Revision != expectedRevision)
                throw new ClientFault("ONEBOT_REVISION_CONFLICT", 409);
            if (previous is null && all.Count >= Limit) throw new ClientFault("ONEBOT_CONNECTION_LIMIT", 429);
            if (previous is not null && previous.Kind != config.Kind) throw new ClientFault("ONEBOT_KIND_IMMUTABLE");
            var saved = config with { Revision = previous is null ? 1 : checked(previous.Revision + 1) };
            Validate(saved);
            ValidateConflicts(saved, all);
            var next = all.Where(x => x.Id != config.Id).Append(saved).OrderBy(x => x.Id, StringComparer.Ordinal).ToArray();
            await PersistAsync(next, ct);
            return saved;
        }
        finally { _write.Release(); }
    }
    public async Task DeleteAsync(string id, long revision, CancellationToken ct = default)
    {
        await _write.WaitAsync(ct);
        try
        {
            var all = Snapshot();
            var existing = all.FirstOrDefault(x => x.Id == id) ?? throw new ClientFault("ONEBOT_CONNECTION_NOT_FOUND", 404);
            if (existing.Revision != revision) throw new ClientFault("ONEBOT_REVISION_CONFLICT", 409);
            await PersistAsync(all.Where(x => x.Id != id).ToArray(), ct);
        }
        finally { _write.Release(); }
    }
    private async Task PersistAsync(OneBotConnection[] next, CancellationToken ct)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new Document(1, next), Json);
        var temporary = _path + "." + DeviceFactory.NewId() + ".tmp";
        try
        {
            if (bytes.Length > MaxBytes) throw new ClientFault("ONEBOT_CONFIG_TOO_LARGE", 413);
            RejectLinks(_path);
            using (var stream = PrivatePermissions.Create(temporary))
            {
                await stream.WriteAsync(bytes, ct);
                await stream.FlushAsync(ct);
                stream.Flush(true);
            }
            ct.ThrowIfCancellationRequested();
            File.Move(temporary, _path, true);
            lock (_sync) _connections = next;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(bytes);
            if (File.Exists(temporary)) File.Delete(temporary);
        }
    }

    public static void Validate(OneBotConnection c)
    {
        InstanceValidation.ValidateId(c.Id);
        InstanceValidation.ValidateId(c.InstanceId);
        if (string.IsNullOrWhiteSpace(c.Name) || c.Name.Length > 64 || c.Name.Any(char.IsControl)) throw new ClientFault("ONEBOT_NAME_INVALID");
        if (c.Kind is not ("http_api" or "forward_ws" or "reverse_ws" or "http_post")) throw new ClientFault("ONEBOT_KIND_INVALID");
        if (c.Revision < 1) throw new ClientFault("ONEBOT_REVISION_INVALID");
        if (c.HeartbeatSeconds is < 5 or > 3600 || c.ReconnectSeconds is < 1 or > 300 || c.RequestTimeoutSeconds is < 1 or > 120)
            throw new ClientFault("ONEBOT_INTERVAL_INVALID");
        if (c.AccessToken.Length != 0 && (c.AccessToken.Length < 16 || !OneBotEndpoints.ValidToken(c.AccessToken))) throw new ClientFault("ONEBOT_TOKEN_INVALID");
        if (c.Kind != "http_post" && c.AccessToken.Length == 0) throw new ClientFault("ONEBOT_TOKEN_REQUIRED");
        if (c.HttpSecret.Length > 4096 || c.HttpSecret.Any(char.IsControl)) throw new ClientFault("ONEBOT_SECRET_INVALID");
        if (c.Kind is "http_api" or "forward_ws")
        {
            if (!IPAddress.TryParse(c.Host, out var address) || address.ScopeIdSafe() != 0 || c.Host.Contains('%')
                || c.Port is < 1024 or > 65535) throw new ClientFault("ONEBOT_LISTENER_INVALID");
            if (c.Url.Length != 0 || c.HttpSecret.Length != 0) throw new ClientFault("ONEBOT_UNUSED_FIELD");
        }
        else
        {
            if (c.Url.Length is 0 or > 2048 || c.Url.Any(char.IsControl) || !Uri.TryCreate(c.Url, UriKind.Absolute, out var url)
                || url.UserInfo.Length != 0 || url.Fragment.Length != 0 || url.Query.Length != 0
                || (c.Kind == "reverse_ws" ? url.Scheme is not ("ws" or "wss") : url.Scheme is not ("http" or "https")))
                throw new ClientFault("ONEBOT_URL_INVALID");
            if (c.Kind == "reverse_ws" && c.HttpSecret.Length != 0) throw new ClientFault("ONEBOT_UNUSED_FIELD");
        }
    }
    private static void ValidateConflicts(OneBotConnection c, IReadOnlyList<OneBotConnection> all)
    {
        if (all.Any(x => x.Id != c.Id && x.InstanceId == c.InstanceId && x.Name.Equals(c.Name, StringComparison.OrdinalIgnoreCase)))
            throw new ClientFault("ONEBOT_NAME_CONFLICT", 409);
        if (!c.Enabled || c.Kind is not ("http_api" or "forward_ws")) return;
        // Conservatively reserve the whole port so wildcard/IPv6 dual-stack listeners cannot collide.
        if (all.Any(x => x.Id != c.Id && x.Enabled && (x.Kind is "http_api" or "forward_ws") && x.Port == c.Port))
            throw new ClientFault("ONEBOT_PORT_CONFLICT", 409);
    }
    private static void RejectLinks(string path)
    {
        for (var candidate = Path.GetFullPath(path); candidate is not null; candidate = Path.GetDirectoryName(candidate))
            if ((File.Exists(candidate) || Directory.Exists(candidate)) && (File.GetAttributes(candidate) & FileAttributes.ReparsePoint) != 0)
                throw new ClientFault("ONEBOT_CONFIG_LINK_REJECTED");
    }
    public void Dispose() { _owner.Dispose(); _write.Dispose(); }
}

internal static class OneBotIpExtensions
{
    internal static long ScopeIdSafe(this IPAddress address) => address.AddressFamily == System.Net.Sockets.AddressFamily.InterNetworkV6 ? address.ScopeId : 0;
}
