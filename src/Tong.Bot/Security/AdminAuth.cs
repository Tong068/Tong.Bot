using System.Collections.Concurrent;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Tong.Bot.Domain;

namespace Tong.Bot.Security;

public sealed record AdminSession(string Id, string Username, string Csrf, DateTimeOffset Expires);
internal sealed record AdminCredential(int Version, string Username, int Iterations, string Salt, string Hash);

public sealed class AdminAuth
{
    public const string CookieName = "tong_admin";
    private const int Iterations = 600_000;
    private readonly ConcurrentDictionary<string, AdminSession> _sessions = new();
    private readonly ConcurrentDictionary<string, CancellationTokenSource> _revocations = new();
    private readonly Queue<DateTimeOffset> _attempts = new();
    private readonly SemaphoreSlim _hashGate = new(2);
    private readonly ClientSettings _settings;
    private readonly AdminCredential? _credential;
    public bool Initialized => _credential is not null;

    public AdminAuth(ClientSettings settings)
    {
        _settings = settings;
        Directory.CreateDirectory(settings.DataDirectory);
        PrivatePermissions.Directory(settings.DataDirectory);
        var path = Path.Combine(settings.DataDirectory, "admin.json");
        if (File.Exists(path))
        {
            PrivatePermissions.File(path);
            _credential = JsonSerializer.Deserialize<AdminCredential>(File.ReadAllText(path))
                ?? throw new InvalidOperationException("ADMIN_STORE_INVALID");
            if (_credential.Version != 1 || _credential.Iterations != Iterations) throw new InvalidOperationException("ADMIN_STORE_VERSION");
            return;
        }
        var username = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME");
        var password = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD");
        if (username is null && password is null) return;
        if (username is null || !Regex.IsMatch(username, "^[a-zA-Z0-9_.-]{1,64}$") || password is null
            || Encoding.UTF8.GetByteCount(password) is < 12 or > 256)
            throw new InvalidOperationException("ADMIN_INITIALIZATION_INVALID");
        byte[] salt = RandomNumberGenerator.GetBytes(32);
        byte[] hash = Rfc2898DeriveBytes.Pbkdf2(password, salt, Iterations, HashAlgorithmName.SHA256, 32);
        _credential = new(1, username, Iterations, Convert.ToBase64String(salt), Convert.ToBase64String(hash));
        var temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            using (var stream = PrivatePermissions.Create(temporary))
            { JsonSerializer.Serialize(stream, _credential); stream.Flush(true); }
            File.Move(temporary, path, false);
            PrivatePermissions.File(path);
        }
        finally { CryptographicOperations.ZeroMemory(hash); if (File.Exists(temporary)) File.Delete(temporary); }
    }

    public AdminSession? Find(HttpContext context)
    {
        if (!context.Request.Cookies.TryGetValue(CookieName, out string? id)) return null;
        return Find(id);
    }
    public AdminSession? Find(string id)
    {
        if (!_sessions.TryGetValue(id, out var session)) return null;
        if (session.Expires > DateTimeOffset.UtcNow) return session;
        Revoke(id);
        return null;
    }
    public CancellationToken Revoked(string id)
    {
        try { return _revocations.TryGetValue(id, out var source) ? source.Token : new CancellationToken(true); }
        catch (ObjectDisposedException) { return new CancellationToken(true); }
    }
    private void Revoke(string id)
    {
        _sessions.TryRemove(id, out _);
        if (_revocations.TryRemove(id, out var source)) { source.Cancel(); source.Dispose(); }
    }
    public void ValidateMutation(HttpContext context, AdminSession? session, bool login = false)
    {
        if (!login && (session is null || Find(session.Id) != session))
            throw new ClientFault("ADMIN_SESSION_REQUIRED", 401);
        if (context.Request.Headers.Origin.ToString() != _settings.AdminOrigin
            || context.Request.Headers["X-Tong-Admin"].ToString() != "1")
            throw new ClientFault("ADMIN_ORIGIN_REJECTED", 403);
        if (!login && (session is null || !FixedEqual(context.Request.Headers["X-CSRF-Token"].ToString(), session.Csrf)))
            throw new ClientFault("ADMIN_CSRF_REJECTED", 403);
    }
    public async Task<AdminSession> LoginAsync(string username, string password, CancellationToken ct)
    {
        lock (_attempts)
        {
            var now = DateTimeOffset.UtcNow;
            while (_attempts.TryPeek(out var at) && at < now.AddMinutes(-1)) _attempts.Dequeue();
            if (_attempts.Count >= 5) throw new ClientFault("ADMIN_LOGIN_RATE_LIMIT", 429);
            _attempts.Enqueue(now);
        }
        if (_credential is null) throw new ClientFault("ADMIN_NOT_INITIALIZED", 503);
        if (username.Length > 64 || Encoding.UTF8.GetByteCount(password) > 256) throw new ClientFault("ADMIN_LOGIN_FAILED", 401);
        if (!await _hashGate.WaitAsync(0, ct)) throw new ClientFault("ADMIN_LOGIN_RATE_LIMIT", 429);
        try
        {
            byte[] hash = await Task.Run(() => Rfc2898DeriveBytes.Pbkdf2(password,
                Convert.FromBase64String(_credential.Salt), _credential.Iterations, HashAlgorithmName.SHA256, 32), ct);
            bool valid = CryptographicOperations.FixedTimeEquals(hash, Convert.FromBase64String(_credential.Hash));
            CryptographicOperations.ZeroMemory(hash);
            if (!valid || !FixedEqual(username, _credential.Username)) throw new ClientFault("ADMIN_LOGIN_FAILED", 401);
            foreach (var entry in _sessions) if (entry.Value.Expires <= DateTimeOffset.UtcNow) Revoke(entry.Key);
            if (_sessions.Count >= 64) throw new ClientFault("ADMIN_SESSION_LIMIT", 429);
            var session = new AdminSession(Convert.ToHexString(RandomNumberGenerator.GetBytes(32)), username,
                Convert.ToHexString(RandomNumberGenerator.GetBytes(32)), DateTimeOffset.UtcNow.AddHours(8));
            _revocations[session.Id] = new CancellationTokenSource();
            _sessions[session.Id] = session;
            return session;
        }
        finally { _hashGate.Release(); }
    }
    public void SetCookie(HttpContext ctx, AdminSession session) => ctx.Response.Cookies.Append(CookieName, session.Id,
        new CookieOptions { HttpOnly = true, Secure = _settings.SecureCookie, SameSite = SameSiteMode.Strict,
            Path = "/admin", IsEssential = true, Expires = session.Expires });
    public void Logout(HttpContext ctx, AdminSession session)
    {
        Revoke(session.Id);
        ctx.Response.Cookies.Delete(CookieName, new CookieOptions { Path = "/admin", Secure = _settings.SecureCookie, SameSite = SameSiteMode.Strict });
    }
    public static bool FixedEqual(string a, string b) => CryptographicOperations.FixedTimeEquals(
        SHA256.HashData(Encoding.UTF8.GetBytes(a)), SHA256.HashData(Encoding.UTF8.GetBytes(b)));
}
