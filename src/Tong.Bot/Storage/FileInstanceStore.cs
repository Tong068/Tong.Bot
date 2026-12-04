using System.Security.Cryptography;
using Tong.Bot.Domain;
using Tong.Bot.Security;

namespace Tong.Bot.Storage;

/// <summary>One explicit, versioned DTO per instance in DataDirectory/instances.</summary>
public sealed class FileInstanceStore : IInstanceStore, IAtomicInstanceImporter
{
    private readonly string _directory;
    private readonly string _lockPath;

    public FileInstanceStore(ClientSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        if (string.IsNullOrWhiteSpace(settings.DataDirectory)) throw new ArgumentException("DataDirectory is required", nameof(settings));
        var root = Path.GetFullPath(settings.DataDirectory);
        EnsurePrivateDirectory(root);
        _directory = Path.Combine(root, "instances");
        EnsurePrivateDirectory(_directory);
        _lockPath = Path.Combine(_directory, ".store.lock");
    }

    public async Task<IReadOnlyList<InstanceRecord>> ListAsync(CancellationToken ct = default)
    {
        using var owner = await AcquireAsync(ct);
        var result = new List<InstanceRecord>();
        try
        {
            foreach (var path in Directory.EnumerateFiles(_directory, "*.json").Order(StringComparer.Ordinal))
            {
                ct.ThrowIfCancellationRequested();
                var id = Path.GetFileNameWithoutExtension(path);
                InstanceValidation.ValidateId(id);
                result.Add(await ReadAsync(id, path, ct));
            }
            return result;
        }
        catch { foreach (var record in result) InstanceCodec.ClearTickets(record); throw; }
    }

    public async Task<InstanceRecord> GetAsync(string id, CancellationToken ct = default)
    {
        var path = RecordPath(id);
        using var owner = await AcquireAsync(ct);
        return await ReadAsync(id, path, ct);
    }

    public Task SaveAsync(InstanceRecord record, bool overwrite = true, CancellationToken ct = default)
        => SaveCoreAsync(record, overwrite, importing: false, ct);

    public Task ImportAsync(InstanceRecord record, bool overwrite = false, CancellationToken ct = default)
        => SaveCoreAsync(record, overwrite, importing: true, ct);

    private async Task SaveCoreAsync(InstanceRecord record, bool overwrite, bool importing, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        var bytes = InstanceCodec.Encode(record);
        string? temporary = null;
        try
        {
            var path = RecordPath(record.Id);
            using var owner = await AcquireAsync(ct);
            RejectLinks(path);
            if (!overwrite && (File.Exists(path) || Directory.Exists(path))) throw new ClientFault("instance_conflict", 409);
            if (importing)
            {
                if (overwrite && !File.Exists(path)) throw new ClientFault("instance_not_found", 404);
                // The API's preview/conflict check can be stale. Only this lock covers both scan and commit.
                foreach (var otherPath in Directory.EnumerateFiles(_directory, "*.json"))
                {
                    var otherId = Path.GetFileNameWithoutExtension(otherPath);
                    if (otherId == record.Id) continue;
                    InstanceValidation.ValidateId(otherId);
                    var other = await ReadAsync(otherId, otherPath, ct);
                    try
                    {
                        if (InstanceValidation.HasIdentityConflict(record, other))
                            throw new ClientFault("migration_identity_conflict", 409);
                    }
                    finally { InstanceCodec.ClearTickets(other); }
                }
            }
            if (File.Exists(path)) PrivatePermissions.File(path);
            temporary = Path.Combine(_directory, $".{record.Id}.{DeviceFactory.NewId()}.tmp");
            using (var file = PrivatePermissions.Create(temporary))
            {
                await file.WriteAsync(bytes, ct);
                await file.FlushAsync(ct);
                file.Flush(flushToDisk: true);
            }
            ct.ThrowIfCancellationRequested();
            RejectLinks(path);
            // Same-directory rename is the commit point. No delete/copy fallback and no fallible work after it.
            try { File.Move(temporary, path, overwrite); }
            catch (IOException) when (!overwrite && (File.Exists(path) || Directory.Exists(path)))
            { throw new ClientFault("instance_conflict", 409); }
            temporary = null;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(bytes);
            if (temporary is not null)
            {
                try { File.Delete(temporary); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }
    }

    public async Task DeleteAsync(string id, CancellationToken ct = default)
    {
        var path = RecordPath(id);
        using var owner = await AcquireAsync(ct);
        RejectLinks(path);
        ct.ThrowIfCancellationRequested();
        File.Delete(path); // Idempotent, single filesystem operation.
    }

    private string RecordPath(string id)
    {
        InstanceValidation.ValidateId(id);
        return Path.Combine(_directory, id + ".json");
    }

    private static async Task<InstanceRecord> ReadAsync(string id, string path, CancellationToken ct)
    {
        RejectLinks(path);
        if (!File.Exists(path)) throw new ClientFault("instance_not_found", 404);
        PrivatePermissions.File(path);
        using var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (file.Length is <= 0 or > InstanceValidation.MaxRecordBytes) throw new ClientFault("instance_size_invalid", 413);
        var bytes = new byte[checked((int)file.Length)];
        try
        {
            await file.ReadExactlyAsync(bytes, ct);
            if (file.ReadByte() != -1) throw new ClientFault("instance_size_invalid", 413);
            var record = InstanceCodec.Decode(bytes);
            if (record.Id != id)
            {
                InstanceCodec.ClearTickets(record);
                throw new ClientFault("instance_id_mismatch");
            }
            return record;
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }

    private async Task<FileStream> AcquireAsync(CancellationToken ct)
    {
        // Cooperative, cross-process exclusion. Never delete a lock file: that would split owners on Unix.
        var deadline = Environment.TickCount64 + 15_000;
        while (true)
        {
            ct.ThrowIfCancellationRequested();
            RejectLinks(_directory);
            RejectLinks(_lockPath);
            try
            {
                if (!File.Exists(_lockPath)) return PrivatePermissions.Create(_lockPath);
                var file = new FileStream(_lockPath, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
                try { PrivatePermissions.File(_lockPath); return file; }
                catch { file.Dispose(); throw; }
            }
            catch (IOException) when (Environment.TickCount64 < deadline)
            { await Task.Delay(25, ct); }
        }
    }

    private static void EnsurePrivateDirectory(string path)
    {
        RejectLinks(path);
        if (OperatingSystem.IsWindows()) Directory.CreateDirectory(path);
        else Directory.CreateDirectory(path, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        RejectLinks(path);
        PrivatePermissions.Directory(path);
    }

    private static void RejectLinks(string path)
    {
        for (string? current = Path.GetFullPath(path); current is not null; current = Path.GetDirectoryName(current))
        {
            try
            {
                if ((File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0)
                    throw new ClientFault("storage_link_forbidden");
            }
            catch (FileNotFoundException) { }
            catch (DirectoryNotFoundException) { }
        }
    }
}
