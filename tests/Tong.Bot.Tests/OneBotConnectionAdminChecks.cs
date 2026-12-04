using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Http.Json;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Tong.Bot.Domain;
using Tong.Bot.OneBot;
using Tong.Bot.Security;
using Tong.Bot.Storage;
using Tong.Bot.Web;

namespace Tong.Bot.Tests;

// Real Kestrel/admin guard/file store; Apply records only committed state and never starts a transport.
public static class OneBotConnectionAdminChecks
{
    private const string Route = "/admin/api/onebot/connections";
    private const string Origin = "http://127.0.0.1:18199";

    public static async Task RunAsync()
    {
        var root = Path.Combine(Path.GetTempPath(), "tong-onebot-admin-checks-" + Guid.NewGuid().ToString("N"));
        try
        {
            var settings = Settings(Path.Combine(root, "source"));
            var instances = new FileInstanceStore(settings);
            var instance = new InstanceRecord
            {
                Id = "bound-instance", DisplayName = "connection checks", Profile = Profiles.Linux,
                Device = DeviceFactory.Create(Profiles.Linux),
                Tickets = new() { Uin = 123456789, Uid = "u_connection_checks", Values = new() { ["A1"] = RandomNumberGenerator.GetBytes(32) } }
            };
            await instances.SaveAsync(instance, false);
            var expected = await HttpChecksAsync(settings, instances, instance, root);
            using (var restarted = new FileOneBotConnectionStore(settings))
            {
                Check(restarted.Snapshot().SequenceEqual(expected), "restart retains exact config/revision/secrets");
                await CheckAtomicFailureAsync(restarted, settings);
                CheckPermissions(settings.DataDirectory, true);
                CheckPermissions(Path.Combine(settings.DataDirectory, "onebot-connections.json"), false);
                CheckPermissions(Path.Combine(settings.DataDirectory, ".onebot-connections.lock"), false);
            }
            await CheckPortableCommitFailureAsync(root);
            MigrationService.ClearSensitive(instance);
            Console.WriteLine("PASS OneBot connection admin: real HTTP auth/CSRF, secret-safe responses/preservation/rotation, stale and concurrent revision, name/port/binding conflicts, private restart/atomic failure/delete, migration excludes configuration; Apply stub never connects");
        }
        finally
        {
            var full = Path.GetFullPath(root);
            var temp = Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (!full.StartsWith(temp, StringComparison.OrdinalIgnoreCase) || !Path.GetFileName(full).StartsWith("tong-onebot-admin-checks-", StringComparison.Ordinal))
                throw new Exception("UNSAFE_ONEBOT_TEST_CLEANUP");
            if (Directory.Exists(full)) Directory.Delete(full, true);
        }
    }

    private static async Task<OneBotConnection[]> HttpChecksAsync(ClientSettings settings, FileInstanceStore instances, InstanceRecord instance, string root)
    {
        using var store = new FileOneBotConnectionStore(settings);
        var events = new RecordedEvents();
        var manager = new RecordingManager(store);
        var registry = new OneBotNodeRegistry(settings);
        var auth = CreateAuth(settings, out string password);
        var session = await auth.LoginAsync("onebot-check", password, default);
        var builder = WebApplication.CreateBuilder();
        builder.WebHost.UseUrls("http://127.0.0.1:0");
        builder.Logging.ClearProviders();
        builder.Services.AddSingleton(settings);
        builder.Services.AddSingleton(auth);
        builder.Services.AddHttpContextAccessor();
        builder.Services.AddSingleton<OperationGate>();
        builder.Services.AddSingleton<IInstanceStore>(instances);
        builder.Services.AddSingleton<IOneBotConnectionStore>(store);
        builder.Services.AddSingleton<IOneBotConnectionManager>(manager);
        builder.Services.AddSingleton(registry);
        builder.Services.AddSingleton<IEventSink>(events);
        builder.Services.AddSingleton<AuditTrail>();
        await using var app = builder.Build();
        app.UseTongGuard();
        app.MapOneBotConnections();
        await app.StartAsync();
        using var admin = new HttpClient(new HttpClientHandler { UseCookies = false }) { BaseAddress = new Uri(app.Urls.Single()), Timeout = TimeSpan.FromSeconds(20) };
        using var anonymous = new HttpClient(new HttpClientHandler { UseCookies = false }) { BaseAddress = admin.BaseAddress, Timeout = admin.Timeout };
        admin.DefaultRequestHeaders.Add("Cookie", AdminAuth.CookieName + "=" + session.Id);
        admin.DefaultRequestHeaders.Add("Origin", Origin);
        admin.DefaultRequestHeaders.Add("X-Tong-Admin", "1");
        admin.DefaultRequestHeaders.Add("X-CSRF-Token", session.Csrf);
        var secrets = new List<string> { password };
        string Secret() { string value = Convert.ToHexString(RandomNumberGenerator.GetBytes(24)); secrets.Add(value); return value; }
        async Task<JsonNode?> Send(HttpClient client, HttpMethod method, string suffix, JsonObject? body, HttpStatusCode status, string? code = null)
        {
            using var request = new HttpRequestMessage(method, Route + suffix);
            if (body is not null) request.Content = JsonContent.Create(body);
            using var response = await client.SendAsync(request);
            return await ExpectAsync(response, status, secrets, code);
        }
        async Task RejectSave(JsonObject body, string? id, HttpStatusCode status, string code)
        {
            var before = store.Snapshot().ToArray();
            int count = manager.Calls.Count;
            await Send(admin, id is null ? HttpMethod.Post : HttpMethod.Put, id is null ? "" : "/" + id, body, status, code);
            Check(before.SequenceEqual(store.Snapshot()) && manager.Calls.Count == count, "rejected save neither persists nor applies: " + code);
        }
        try
        {
            foreach (var method in new[] { HttpMethod.Get, HttpMethod.Post, HttpMethod.Put, HttpMethod.Delete })
                await Send(anonymous, method, method == HttpMethod.Put || method == HttpMethod.Delete ? "/missing" : "", method == HttpMethod.Get ? null : new(), HttpStatusCode.Unauthorized, "ADMIN_SESSION_REQUIRED");
            Check(manager.Calls.IsEmpty, "anonymous requests do not apply");
            await Send(admin, HttpMethod.Get, "", null, HttpStatusCode.OK);

            var initial = Create("listener", "http_api", instance.Id, Secret());
            admin.DefaultRequestHeaders.Remove("X-CSRF-Token");
            await Send(admin, HttpMethod.Post, "", initial, HttpStatusCode.Forbidden, "ADMIN_CSRF_REJECTED");
            admin.DefaultRequestHeaders.Add("X-CSRF-Token", "wrong-csrf");
            await Send(admin, HttpMethod.Post, "", initial, HttpStatusCode.Forbidden, "ADMIN_CSRF_REJECTED");
            admin.DefaultRequestHeaders.Remove("X-CSRF-Token"); admin.DefaultRequestHeaders.Add("X-CSRF-Token", session.Csrf);
            admin.DefaultRequestHeaders.Remove("Origin"); admin.DefaultRequestHeaders.Add("Origin", "http://foreign.example");
            await Send(admin, HttpMethod.Post, "", initial, HttpStatusCode.Forbidden, "ADMIN_ORIGIN_REJECTED");
            admin.DefaultRequestHeaders.Remove("Origin"); admin.DefaultRequestHeaders.Add("Origin", Origin);
            Check(store.Snapshot().Count == 0 && manager.Calls.IsEmpty, "CSRF rejection does not persist or apply");

            var created = (await Send(admin, HttpMethod.Post, "", initial, HttpStatusCode.OK))!.AsObject();
            string listenerId = created["id"]!.GetValue<string>();
            Check(created["revision"]!.GetValue<long>() == 1 && created["hasAccessToken"]!.GetValue<bool>(), "create view flags/revision");
            Check(manager.Calls.Last() is { Present: true, Revision: 1, Cancellable: false }, "apply observes durable commit and independent cancellation");
            var listener = store.Snapshot().Single();
            Check(listener.AccessToken == initial["accessToken"]!.GetValue<string>(), "initial token persisted");
            CheckPermissions(settings.DataDirectory, true);
            CheckPermissions(Path.Combine(settings.DataDirectory, "onebot-connections.json"), false);
            CheckPermissions(Path.Combine(settings.DataDirectory, ".onebot-connections.lock"), false);

            // Exercise every configuration kind without creating network listeners or outbound clients.
            foreach (var (kind, port) in new[] { ("forward_ws", 32102), ("reverse_ws", 32103), ("http_post", 32104) })
            {
                var body = Create(kind, kind, instance.Id, Secret()); body["port"] = port;
                if (kind == "http_post") body["httpSecret"] = Secret();
                await Send(admin, HttpMethod.Post, "", body, HttpStatusCode.OK);
            }
            var listing = (await Send(admin, HttpMethod.Get, "", null, HttpStatusCode.OK))!.AsArray();
            Check(listing.Count == 4 && listing.All(n => n!["accessToken"] is null && n["httpSecret"] is null), "GET omits secret properties");

            var post = store.Snapshot().Single(x => x.Kind == "http_post");
            var omitted = Update(post); omitted["name"] = "post-renamed";
            await Send(admin, HttpMethod.Put, "/" + post.Id, omitted, HttpStatusCode.OK);
            var preserved = store.Snapshot().Single(x => x.Id == post.Id);
            Check(preserved.Revision == post.Revision + 1 && preserved.AccessToken == post.AccessToken && preserved.HttpSecret == post.HttpSecret, "omitted secrets preserved");
            var changed = Update(preserved); changed["accessToken"] = Secret(); changed["httpSecret"] = Secret();
            await Send(admin, HttpMethod.Put, "/" + post.Id, changed, HttpStatusCode.OK);
            var rotated = store.Snapshot().Single(x => x.Id == post.Id);
            Check(rotated.AccessToken == changed["accessToken"]!.GetValue<string>() && rotated.HttpSecret == changed["httpSecret"]!.GetValue<string>(), "explicit secret rotation");

            // Stale configuration and deletion must not call Apply or mutate the durable snapshot.
            await RejectSave(Update(preserved), post.Id, HttpStatusCode.Conflict, "ONEBOT_REVISION_CONFLICT");
            int applyCount = manager.Calls.Count;
            await Send(admin, HttpMethod.Delete, "/" + post.Id, new() { ["revision"] = preserved.Revision }, HttpStatusCode.Conflict, "ONEBOT_REVISION_CONFLICT");
            Check(manager.Calls.Count == applyCount && store.Snapshot().Single(x => x.Id == post.Id) == rotated, "stale delete is inert");
            var explicitNull = Update(rotated); explicitNull["accessToken"] = null;
            await RejectSave(explicitNull, post.Id, HttpStatusCode.BadRequest, "ONEBOT_SECRET_INVALID");
            var clear = Update(rotated); clear["accessToken"] = ""; clear["httpSecret"] = "";
            var cleared = (await Send(admin, HttpMethod.Put, "/" + post.Id, clear, HttpStatusCode.OK))!.AsObject();
            Check(!cleared["hasAccessToken"]!.GetValue<bool>() && !cleared["hasHttpSecret"]!.GetValue<bool>(), "explicit empty clears optional post secrets");
            var clearListener = Update(listener); clearListener["accessToken"] = "";
            await RejectSave(clearListener, listener.Id, HttpStatusCode.BadRequest, "ONEBOT_TOKEN_REQUIRED");

            var nameConflict = Create("LISTENER", "reverse_ws", instance.Id, Secret());
            await RejectSave(nameConflict, null, HttpStatusCode.Conflict, "ONEBOT_NAME_CONFLICT");
            var portConflict = Create("port-conflict", "forward_ws", instance.Id, Secret()); portConflict["host"] = "0.0.0.0";
            await RejectSave(portConflict, null, HttpStatusCode.Conflict, "ONEBOT_PORT_CONFLICT");
            var unbound = Create("unbound", "reverse_ws", "missing-instance", Secret());
            await RejectSave(unbound, null, HttpStatusCode.NotFound, "instance_not_found");
            unbound["instanceId"] = "";
            await RejectSave(unbound, null, HttpStatusCode.BadRequest, "INVALID_INSTANCEID");
            var kindChange = Update(listener); kindChange["kind"] = "forward_ws";
            await RejectSave(kindChange, listener.Id, HttpStatusCode.BadRequest, "ONEBOT_KIND_IMMUTABLE");
            var injected = Update(listener); injected["unexpected"] = true;
            await RejectSave(injected, listener.Id, HttpStatusCode.BadRequest, "JSON_FIELD_INVALID");

            // Two writers starting from one revision: one commit and one apply, never silent last-writer-wins.
            var updateA = Update(listener); updateA["name"] = "parallel-a";
            var updateB = Update(listener); updateB["name"] = "parallel-b";
            applyCount = manager.Calls.Count;
            var parallel = await Task.WhenAll(admin.PutAsJsonAsync(Route + "/" + listener.Id, updateA), admin.PutAsJsonAsync(Route + "/" + listener.Id, updateB));
            try
            {
                Check(parallel.Count(r => r.StatusCode == HttpStatusCode.OK) == 1 && parallel.Count(r => r.StatusCode == HttpStatusCode.Conflict) == 1, "concurrent stale revision rejected");
                foreach (var response in parallel) await ExpectAsync(response, response.StatusCode, secrets);
            }
            finally { foreach (var response in parallel) response.Dispose(); }
            Check(manager.Calls.Count == applyCount + 1, "only revision winner applies");
            listener = store.Snapshot().Single(x => x.Id == listener.Id);

            // Real rename failure through the HTTP path: both disk and in-memory snapshot stay at old revision.
            var path = Path.Combine(settings.DataDirectory, "onebot-connections.json");
            if (OperatingSystem.IsWindows())
            {
                var originalBytes = File.ReadAllBytes(path);
                applyCount = manager.Calls.Count;
                var failed = Update(listener); failed["name"] = "must-not-commit";
                using (var held = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                    await Send(admin, HttpMethod.Put, "/" + listener.Id, failed, HttpStatusCode.InternalServerError, "INTERNAL_ERROR");
                Check(originalBytes.SequenceEqual(File.ReadAllBytes(path)) && store.Snapshot().Single(x => x.Id == listener.Id) == listener && manager.Calls.Count == applyCount,
                    "HTTP write failure preserves memory/disk and never applies");
                Check(!Directory.EnumerateFiles(settings.DataDirectory, "onebot-connections.json.*.tmp").Any(), "failed save cleans staged secret file");
                await Send(admin, HttpMethod.Put, "/" + listener.Id, failed, HttpStatusCode.OK);
                listener = store.Snapshot().Single(x => x.Id == listener.Id);
            }

            // Private configuration must not enter an instance's authenticated migration payload.
            await CheckMigrationIsolationAsync(instances, instance, store, root, secrets);
            CheckNoSecrets(JsonSerializer.Serialize(events.Items), secrets);
            CheckNoSecrets(app.Services.GetRequiredService<AuditTrail>().Snapshot().ToJsonString(), secrets);

            // Successful deletion commits absence before Apply so a real manager can stop the old generation.
            string deletedToken = listener.AccessToken;
            applyCount = manager.Calls.Count;
            await Send(admin, HttpMethod.Delete, "/" + listener.Id, new() { ["revision"] = listener.Revision }, HttpStatusCode.OK);
            Check(manager.Calls.Count == applyCount + 1 && manager.Calls.Last() is { Present: false, Cancellable: false }, "delete applies committed absence");
            Check(store.Snapshot().All(c => c.Id != listener.Id) && !File.ReadAllText(path).Contains(deletedToken, StringComparison.Ordinal), "delete removes persisted secret/config");
            Check(!Directory.EnumerateFiles(settings.DataDirectory, "*.tmp").Any(), "no secret-bearing staging files remain");
            var afterDelete = (await Send(admin, HttpMethod.Get, "", null, HttpStatusCode.OK))!.AsArray();
            Check(afterDelete.All(n => n!["id"]!.GetValue<string>() != listener.Id), "deleted config absent from GET");
            await Send(admin, HttpMethod.Delete, "/" + listener.Id, new() { ["revision"] = listener.Revision }, HttpStatusCode.NotFound, "ONEBOT_CONNECTION_NOT_FOUND");
            Check(manager.Calls.Count == applyCount + 1, "missing delete does not reapply");
            CheckNoSecrets(JsonSerializer.Serialize(events.Items), secrets);
            return store.Snapshot().ToArray();
        }
        finally { await app.StopAsync(); }
    }

    private static async Task CheckMigrationIsolationAsync(IInstanceStore instances, InstanceRecord record, IOneBotConnectionStore connections, string root, List<string> secrets)
    {
        var migration = new MigrationService();
        string password = Convert.ToHexString(RandomNumberGenerator.GetBytes(24));
        var source = await instances.GetAsync(record.Id);
        var encrypted = migration.Encrypt(source, password);
        var payload = OpenPayload(encrypted, password);
        try
        {
            using var document = JsonDocument.Parse(payload);
            string text = Encoding.UTF8.GetString(payload);
            CheckNoSecrets(text, secrets);
            foreach (var c in connections.Snapshot())
                Check(!text.Contains(c.Id, StringComparison.Ordinal) && (c.Url.Length == 0 || !text.Contains(c.Url, StringComparison.Ordinal)), "migration excludes connection id/url");
            var fields = document.RootElement.GetProperty("instance").EnumerateObject().Select(p => p.Name).ToHashSet(StringComparer.Ordinal);
            Check(fields.SetEquals(["schemaVersion", "id", "displayName", "profile", "protocolVersion", "createdAt", "device", "tickets"]), "migration remains explicit instance whitelist");
            var targetSettings = Settings(Path.Combine(root, "migration-target"));
            var target = new FileInstanceStore(targetSettings);
            var restored = migration.Decrypt(encrypted, password);
            try
            {
                await migration.ImportAsync(target, restored);
                Check(restored.Device == record.Device && restored.Tickets.Values["A1"].SequenceEqual(record.Tickets.Values["A1"]), "migration identity/tickets preserved");
            }
            finally { MigrationService.ClearSensitive(restored); }
            Check(!File.Exists(Path.Combine(targetSettings.DataDirectory, "onebot-connections.json")), "migration does not copy connection file");
            using var targetConnections = new FileOneBotConnectionStore(targetSettings);
            Check(targetConnections.Snapshot().Count == 0, "independent destination has no connection configs");
        }
        finally { CryptographicOperations.ZeroMemory(payload); MigrationService.ClearSensitive(source); }
    }

    private static async Task CheckAtomicFailureAsync(FileOneBotConnectionStore store, ClientSettings settings)
    {
        var config = store.Snapshot().First();
        var before = store.Snapshot().ToArray();
        string path = Path.Combine(settings.DataDirectory, "onebot-connections.json");
        var bytes = File.ReadAllBytes(path);
        using (var canceled = new CancellationTokenSource())
        {
            canceled.Cancel();
            await ThrowsAsync<OperationCanceledException>(() => store.SaveAsync(config with { Name = "canceled" }, config.Revision, canceled.Token));
        }
        if (OperatingSystem.IsWindows())
        {
            using (var held = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                await ThrowsIoAsync(() => store.DeleteAsync(config.Id, config.Revision));
        }
        Check(before.SequenceEqual(store.Snapshot()) && bytes.SequenceEqual(File.ReadAllBytes(path)), "failed delete/cancel leave complete original memory and file");
        Check(!Directory.EnumerateFiles(settings.DataDirectory, "*.tmp").Any(), "failed delete cleans temporary");
    }

    private static async Task CheckPortableCommitFailureAsync(string root)
    {
        var settings = Settings(Path.Combine(root, "commit-failure"));
        using var store = new FileOneBotConnectionStore(settings);
        string blocked = Path.Combine(settings.DataDirectory, "onebot-connections.json");
        Directory.CreateDirectory(blocked);
        string sentinel = Path.Combine(blocked, "sentinel");
        await File.WriteAllTextAsync(sentinel, "original");
        var config = new OneBotConnection { Id = "blocked", Name = "blocked", InstanceId = "bound-instance", Kind = "http_api", AccessToken = Convert.ToHexString(RandomNumberGenerator.GetBytes(24)) };
        await ThrowsIoAsync(() => store.SaveAsync(config, null));
        Check(store.Snapshot().Count == 0 && await File.ReadAllTextAsync(sentinel) == "original", "portable commit failure preserves old state");
        Check(!Directory.EnumerateFiles(settings.DataDirectory, "*.tmp").Any(), "portable failure cleans temporary");
    }

    private static AdminAuth CreateAuth(ClientSettings settings, out string password)
    {
        string? oldUser = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME");
        string? oldPassword = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD");
        password = Convert.ToHexString(RandomNumberGenerator.GetBytes(24));
        try
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", "onebot-check");
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", password);
            return new AdminAuth(settings);
        }
        finally
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", oldUser);
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", oldPassword);
        }
    }
    private static ClientSettings Settings(string path) => new() { DataDirectory = path, AdminOrigin = Origin };
    private static JsonObject Create(string name, string kind, string instance, string token) => new()
    {
        ["name"] = name, ["instanceId"] = instance, ["kind"] = kind, ["enabled"] = true,
        ["host"] = "127.0.0.1", ["port"] = 32101, ["accessToken"] = token,
        ["url"] = kind == "reverse_ws" ? "wss://never-connect.invalid/socket" : kind == "http_post" ? "https://never-connect.invalid/events" : ""
    };
    private static JsonObject Update(OneBotConnection c) => new()
    {
        ["name"] = c.Name, ["instanceId"] = c.InstanceId, ["kind"] = c.Kind, ["enabled"] = c.Enabled,
        ["host"] = c.Host, ["port"] = c.Port, ["url"] = c.Url, ["revision"] = c.Revision,
        ["heartbeatSeconds"] = c.HeartbeatSeconds, ["reconnectSeconds"] = c.ReconnectSeconds,
        ["requestTimeoutSeconds"] = c.RequestTimeoutSeconds, ["reportSelfMessage"] = c.ReportSelfMessage
    };
    private static async Task<JsonNode?> ExpectAsync(HttpResponseMessage response, HttpStatusCode expected, IEnumerable<string> secrets, string? code = null)
    {
        string text = await response.Content.ReadAsStringAsync();
        CheckNoSecrets(text, secrets); // Never put raw response bodies/secrets into assertion messages.
        Check(response.StatusCode == expected, $"expected HTTP {(int)expected}, received {(int)response.StatusCode}; expected code {code ?? "success"}");
        Check(response.Headers.CacheControl?.NoStore == true, "admin response no-store");
        var node = JsonNode.Parse(text);
        if (code is not null) Check(node?["error"]?.GetValue<string>() == code, "expected error " + code);
        if (response.IsSuccessStatusCode) CheckSecretFields(node);
        return node;
    }
    private static void CheckSecretFields(JsonNode? node)
    {
        if (node is JsonObject obj)
            foreach (var (key, value) in obj)
            {
                Check(!key.Equals("accessToken", StringComparison.OrdinalIgnoreCase) && !key.Equals("httpSecret", StringComparison.OrdinalIgnoreCase), "raw secret property absent");
                CheckSecretFields(value);
            }
        else if (node is JsonArray array) foreach (var child in array) CheckSecretFields(child);
    }
    private static void CheckNoSecrets(string text, IEnumerable<string> secrets)
    { foreach (var secret in secrets) if (secret.Length != 0) Check(!text.Contains(secret, StringComparison.Ordinal), "secret absent from outward payload"); }
    private static byte[] OpenPayload(byte[] data, string password)
    {
        int length = BinaryPrimitives.ReadInt32BigEndian(data.AsSpan(44, 4));
        byte[] plaintext = new byte[length];
        byte[] key = Rfc2898DeriveBytes.Pbkdf2(Encoding.UTF8.GetBytes(password), data.AsSpan(16, 16), MigrationService.Pbkdf2Iterations, HashAlgorithmName.SHA256, 32);
        try
        {
            using var aes = new AesGcm(key, 16);
            aes.Decrypt(data.AsSpan(32, 12), data.AsSpan(48, length), data.AsSpan(48 + length, 16), plaintext, data.AsSpan(0, 48));
            return plaintext;
        }
        catch { CryptographicOperations.ZeroMemory(plaintext); throw; }
        finally { CryptographicOperations.ZeroMemory(key); }
    }
    private static void CheckPermissions(string path, bool directory)
    {
        if (OperatingSystem.IsWindows())
        {
            FileSystemSecurity acl = directory ? new DirectoryInfo(path).GetAccessControl() : new FileInfo(path).GetAccessControl();
            var sid = WindowsIdentity.GetCurrent().User!;
            Check(acl.AreAccessRulesProtected, "protected private ACL");
            var rules = acl.GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>().ToArray();
            Check(rules.Length != 0, "private ACL not empty");
            foreach (var rule in rules)
                Check(rule.IdentityReference == sid && rule.AccessControlType == AccessControlType.Allow && !rule.IsInherited, "current-user-only ACL");
        }
        else Check(File.GetUnixFileMode(path) == (UnixFileMode.UserRead | UnixFileMode.UserWrite | (directory ? UnixFileMode.UserExecute : 0)), "Unix 0700/0600");
    }
    private static void Check(bool condition, string message) { if (!condition) throw new Exception("ONEBOT_CONNECTION_CHECK: " + message); }
    private static async Task ThrowsAsync<T>(Func<Task> action) where T : Exception
    { try { await action(); } catch (T) { return; } throw new Exception("EXPECTED_" + typeof(T).Name); }
    private static async Task ThrowsIoAsync(Func<Task> action)
    { try { await action(); } catch (IOException) { return; } catch (UnauthorizedAccessException) { return; } throw new Exception("EXPECTED_IO_FAILURE"); }
    private sealed record Applied(string Id, bool Present, long? Revision, bool Cancellable);
    private sealed class RecordingManager(IOneBotConnectionStore store) : IOneBotConnectionManager
    {
        public ConcurrentQueue<Applied> Calls { get; } = new();
        public Task ApplyAsync(string id, CancellationToken ct = default)
        {
            var saved = store.Snapshot().SingleOrDefault(x => x.Id == id);
            Calls.Enqueue(new(id, saved is not null, saved?.Revision, ct.CanBeCanceled));
            return Task.CompletedTask;
        }
    }
    private sealed class RecordedEvents : IEventSink
    {
        public ConcurrentQueue<string> Items { get; } = new();
        public void Qq(QqLog entry) { }
        public void Publish(string kind, string? instanceId, JsonNode data) => Items.Enqueue(data.ToJsonString());
        public void OneBot(string instanceId, JsonObject data) => Items.Enqueue(data.ToJsonString());
    }
}
