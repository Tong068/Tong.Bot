using System.Net;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Tong.Bot.Domain;
using Tong.Bot.Security;
using Tong.Bot.Storage;
using Tong.Bot.Web;

namespace Tong.Bot.Tests;

public static class MigrationIntegrationChecks
{
    private const string Password = "integration-migration-passphrase";
    private const string Origin = "http://127.0.0.1:18099";

    public static async Task RunAsync()
    {
        CheckPreviewOwnership();
        var root = Path.Combine(Path.GetTempPath(), "tong-migration-integration-" + Guid.NewGuid().ToString("N"));
        var settings = new ClientSettings { DataDirectory = root, AdminOrigin = Origin };
        var previousUser = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME");
        var previousPassword = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD");
        var adminPassword = Convert.ToHexString(RandomNumberGenerator.GetBytes(24));
        AdminAuth auth;
        try
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", "migration-check");
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", adminPassword);
            auth = new AdminAuth(settings);
        }
        finally
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", previousUser);
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", previousPassword);
        }
        var session = await auth.LoginAsync("migration-check", adminPassword, default);
        var store = new ObservedStore(new FileInstanceStore(settings));
        var runtime = new OfflineRuntime(store);
        var previews = new MigrationPreviews();
        var migration = new MigrationService();
        var builder = WebApplication.CreateBuilder();
        builder.WebHost.UseUrls("http://127.0.0.1:0");
        builder.Logging.ClearProviders();
        builder.Services.AddSingleton(settings);
        builder.Services.AddSingleton(auth);
        builder.Services.AddHttpContextAccessor();
        builder.Services.AddSingleton<OperationGate>();
        builder.Services.AddSingleton<IInstanceStore>(store);
        builder.Services.AddSingleton<IRuntimeManager>(runtime);
        builder.Services.AddSingleton(previews);
        builder.Services.AddSingleton(migration);
        builder.Services.AddSingleton<IEventSink, NullEvents>();
        builder.Services.AddSingleton<AuditTrail>();
        await using var app = builder.Build();
        app.UseTongGuard();
        app.MapGroup("/admin/api").MapMigration();
        await app.StartAsync();
        using var http = new HttpClient(new HttpClientHandler { UseCookies = false }) { BaseAddress = new Uri(app.Urls.Single()), Timeout = TimeSpan.FromSeconds(20) };
        http.DefaultRequestHeaders.Add("Cookie", AdminAuth.CookieName + "=" + session.Id);
        http.DefaultRequestHeaders.Add("Origin", Origin);
        http.DefaultRequestHeaders.Add("X-Tong-Admin", "1");
        http.DefaultRequestHeaders.Add("X-CSRF-Token", session.Csrf);
        try
        {
            var record = Record("source", 123456789);
            var ciphertext = migration.Encrypt(record, Password);
            async Task<JsonObject> Preview(byte[]? data = null, string password = Password)
            {
                using var form = Form(data ?? ciphertext, password);
                using var response = await http.PostAsync("/admin/api/migration/preview", form);
                await Expect(response, HttpStatusCode.OK);
                return (await response.Content.ReadFromJsonAsync<JsonObject>())!;
            }
            async Task<HttpResponseMessage> Import(string token, string? overwrite = null)
                => await http.PostAsJsonAsync("/admin/api/migration/import", new { previewId = token, overwriteId = overwrite });
            var preview = await Preview();
            string token = preview["previewId"]!.GetValue<string>();
            Check(preview["deviceName"]!.GetValue<string>() == record.Device.Name && preview["deviceModel"]!.GetValue<string>() == record.Device.Model, "real device name/model shown");
            Check(preview["account"]!.GetValue<string>() != record.Tickets.Uin.ToString() && !preview.ToJsonString().Contains(Convert.ToBase64String(record.Tickets.Values["A1"])), "account masked and tickets absent");

            // Two existing conflicts: covering the first must never conceal the second or stop either runtime.
            await store.SaveAsync(record with { Id = "a" }, false);
            await store.SaveAsync(Record("b", record.Tickets.Uin), false);
            using (var response = await Import(token, "a")) await Expect(response, HttpStatusCode.Conflict, "MIGRATION_INSTANCE_CONFLICT");
            Check(runtime.StopCalls == 0 && store.ImportCalls == 0, "all conflicts before mutation");
            Check(AllZero(store.LastList!), "conflict list tickets cleared");
            var retained = previews.Peek(token, session.Id);
            Check(retained.Tickets.Values["A1"].SequenceEqual(record.Tickets.Values["A1"]), "failed import keeps intact preview");
            MigrationService.ClearSensitive(retained);
            await store.DeleteAsync("b");
            foreach (var state in new[] { "waiting_scan", "waiting_confirm", "logging_in", "restoring", "disconnected", "error", "unknown" })
            {
                runtime.State = state;
                using var response = await Import(token, "a");
                await Expect(response, HttpStatusCode.Conflict, "MIGRATION_TARGET_MUST_BE_STOPPED");
            }
            Check(runtime.StopCalls == 0 && store.ImportCalls == 0, "active/unknown states never stopped by import");
            runtime.State = "stopped";
            store.FailImport = true;
            using (var response = await Import(token, "a")) await Expect(response, HttpStatusCode.InternalServerError);
            Check(runtime.StopCalls == 0 && AllZero(store.LastCandidate!), "write failure clears request candidate without stop");
            retained = previews.Peek(token, session.Id);
            Check(retained.Tickets.Values["A1"].SequenceEqual(record.Tickets.Values["A1"]), "write failure is retryable");
            MigrationService.ClearSensitive(retained);
            store.FailImport = false;
            int reads = runtime.StatusReads;
            using (var response = await Import(token, "a")) await Expect(response, HttpStatusCode.OK);
            Check(runtime.StatusReads == reads + 1, "no fallible status read after commit");
            Check(AllZero(store.LastCandidate!) && AllZero(store.LastList!), "successful request secrets cleared");
            Reject(() => previews.Peek(token, session.Id), "MIGRATION_PREVIEW_EXPIRED");
            using (var response = await Import(token, "a")) await Expect(response, HttpStatusCode.Gone, "MIGRATION_PREVIEW_EXPIRED");
            var persisted = await store.GetAsync("a");
            Check(persisted.Device == record.Device && persisted.Tickets.Values["A1"].SequenceEqual(record.Tickets.Values["A1"]), "write and cleanup preserve persisted identity/tickets");
            MigrationService.ClearSensitive(persisted);
            token = (await Preview())["previewId"]!.GetValue<string>();
            using (var response = await Import(token)) await Expect(response, HttpStatusCode.Conflict, "MIGRATION_INSTANCE_CONFLICT");
            previews.Remove(token);

            var parallelRecord = Record("parallel", 987654321);
            var parallelFile = migration.Encrypt(parallelRecord, Password);
            string tokenA = (await Preview(parallelFile))["previewId"]!.GetValue<string>();
            string tokenB = (await Preview(parallelFile))["previewId"]!.GetValue<string>();
            var parallelResponses = await Task.WhenAll(Import(tokenA), Import(tokenB));
            try
            {
                Check(parallelResponses.Count(r => r.StatusCode == HttpStatusCode.OK) == 1 &&
                    parallelResponses.Count(r => r.StatusCode == HttpStatusCode.Conflict) == 1, "repeated previews cannot race into duplicate instances");
                string winner = parallelResponses[0].IsSuccessStatusCode ? tokenA : tokenB;
                string loser = winner == tokenA ? tokenB : tokenA;
                Reject(() => previews.Peek(winner, session.Id), "MIGRATION_PREVIEW_EXPIRED");
                retained = previews.Peek(loser, session.Id);
                Check(retained.Tickets.Values["A1"].SequenceEqual(parallelRecord.Tickets.Values["A1"]), "concurrent losing preview remains retryable");
                MigrationService.ClearSensitive(retained);
                previews.Remove(loser);
            }
            finally { foreach (var response in parallelResponses) response.Dispose(); }
            Check(runtime.StopCalls == 0, "concurrent imports do not implicitly stop instances");

            // Explicit Uin changes cannot bypass stable UID or sign-device identity conflicts.
            var uidConflict = Record("uid-conflict", 4444) with { Tickets = new LoginTickets { Uin = 4444, Uid = record.Tickets.Uid } };
            var signConflict = Record("sign-conflict", 5555) with { Device = DeviceFactory.Create(Profiles.Mac) with { SignDeviceId = record.Device.SignDeviceId } };
            foreach (var conflicting in new[] { uidConflict, signConflict })
            {
                token = (await Preview(migration.Encrypt(conflicting, Password)))["previewId"]!.GetValue<string>();
                using var response = await Import(token);
                await Expect(response, HttpStatusCode.Conflict, "MIGRATION_INSTANCE_CONFLICT");
                previews.Remove(token);
            }

            // Export validation must happen before SnapshotAsync (which can stop the source).
            using (var response = await http.PostAsJsonAsync("/admin/api/instances/a/export", new { password = "short", stopSource = true }))
                await Expect(response, HttpStatusCode.BadRequest, "migration_password_invalid");
            Check(runtime.SnapshotCalls == 0, "invalid export password cannot stop source");
            using (var response = await http.PostAsJsonAsync("/admin/api/instances/a/export", new { password = Password, stopSource = false }))
            {
                await Expect(response, HttpStatusCode.OK);
                var restored = migration.Decrypt(await response.Content.ReadAsByteArrayAsync(), Password);
                Check(restored.Device == record.Device, "actual export route format");
                MigrationService.ClearSensitive(restored);
            }
            Check(AllZero(runtime.LastSnapshot!), "export snapshot cleared");

            // Multipart limits apply to both known-length and chunked bodies, before parsing an unbounded form.
            using (var form = Form(new byte[MigrationService.MaxFileBytes + 1], Password))
            using (var response = await http.PostAsync("/admin/api/migration/preview", form))
                await Expect(response, HttpStatusCode.RequestEntityTooLarge, "MIGRATION_SIZE_INVALID");
            foreach (bool chunked in new[] { false, true })
            {
                using HttpContent content = chunked ? new ChunkedBody(AdminEndpoints.MaxMigrationRequestBytes + 1) : new ByteArrayContent(new byte[AdminEndpoints.MaxMigrationRequestBytes + 1]);
                content.Headers.ContentType = new("multipart/form-data"); content.Headers.ContentType.Parameters.Add(new("boundary", "check"));
                using var response = await http.PostAsync("/admin/api/migration/preview", content);
                await Expect(response, HttpStatusCode.RequestEntityTooLarge, "MIGRATION_SIZE_INVALID");
            }
            using (var form = Form(ciphertext, Password))
            {
                form.Add(new StringContent(Password), "password");
                using var response = await http.PostAsync("/admin/api/migration/preview", form);
                await Expect(response, HttpStatusCode.BadRequest);
            }
            using (var malformed = new StringContent("--broken\r\n", Encoding.ASCII))
            {
                malformed.Headers.ContentType = new("multipart/form-data"); malformed.Headers.ContentType.Parameters.Add(new("boundary", "check"));
                using var response = await http.PostAsync("/admin/api/migration/preview", malformed);
                await Expect(response, HttpStatusCode.BadRequest, "MIGRATION_FORM_INVALID");
            }
            using (var form = Form(ciphertext, "wrong-but-long-password"))
            using (var response = await http.PostAsync("/admin/api/migration/preview", form))
                await Expect(response, HttpStatusCode.BadRequest, "migration_authentication_failed");

            // Route auth/CSRF boundary is real; no live bot or sign service participates.
            http.DefaultRequestHeaders.Remove("X-CSRF-Token");
            using (var form = Form(ciphertext, Password))
            using (var response = await http.PostAsync("/admin/api/migration/preview", form))
                await Expect(response, HttpStatusCode.Forbidden, "ADMIN_CSRF_REJECTED");
            http.DefaultRequestHeaders.Add("X-CSRF-Token", session.Csrf);
            http.DefaultRequestHeaders.Remove("Origin"); http.DefaultRequestHeaders.Add("Origin", "http://foreign.example");
            using (var form = Form(ciphertext, Password))
            using (var response = await http.PostAsync("/admin/api/migration/preview", form))
                await Expect(response, HttpStatusCode.Forbidden, "ADMIN_ORIGIN_REJECTED");
            Console.WriteLine("PASS migration integration: actual HTTP routes, all conflicts before mutation, concurrent previews, stopped-state gate, retry/replay, independent preview arrays, export cleanup, bounded/chunked uploads, CSRF");
        }
        finally
        {
            await app.StopAsync();
            previews.Dispose();
            var full = Path.GetFullPath(root);
            var parent = Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (!full.StartsWith(parent, StringComparison.OrdinalIgnoreCase) || !Path.GetFileName(full).StartsWith("tong-migration-integration-", StringComparison.Ordinal))
                throw new Exception("UNSAFE_MIGRATION_TEST_CLEANUP");
            Directory.Delete(full, true);
        }
    }

    private static void CheckPreviewOwnership()
    {
        var time = new ManualTime();
        using var previews = new MigrationPreviews(time);
        var original = Record("ownership", 1234);
        var expected = original.Tickets.Values["A1"].ToArray();
        string id = previews.Put("session", original);
        MigrationService.ClearSensitive(original);
        var borrowed = previews.Peek(id, "session");
        Check(borrowed.Tickets.Values["A1"].SequenceEqual(expected), "put owns a deep copy");
        MigrationService.ClearSensitive(borrowed);
        var retry = previews.Peek(id, "session");
        Check(retry.Tickets.Values["A1"].SequenceEqual(expected), "request cleanup does not clear cache");
        previews.RemoveSession("session");
        Check(retry.Tickets.Values["A1"].SequenceEqual(expected), "logout does not clear in-flight copy");
        MigrationService.ClearSensitive(retry);
        var expiring = Record("expiring", 4321);
        id = previews.Put("session", expiring);
        borrowed = previews.Peek(id, "session");
        time.Advance(TimeSpan.FromMinutes(6));
        Reject(() => previews.Peek(id, "session"), "MIGRATION_PREVIEW_EXPIRED");
        Check(borrowed.Tickets.Values["A1"].SequenceEqual(expiring.Tickets.Values["A1"]), "expiry does not clear in-flight copy");
        MigrationService.ClearSensitive(borrowed);
        for (int i = 0; i < 8; i++) previews.Put("session", expiring);
        Reject(() => previews.Put("session", expiring), "MIGRATION_PREVIEW_LIMIT");
        Check(expiring.Tickets.Values["A1"].Any(b => b != 0), "capacity failure leaves caller ownership");
        MigrationService.ClearSensitive(expiring);
    }

    private static MultipartFormDataContent Form(byte[] bytes, string password)
    {
        var form = new MultipartFormDataContent();
        form.Add(new ByteArrayContent(bytes), "file", "state.tongstate");
        form.Add(new StringContent(password), "password");
        return form;
    }
    private static InstanceRecord Record(string id, long uin) => new()
    {
        Id = id, DisplayName = "migration integration", Profile = Profiles.Mac,
        Device = DeviceFactory.CreateNamed(Profiles.Mac, "Tong-test") with { Bound = true },
        Tickets = new() { Uin = uin, Uid = "u_" + uin, Values = new() { ["A1"] = RandomNumberGenerator.GetBytes(64) } }
    };
    private static bool AllZero(InstanceRecord record) => record.Tickets.Values.Values.All(v => v.All(b => b == 0));
    private static bool AllZero(IReadOnlyList<InstanceRecord> records) => records.All(AllZero);
    private static void Check(bool condition, string code) { if (!condition) throw new Exception("MIGRATION_INTEGRATION: " + code); }
    private static void Reject(Action action, string code)
    {
        try { action(); } catch (ClientFault e) when (e.Code == code) { return; }
        throw new Exception("EXPECTED_" + code);
    }
    private static async Task Expect(HttpResponseMessage response, HttpStatusCode status, string? code = null)
    {
        Check(response.StatusCode == status, $"expected HTTP {(int)status}, received {(int)response.StatusCode}: {await response.Content.ReadAsStringAsync()}");
        if (code is not null) Check((await response.Content.ReadFromJsonAsync<JsonObject>())?["error"]?.GetValue<string>() == code, "expected " + code);
    }
    private sealed class ManualTime : TimeProvider
    {
        private DateTimeOffset _now = DateTimeOffset.UtcNow;
        public override DateTimeOffset GetUtcNow() => _now;
        public void Advance(TimeSpan duration) => _now += duration;
    }
    private sealed class ChunkedBody(int length) : HttpContent
    {
        protected override bool TryComputeLength(out long size) { size = 0; return false; }
        protected override async Task SerializeToStreamAsync(Stream stream, TransportContext? context)
        {
            var block = new byte[4096];
            for (int offset = 0; offset < length; offset += block.Length)
                await stream.WriteAsync(block.AsMemory(0, Math.Min(block.Length, length - offset)));
        }
    }
    private sealed class ObservedStore(FileInstanceStore inner) : IInstanceStore, IAtomicInstanceImporter
    {
        public int ImportCalls;
        public bool FailImport;
        public InstanceRecord? LastCandidate;
        public IReadOnlyList<InstanceRecord>? LastList;
        public async Task<IReadOnlyList<InstanceRecord>> ListAsync(CancellationToken ct = default) => LastList = await inner.ListAsync(ct);
        public Task<InstanceRecord> GetAsync(string id, CancellationToken ct = default) => inner.GetAsync(id, ct);
        public Task SaveAsync(InstanceRecord record, bool overwrite = true, CancellationToken ct = default) => inner.SaveAsync(record, overwrite, ct);
        public Task DeleteAsync(string id, CancellationToken ct = default) => inner.DeleteAsync(id, ct);
        public Task ImportAsync(InstanceRecord record, bool overwrite = false, CancellationToken ct = default)
        {
            ImportCalls++; LastCandidate = record;
            return FailImport ? Task.FromException(new IOException("injected write failure")) : inner.ImportAsync(record, overwrite, ct);
        }
    }
    private sealed class OfflineRuntime(ObservedStore store) : IRuntimeManager
    {
        public int StopCalls, SnapshotCalls, StatusReads;
        public string State = "stopped";
        public InstanceRecord? LastSnapshot;
        public async Task<InstanceStatus> GetStatusAsync(string id, CancellationToken ct = default)
        {
            StatusReads++;
            var r = await store.GetAsync(id, ct);
            try { return new(r.Id, r.DisplayName, r.Profile, r.Device, r.Tickets.Uin, r.Tickets.Nickname, State, false, false, false, false, null, true); }
            finally { MigrationService.ClearSensitive(r); }
        }
        public Task<IReadOnlyList<InstanceStatus>> ListAsync(CancellationToken ct = default) => throw new NotSupportedException();
        public Task StartAsync(string id, CancellationToken ct = default) => throw new NotSupportedException();
        public Task StopAsync(string id, bool logout = false, CancellationToken ct = default) { StopCalls++; return Task.CompletedTask; }
        public Task<byte[]> GetQrAsync(string id, CancellationToken ct = default) => throw new NotSupportedException();
        public async Task<InstanceRecord> SnapshotAsync(string id, bool stopSource, CancellationToken ct = default)
        { SnapshotCalls++; return LastSnapshot = await store.GetAsync(id, ct); }
        public Task<JsonNode?> InvokeAsync(string id, string action, JsonObject parameters, CancellationToken ct = default) => throw new NotSupportedException();
    }
    private sealed class NullEvents : IEventSink
    {
        public void Qq(QqLog entry) { }
        public void Publish(string kind, string? instanceId, JsonNode data) { }
        public void OneBot(string instanceId, JsonObject data) { }
    }
}
