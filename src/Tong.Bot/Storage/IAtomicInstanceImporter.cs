using Tong.Bot.Domain;

namespace Tong.Bot.Storage;

/// <summary>Checks all identity conflicts and commits under the same store transaction/lock.</summary>
public interface IAtomicInstanceImporter
{
    Task ImportAsync(InstanceRecord record, bool overwrite = false, CancellationToken ct = default);
}
