namespace Lagrange.Core.Events.EventArgs;

// No account, command, endpoint, token, body, exception text or remote context ID.
public sealed class BotTransportDiagnosticEvent(string code, string phase, ulong expectedConnection,
    ulong actualConnection, bool connected, bool identityMatches, bool accountMatches, bool cancelled) : EventBase
{
    public string Code { get; } = code;
    public string Phase { get; } = phase;
    public ulong ExpectedConnection { get; } = expectedConnection;
    public ulong ActualConnection { get; } = actualConnection;
    public bool Connected { get; } = connected;
    public bool IdentityMatches { get; } = identityMatches;
    public bool AccountMatches { get; } = accountMatches;
    public bool Cancelled { get; } = cancelled;
    public override string ToEventMessage() => Code;
}
