using System.Buffers.Binary;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;
using Tong.Bot.Storage;

namespace Tong.Bot.Tests;

// Standalone checks: the shared test program calls RunAsync; no xUnit or runtime/network dependency.
public static class StorageChecks
{
    private const string Password = "independent-migration-password-2026";

    public static async Task RunAsync()
    {
        var root = Path.Combine(Path.GetTempPath(), "tong-storage-checks-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            CheckDevices();
            var sourcePath = Path.Combine(root, "source");
            var targetPath = Path.Combine(root, "independent-target");
            var source = new FileInstanceStore(Settings(sourcePath));
            var target = new FileInstanceStore(Settings(targetPath));
            var original = Sample();
            await source.SaveAsync(original, overwrite: false);
            var saved = await source.GetAsync(original.Id);
            Equal(original, saved, "initial save");
            Equal(original, await new FileInstanceStore(Settings(sourcePath)).GetAsync(original.Id), "restart identity");
            var sourceFile = Path.Combine(sourcePath, "instances", original.Id + ".json");
            var sourceBytes = await File.ReadAllBytesAsync(sourceFile);
            CheckPermissions(sourcePath, directory: true);
            CheckPermissions(Path.Combine(sourcePath, "instances"), directory: true);
            CheckPermissions(sourceFile, directory: false);
            CheckPermissions(Path.Combine(sourcePath, "instances", ".store.lock"), directory: false);
            var migration = new MigrationService();
            var before = DateTimeOffset.UtcNow;
            var encrypted = migration.Encrypt(saved, Password);
            var exported = OpenPayload(encrypted);
            Check(exported["clientCompatibility"]!.GetValue<string>() == MigrationService.ClientCompatibility, "client compatibility metadata");
            var exportedAt = exported["exportedAt"]!.GetValue<DateTimeOffset>();
            Check(exportedAt >= before && exportedAt <= DateTimeOffset.UtcNow && exportedAt != original.CreatedAt, "true export timestamp");
            Check(!encrypted.SequenceEqual(migration.Encrypt(saved, Password)), "salt and nonce freshness");
            var restored = migration.Decrypt(encrypted, Password);
            Equal(original, restored, "decrypt identity");
            await migration.ImportAsync(target, restored);
            Equal(original, await target.GetAsync(original.Id), "independent directory import");
            Equal(original, await new FileInstanceStore(Settings(targetPath)).GetAsync(original.Id), "import restart identity");
            Check((await target.ListAsync()).Count == 1, "list ignores lock/temp files");
            Check(Enumerable.SequenceEqual(sourceBytes, await File.ReadAllBytesAsync(sourceFile)), "source unmodified");
            var targetFile = Path.Combine(targetPath, "instances", original.Id + ".json");
            CheckPermissions(targetPath, directory: true);
            CheckPermissions(Path.Combine(targetPath, "instances"), directory: true);
            CheckPermissions(targetFile, directory: false);
            var targetBytes = await File.ReadAllBytesAsync(targetFile);
            var replacement = restored with { DisplayName = "replacement" };
            await RejectAsync(() => migration.ImportAsync(target, replacement), "instance_conflict");
            Check(Enumerable.SequenceEqual(targetBytes, await File.ReadAllBytesAsync(targetFile)), "conflict preserves target bytes");
            await CheckWriteFailureAsync(target, replacement, targetPath, targetFile, targetBytes);
            using (var canceled = new CancellationTokenSource())
            {
                canceled.Cancel();
                await ThrowsAsync<OperationCanceledException>(() => migration.ImportAsync(target, replacement, true, canceled.Token));
            }
            Check(Enumerable.SequenceEqual(targetBytes, await File.ReadAllBytesAsync(targetFile)), "cancellation preserves target");
            await migration.ImportAsync(target, replacement, overwrite: true);
            Equal(replacement, await target.GetAsync(original.Id), "explicit overwrite");
            CheckPermissions(targetFile, directory: false);
            var mac = Sample() with { Id = "mac-check", Profile = Profiles.Mac, Device = DeviceFactory.Create(Profiles.Mac) with { Bound = true } };
            await RejectAsync(() => migration.ImportAsync(target, mac), "migration_identity_conflict");
            mac = mac with { Tickets = mac.Tickets with { Uin = 987654321, Uid = "u_independent_mac_account" } };
            await source.SaveAsync(mac);
            await migration.ImportAsync(target, migration.Decrypt(migration.Encrypt(await source.GetAsync(mac.Id), Password), Password));
            Equal(mac, await target.GetAsync(mac.Id), "Mac binding and identity preserved");
            var empty = original with { Id = "empty-check", Tickets = new LoginTickets(), Device = original.Device with { Bound = false } };
            Equal(empty, migration.Decrypt(migration.Encrypt(empty, Password), Password), "empty new device migration");
            var sparse = original with { Tickets = original.Tickets with { Values = new Dictionary<string, byte[]> { ["A1"] = [] } } };
            Equal(sparse, migration.Decrypt(migration.Encrypt(sparse, Password), Password), "absent versus empty ticket preservation");
            await CheckConcurrencyAsync(targetPath, original);
            await CheckStrictStorageAsync(root, source, original);
            CheckMigrationValidation(migration, original, encrypted);
            var preview = JsonSerializer.Serialize(migration.Preview(original));
            foreach (var sensitive in new[] { original.Id, original.DisplayName, original.Device.Name, original.Device.GuidHex,
                original.Device.AndroidId, original.Device.SignDeviceId, original.Tickets.Uid, original.Tickets.Nickname,
                original.Tickets.Uin.ToString(System.Globalization.CultureInfo.InvariantCulture), Convert.ToBase64String(original.Tickets.Values["A1"]) })
                Check(!preview.Contains(sensitive, StringComparison.Ordinal), "preview masks " + sensitive.Length);
            var payload = exported.ToJsonString();
            foreach (var forbidden in new[] { "signToken", "apiToken", "adminToken", "password", "context", "lease", "socket", "generation", "chatLog", "psKey", "state", "values" })
                Check(!payload.Contains('"' + forbidden + '"', StringComparison.OrdinalIgnoreCase), "export excludes " + forbidden);
            var ticketKeys = exported["instance"]!["tickets"]!.AsObject().Select(p => p.Key).ToHashSet(StringComparer.OrdinalIgnoreCase);
            Check(ticketKeys.SetEquals(InstanceValidation.TicketNames.Concat(["uin", "uid", "nickname"])), "explicit ticket DTO fields");
            await target.DeleteAsync(original.Id);
            await target.DeleteAsync(original.Id);
            await RejectAsync(() => target.GetAsync(original.Id), "instance_not_found");
            Console.WriteLine("PASS storage: independent directories, identity, atomic conflict/write failure/overwrite, concurrency, private permissions, strict DTO, migration authentication/compatibility/preview");
        }
        finally
        {
            // Delete only this run's freshly created, canonical temp directory.
            var full = Path.GetFullPath(root);
            var parent = Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (!full.StartsWith(parent, StringComparison.OrdinalIgnoreCase) || !Path.GetFileName(full).StartsWith("tong-storage-checks-", StringComparison.Ordinal))
                throw new Exception("UNSAFE_TEST_CLEANUP");
            Directory.Delete(full, recursive: true);
        }
    }

    private static void CheckDevices()
    {
        var identities = new HashSet<string>(StringComparer.Ordinal);
        for (var i = 0; i < 128; i++)
        {
            var d = DeviceFactory.Create(Profiles.Linux);
            Check(d.Name.Length == 9 && d.Name.StartsWith("Tong-", StringComparison.Ordinal) && d.Name[5..].All(c => c is >= 'a' and <= 'z' or >= '0' and <= '9'), "device name format");
            Check(d.Model == d.Name && d.GuidHex == d.SignDeviceId && identities.Add(d.GuidHex), "fresh stable CSPRNG identity");
            InstanceValidation.Validate(Sample() with { Device = d });
        }
        var mac = DeviceFactory.Create(Profiles.Mac);
        Check(mac.Model == "Macmini8,1", "reference Mac model");
        InstanceValidation.Validate(Sample() with { Profile = Profiles.Mac, Device = mac });
        Reject(() => DeviceFactory.Create(Profiles.Mac, "MacBookPro"), "mac_device_model_invalid");
        Reject(() => DeviceFactory.Create("unknown"), "profile_invalid");
        var name64 = new string('中', 21) + "a";
        Check(DeviceFactory.CreateNamed(Profiles.Linux, name64).Name == name64, "UTF8 name 64 byte boundary");
        Reject(() => DeviceFactory.CreateNamed(Profiles.Linux, name64 + "a"), "device_name_invalid");
        Reject(() => DeviceFactory.Create(Profiles.Linux, name64 + "a"), "device_model_invalid");
        Reject(() => DeviceFactory.CreateNamed(Profiles.Linux, "broken\ud800"), "device_name_invalid");
    }

    private static async Task CheckWriteFailureAsync(FileInstanceStore target, InstanceRecord replacement, string targetPath, string file, byte[] originalBytes)
    {
        if (OperatingSystem.IsWindows())
        {
            // Real Windows rename failure: a reader denies delete-sharing while a complete temp is staged.
            using (var held = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read))
                await ThrowsIoAsync(() => target.SaveAsync(replacement));
            Check(Enumerable.SequenceEqual(originalBytes, await File.ReadAllBytesAsync(file)), "failed atomic replace preserves exact original");
            Check(!Directory.EnumerateFiles(Path.Combine(targetPath, "instances"), "*.tmp").Any(), "failed replace cleans staged file");
        }
        // Portable real commit failure: a non-empty directory occupies the destination; all old instances survive.
        var blockedId = "blocked";
        var blocked = Path.Combine(targetPath, "instances", blockedId + ".json");
        Directory.CreateDirectory(blocked);
        await File.WriteAllTextAsync(Path.Combine(blocked, "sentinel"), "original");
        await ThrowsIoAsync(() => target.SaveAsync(replacement with { Id = blockedId }));
        Check(Enumerable.SequenceEqual(originalBytes, await File.ReadAllBytesAsync(file)), "write failure preserves existing state");
        Check(await File.ReadAllTextAsync(Path.Combine(blocked, "sentinel")) == "original", "failed commit leaves destination intact");
        Check(!Directory.EnumerateFiles(Path.Combine(targetPath, "instances"), "*.tmp").Any(), "failed commit cleans temporary");
        File.Delete(Path.Combine(blocked, "sentinel"));
        Directory.Delete(blocked);
    }

    private static async Task CheckConcurrencyAsync(string directory, InstanceRecord record)
    {
        async Task<bool> TryCreate()
        {
            try { await new FileInstanceStore(Settings(directory)).SaveAsync(record with { Id = "race" }, false); return true; }
            catch (ClientFault e) when (e.Code == "instance_conflict") { return false; }
        }
        var outcomes = await Task.WhenAll(Enumerable.Range(0, 8).Select(_ => Task.Run(TryCreate)));
        Check(outcomes.Count(success => success) == 1, "separate stores serialize create conflicts");
        var reader = new FileInstanceStore(Settings(directory));
        Equal(record with { Id = "race" }, await reader.GetAsync("race"), "concurrent committed record");
        await reader.DeleteAsync("race");
    }

    private static async Task CheckStrictStorageAsync(string root, FileInstanceStore source, InstanceRecord record)
    {
        foreach (var invalidId in new[] { "../escape", "CON", "con", "com1", "a/b", "a\\b", "A", "..", "x.", "" })
            await RejectAsync(() => source.GetAsync(invalidId), "instance_id_invalid");
        var badTickets = new Dictionary<string, byte[]>(record.Tickets.Values) { ["signToken"] = [1, 2, 3] };
        badTickets.Remove("SKey");
        await RejectAsync(() => source.SaveAsync(record with { Tickets = record.Tickets with { Values = badTickets } }), "ticket_field_forbidden");
        var bad = new FileInstanceStore(Settings(Path.Combine(root, "bad")));
        await bad.SaveAsync(record);
        var path = Path.Combine(root, "bad", "instances", record.Id + ".json");
        var good = await File.ReadAllTextAsync(path);
        await File.WriteAllTextAsync(path, good.Replace("\"schemaVersion\":1", "\"schemaVersion\":1,\"schemaVersion\":1", StringComparison.Ordinal));
        await RejectAsync(() => bad.GetAsync(record.Id), "instance_json_invalid");
        await File.WriteAllTextAsync(path, good.Replace("\"schemaVersion\":1", "\"schemaVersion\":99", StringComparison.Ordinal));
        await RejectAsync(() => bad.GetAsync(record.Id), "instance_version_unsupported");
        await File.WriteAllTextAsync(path, good.Replace("\"schemaVersion\":1", "\"schemaVersion\":1,\"runtime\":{}", StringComparison.Ordinal));
        await RejectAsync(() => bad.GetAsync(record.Id), "instance_json_invalid");
        await File.WriteAllBytesAsync(path, new byte[InstanceValidation.MaxRecordBytes + 1]);
        await RejectAsync(() => bad.GetAsync(record.Id), "instance_size_invalid");
    }

    private static void CheckMigrationValidation(MigrationService migration, InstanceRecord original, byte[] encrypted)
    {
        Reject(() => migration.Decrypt(encrypted, "definitely-wrong-password"), "migration_authentication_failed");
        foreach (var index in new[] { 16, 32, 48, encrypted.Length - 1 })
        {
            var changed = encrypted.ToArray(); changed[index] ^= 1;
            Reject(() => migration.Decrypt(changed, Password), "migration_authentication_failed");
        }
        var version = encrypted.ToArray(); version[8] = 2;
        Reject(() => migration.Decrypt(version, Password), "migration_version_unsupported");
        var cost = encrypted.ToArray(); BinaryPrimitives.WriteInt32BigEndian(cost.AsSpan(12, 4), int.MaxValue);
        Reject(() => migration.Decrypt(cost, Password), "migration_kdf_unsupported");
        BinaryPrimitives.WriteInt32BigEndian(cost.AsSpan(12, 4), 599_999);
        Reject(() => migration.Decrypt(cost, Password), "migration_kdf_unsupported");
        Reject(() => migration.Decrypt(encrypted[..^1], Password), "migration_format_invalid");
        Reject(() => migration.Decrypt([.. encrypted, 0], Password), "migration_format_invalid");
        Reject(() => migration.Decrypt(new byte[MigrationService.MaxFileBytes + 1], Password), "migration_size_invalid");
        Reject(() => migration.Encrypt(original, "short"), "migration_password_invalid");
        Reject(() => migration.Encrypt(original, new string('中', 400)), "migration_password_invalid");
        var payload = OpenPayload(encrypted);
        void BadPayload(Action<JsonObject> change, string code)
        {
            var changed = (JsonObject)payload.DeepClone(); change(changed);
            Reject(() => migration.Decrypt(SealPayload(encrypted, changed.ToJsonString()), Password), code);
        }
        BadPayload(p => p["clientCompatibility"] = "tong.bot/999", "migration_client_incompatible");
        BadPayload(p => p["schemaVersion"] = 2, "migration_version_unsupported");
        BadPayload(p => p.Remove("clientCompatibility"), "migration_json_invalid");
        BadPayload(p => p["exportedAt"] = DateTimeOffset.UnixEpoch, "migration_export_time_invalid");
        BadPayload(p => p["exportedAt"] = DateTimeOffset.UtcNow.AddDays(1), "migration_export_time_invalid");
        BadPayload(p => p["instance"]!["schemaVersion"] = 2, "instance_version_unsupported");
        BadPayload(p => p["instance"]!["protocolVersion"] = "00000", "protocol_version_unsupported");
        BadPayload(p => p["instance"]!["profile"] = "unsupported", "profile_invalid");
        BadPayload(p => p["instance"]!["device"]!["guidHex"] = "oops", "device_identity_invalid");
        BadPayload(p => { p["instance"]!["profile"] = Profiles.Mac; p["instance"]!["device"]!["model"] = "MacBookPro"; }, "mac_device_model_invalid");
        BadPayload(p => p["instance"]!["tickets"]!["adminToken"] = "hidden", "migration_json_invalid");
        BadPayload(p => p["instance"]!["tickets"]!["a1Key"] = "AA==", "ticket_key_size_invalid");
        BadPayload(p => p["instance"]!["tickets"]!["a1"] = new string('x', 30_000), "ticket_size_invalid");
        BadPayload(p => p["instance"]!["tickets"]!["a1"] = "###", "migration_json_invalid");
        BadPayload(p => p["instance"]!["device"]!["name"] = new string('中', 22), "device_name_invalid");
        BadPayload(p => p["instance"]!["device"] = null, "instance_invalid");
        BadPayload(p => p["instance"]!["tickets"]!["uin"] = -1, "account_invalid");
        var duplicate = payload.ToJsonString().Replace("\"schemaVersion\":1", "\"schemaVersion\":1,\"schemaVersion\":1", StringComparison.Ordinal);
        Reject(() => migration.Decrypt(SealPayload(encrypted, duplicate), Password), "migration_json_invalid");
    }

    // Independent envelope fixture helpers authenticate mutated plaintext to exercise schema/version validation.
    private static JsonObject OpenPayload(byte[] data)
    {
        var length = BinaryPrimitives.ReadInt32BigEndian(data.AsSpan(44, 4));
        var plaintext = new byte[length];
        var key = Rfc2898DeriveBytes.Pbkdf2(Encoding.UTF8.GetBytes(Password), data.AsSpan(16, 16), 600_000, HashAlgorithmName.SHA256, 32);
        try
        {
            using var aes = new AesGcm(key, 16);
            aes.Decrypt(data.AsSpan(32, 12), data.AsSpan(48, length), data.AsSpan(48 + length, 16), plaintext, data.AsSpan(0, 48));
            return JsonNode.Parse(plaintext)!.AsObject();
        }
        finally { CryptographicOperations.ZeroMemory(key); CryptographicOperations.ZeroMemory(plaintext); }
    }

    private static byte[] SealPayload(byte[] original, string payload)
    {
        var plaintext = Encoding.UTF8.GetBytes(payload);
        var result = new byte[48 + plaintext.Length + 16];
        original.AsSpan(0, 48).CopyTo(result);
        RandomNumberGenerator.Fill(result.AsSpan(16, 28));
        BinaryPrimitives.WriteInt32BigEndian(result.AsSpan(44, 4), plaintext.Length);
        var key = Rfc2898DeriveBytes.Pbkdf2(Encoding.UTF8.GetBytes(Password), result.AsSpan(16, 16), 600_000, HashAlgorithmName.SHA256, 32);
        try
        {
            using var aes = new AesGcm(key, 16);
            aes.Encrypt(result.AsSpan(32, 12), plaintext, result.AsSpan(48, plaintext.Length), result.AsSpan(48 + plaintext.Length, 16), result.AsSpan(0, 48));
            return result;
        }
        finally { CryptographicOperations.ZeroMemory(key); CryptographicOperations.ZeroMemory(plaintext); }
    }

    private static void CheckPermissions(string path, bool directory)
    {
        if (OperatingSystem.IsWindows())
        {
            FileSystemSecurity acl = directory ? new DirectoryInfo(path).GetAccessControl() : new FileInfo(path).GetAccessControl();
            var sid = WindowsIdentity.GetCurrent().User!;
            Check(acl.AreAccessRulesProtected, "protected Windows ACL");
            var rules = acl.GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>().ToArray();
            Check(rules.Length > 0, "Windows ACL has current user");
            foreach (var rule in rules)
                Check(rule.IdentityReference == sid && rule.AccessControlType == AccessControlType.Allow && !rule.IsInherited, "current-user-only Windows ACL");
        }
        else
        {
            var expected = UnixFileMode.UserRead | UnixFileMode.UserWrite | (directory ? UnixFileMode.UserExecute : 0);
            Check(File.GetUnixFileMode(path) == expected, "Unix 0700/0600 modes");
        }
    }

    private static ClientSettings Settings(string path) => new() { DataDirectory = path, AdminOrigin = "http://127.0.0.1:8080" };
    private static InstanceRecord Sample() => new()
    {
        Id = "storage-check-record", DisplayName = "private display name", Profile = Profiles.Linux,
        Device = DeviceFactory.Create(Profiles.Linux) with { Bound = true },
        CreatedAt = new DateTimeOffset(2025, 1, 2, 3, 4, 5, TimeSpan.Zero),
        Tickets = new LoginTickets
        {
            Uin = 123456789, Uid = "u_private_account", Nickname = "private nickname",
            Values = InstanceValidation.TicketNames.ToDictionary(k => k, _ => RandomNumberGenerator.GetBytes(16), StringComparer.Ordinal)
        }
    };

    private static void Equal(InstanceRecord expected, InstanceRecord actual, string label)
    {
        Check(expected.Id == actual.Id && expected.DisplayName == actual.DisplayName && expected.Profile == actual.Profile &&
            expected.ProtocolVersion == actual.ProtocolVersion && expected.CreatedAt == actual.CreatedAt && expected.Device == actual.Device &&
            expected.Tickets.Uin == actual.Tickets.Uin && expected.Tickets.Uid == actual.Tickets.Uid && expected.Tickets.Nickname == actual.Tickets.Nickname &&
            expected.Tickets.Values.Count == actual.Tickets.Values.Count && expected.Tickets.Values.All(p => actual.Tickets.Values.TryGetValue(p.Key, out var v) && p.Value.SequenceEqual(v)), label);
    }
    private static void Check(bool condition, string label) { if (!condition) throw new Exception("STORAGE_CHECK_FAILED: " + label); }
    private static void Reject(Action action, string code)
    {
        try { action(); } catch (ClientFault e) when (e.Code == code) { return; }
        throw new Exception("EXPECTED_FAULT: " + code);
    }
    private static async Task RejectAsync(Func<Task> action, string code)
    {
        try { await action(); } catch (ClientFault e) when (e.Code == code) { return; }
        throw new Exception("EXPECTED_FAULT: " + code);
    }
    private static async Task ThrowsAsync<T>(Func<Task> action) where T : Exception
    {
        try { await action(); } catch (T) { return; }
        throw new Exception("EXPECTED_EXCEPTION: " + typeof(T).Name);
    }
    private static async Task ThrowsIoAsync(Func<Task> action)
    {
        try { await action(); } catch (IOException) { return; } catch (UnauthorizedAccessException) { return; }
        throw new Exception("EXPECTED_IO_FAILURE");
    }
}
