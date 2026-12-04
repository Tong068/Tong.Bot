using Tong.Bot.Domain;
using Tong.Bot.Security;

namespace Tong.Bot.Web;

// Serializes administrator state mutations, including import conflicts against a concurrent start.
// A timed out wait never starts a mutation in the background.
public sealed class OperationGate(IHttpContextAccessor accessor, AdminAuth auth)
{
    private readonly SemaphoreSlim _gate = new(1);
    public async Task<IDisposable> EnterAsync(CancellationToken ct)
    {
        var context = accessor.HttpContext ?? throw new ClientFault("ADMIN_SESSION_REQUIRED", 401);
        var session = context.Items["admin"] as AdminSession;
        auth.ValidateMutation(context, session);
        using var pending = CancellationTokenSource.CreateLinkedTokenSource(ct, auth.Revoked(session!.Id));
        var remaining = session.Expires - DateTimeOffset.UtcNow;
        pending.CancelAfter(remaining > TimeSpan.Zero ? remaining : TimeSpan.Zero);
        if (!await _gate.WaitAsync(TimeSpan.FromSeconds(15), pending.Token)) throw new ClientFault("ADMIN_OPERATION_BUSY", 409);
        try
        {
            pending.Token.ThrowIfCancellationRequested();
            auth.ValidateMutation(context, session);
            return new Lease(_gate);
        }
        catch { _gate.Release(); throw; }
    }
    private sealed class Lease(SemaphoreSlim semaphore) : IDisposable
    {
        private bool _disposed;
        public void Dispose() { if (!_disposed) { _disposed = true; semaphore.Release(); } }
    }
}
