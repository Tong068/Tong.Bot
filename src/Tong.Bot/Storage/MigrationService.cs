using System.Buffers.Binary;
using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Tong.Bot.Domain;

namespace Tong.Bot.Storage;

public sealed record MigrationPreview(string MaskedId, string MaskedDisplayName, string Profile, string ProtocolVersion,
    string DeviceModel, string MaskedDeviceName, string MaskedAccount, string MaskedNickname,
    bool Bound, bool HasTickets, DateTimeOffset CreatedAt);

public sealed class MigrationService
{
    public const int FormatVersion = 1;
    public const string ClientCompatibility = "tong.bot/1";
    public const int Pbkdf2Iterations = 600_000;
    public const int MaxFileBytes = InstanceValidation.MaxRecordBytes + HeaderBytes + TagBytes;
    private const int HeaderBytes = 48;
    private const int TagBytes = 16;
    private static ReadOnlySpan<byte> Magic => "TONGBOTM"u8;
    private static readonly UTF8Encoding StrictUtf8 = new(false, true);

    // Call before any API stop/snapshot mutation; uses exactly the same validation as Encrypt/Decrypt.
    public static void ValidatePassword(string password)
    {
        var bytes = PasswordBytes(password);
        CryptographicOperations.ZeroMemory(bytes);
    }

    // Only call for a record whose ticket arrays the caller exclusively owns, after its final use.
    // This intentionally invalidates its tickets; it cannot erase immutable managed identity strings.
    public static void ClearSensitive(InstanceRecord record)
    {
        ArgumentNullException.ThrowIfNull(record);
        InstanceCodec.ClearTickets(record);
    }

    public byte[] Encrypt(InstanceRecord record, string password)
    {
        var secret = PasswordBytes(password);
        byte[]? plaintext = null;
        byte[]? key = null;
        InstanceCodec.RecordDto? snapshot = null;
        try
        {
            // Export metadata belongs to a separate DTO, not the stored instance's CreatedAt.
            snapshot = InstanceCodec.ToDto(record);
            plaintext = JsonSerializer.SerializeToUtf8Bytes(new ExportDto
            {
                SchemaVersion = 1, ClientCompatibility = ClientCompatibility,
                ExportedAt = DateTimeOffset.UtcNow, Instance = snapshot
            }, InstanceCodec.Json);
            if (plaintext.Length > InstanceValidation.MaxRecordBytes) throw new ClientFault("migration_size_invalid", 413);
            var result = new byte[HeaderBytes + plaintext.Length + TagBytes];
            var header = result.AsSpan(0, HeaderBytes);
            Magic.CopyTo(header);
            header[8] = FormatVersion;
            header[9] = 1; // PBKDF2-HMAC-SHA256 + AES-256-GCM; bytes 10..11 reserved zero.
            BinaryPrimitives.WriteInt32BigEndian(header[12..16], Pbkdf2Iterations);
            RandomNumberGenerator.Fill(header[16..32]); // independent 128-bit salt
            RandomNumberGenerator.Fill(header[32..44]); // fresh 96-bit GCM nonce
            BinaryPrimitives.WriteInt32BigEndian(header[44..48], plaintext.Length);
            key = Rfc2898DeriveBytes.Pbkdf2(secret, header[16..32], Pbkdf2Iterations, HashAlgorithmName.SHA256, 32);
            using var aes = new AesGcm(key, TagBytes);
            aes.Encrypt(header[32..44], plaintext, result.AsSpan(HeaderBytes, plaintext.Length), result.AsSpan(HeaderBytes + plaintext.Length, TagBytes), header);
            return result;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(secret);
            if (key is not null) CryptographicOperations.ZeroMemory(key);
            if (plaintext is not null) CryptographicOperations.ZeroMemory(plaintext);
            InstanceCodec.ClearTickets(snapshot);
        }
    }

    public InstanceRecord Decrypt(byte[] data, string password)
    {
        if (data is null || data.Length < HeaderBytes + TagBytes + 1 || data.Length > MaxFileBytes)
            throw new ClientFault("migration_size_invalid", 413);
        // Own the bytes throughout validation/KDF/authentication, even if caller mutates their buffer.
        var input = data.ToArray();
        var header = input.AsSpan(0, HeaderBytes);
        if (!header[..8].SequenceEqual(Magic)) throw new ClientFault("migration_format_invalid");
        if (header[8] != FormatVersion || header[9] != 1) throw new ClientFault("migration_version_unsupported", 422);
        if (header[10] != 0 || header[11] != 0) throw new ClientFault("migration_format_invalid");
        var iterations = BinaryPrimitives.ReadInt32BigEndian(header[12..16]);
        // Fixed suite cost bounds attacker-controlled work. Future costs need an explicitly supported suite/version.
        if (iterations != Pbkdf2Iterations) throw new ClientFault("migration_kdf_unsupported", 422);
        var length = BinaryPrimitives.ReadInt32BigEndian(header[44..48]);
        if (length <= 0 || length > InstanceValidation.MaxRecordBytes || length != input.Length - HeaderBytes - TagBytes)
            throw new ClientFault("migration_format_invalid");
        var secret = PasswordBytes(password);
        var plaintext = new byte[length];
        byte[]? key = null;
        try
        {
            key = Rfc2898DeriveBytes.Pbkdf2(secret, header[16..32], iterations, HashAlgorithmName.SHA256, 32);
            using var aes = new AesGcm(key, TagBytes);
            try { aes.Decrypt(header[32..44], input.AsSpan(HeaderBytes, length), input.AsSpan(HeaderBytes + length, TagBytes), plaintext, header); }
            catch (CryptographicException) { throw new ClientFault("migration_authentication_failed"); }
            try
            {
                return InstanceCodec.DecodeOwned<ExportDto>(plaintext, export =>
                {
                    if (export.SchemaVersion != 1) throw new ClientFault("migration_version_unsupported", 422);
                    if (export.ClientCompatibility != ClientCompatibility) throw new ClientFault("migration_client_incompatible", 422);
                    if (export.ExportedAt <= DateTimeOffset.UnixEpoch || export.ExportedAt > DateTimeOffset.UtcNow.AddMinutes(5))
                        throw new ClientFault("migration_export_time_invalid");
                    if (export.Instance is null) throw new ClientFault("migration_payload_invalid");
                    return InstanceCodec.Restore(export.Instance);
                });
            }
            catch (JsonException) { throw new ClientFault("migration_json_invalid"); }
        }
        finally
        {
            CryptographicOperations.ZeroMemory(secret);
            CryptographicOperations.ZeroMemory(plaintext);
            if (key is not null) CryptographicOperations.ZeroMemory(key);
        }
    }

    public MigrationPreview Preview(InstanceRecord record)
    {
        InstanceValidation.Validate(record);
        return new MigrationPreview(Mask(record.Id), Mask(record.DisplayName), record.Profile, record.ProtocolVersion,
            record.Profile == Profiles.Mac ? DeviceFactory.MacModel : Mask(record.Device.Model),
            Mask(record.Device.Name), Mask(record.Tickets.Uin.ToString(CultureInfo.InvariantCulture)),
            Mask(record.Tickets.Nickname), record.Device.Bound, record.Tickets.Values.Any(p => p.Value.Length > 0), record.CreatedAt);
    }

    // The API layer owns preview/confirmation tokens, expiry, source stop and destination runtime coordination.
    public Task ImportAsync(IInstanceStore store, InstanceRecord record, bool overwrite = false, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(store);
        InstanceValidation.Validate(record);
        // A separate ListAsync + SaveAsync is not atomic, even if the caller serializes its own HTTP requests.
        if (store is not IAtomicInstanceImporter importer) throw new ClientFault("migration_atomic_store_required", 501);
        return importer.ImportAsync(record, overwrite, ct);
    }

    private static string Mask(string value)
    {
        var elements = StringInfo.ParseCombiningCharacters(value);
        return elements.Length <= 4 ? "****" : "****" + value[elements[^2]..];
    }

    private sealed class ExportDto
    {
        public required int SchemaVersion { get; init; }
        public required string ClientCompatibility { get; init; }
        public required DateTimeOffset ExportedAt { get; init; }
        public required InstanceCodec.RecordDto Instance { get; init; }
    }

    private static byte[] PasswordBytes(string password)
    {
        if (password is null || password.Length is < 12 or > 1024 || string.IsNullOrWhiteSpace(password))
            throw new ClientFault("migration_password_invalid");
        try
        {
            if (StrictUtf8.GetByteCount(password) > 1024) throw new ClientFault("migration_password_invalid");
            // Do not trim/normalize; export password is independent from QQ/sign/API/admin credentials.
            return StrictUtf8.GetBytes(password);
        }
        catch (EncoderFallbackException) { throw new ClientFault("migration_password_invalid"); }
    }
}
