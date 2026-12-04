using System.Text.Json.Nodes;
using Tong.Bot.Domain;
using Tong.Bot.OneBot;
using Tong.Bot.Security;
using Tong.Bot.Storage;

namespace Tong.Bot.Web;

public static class OneBotConnectionEndpoints
{
    private static readonly string[] Fields = ["name", "instanceId", "kind", "enabled", "host", "port", "url", "accessToken", "httpSecret",
        "heartbeatSeconds", "reconnectSeconds", "requestTimeoutSeconds", "reportSelfMessage", "revision"];
    public static void MapOneBotConnections(this WebApplication app)
    {
        var routes = app.MapGroup("/admin/api/onebot/connections");
        routes.MapGet("", (IOneBotConnectionStore store, OneBotNodeRegistry registry) =>
            Results.Json(store.Snapshot().Select(x => View(x, registry))));
        routes.MapPost("", (HttpContext ctx, IOneBotConnectionStore store, IOneBotConnectionManager manager,
            IInstanceStore instances, OneBotNodeRegistry registry, OperationGate gate, AuditTrail audit) =>
            Save(null, ctx, store, manager, instances, registry, gate, audit));
        routes.MapPut("/{id}", (string id, HttpContext ctx, IOneBotConnectionStore store, IOneBotConnectionManager manager,
            IInstanceStore instances, OneBotNodeRegistry registry, OperationGate gate, AuditTrail audit) =>
            Save(id, ctx, store, manager, instances, registry, gate, audit));
        routes.MapDelete("/{id}", async (string id, HttpContext ctx, IOneBotConnectionStore store,
            IOneBotConnectionManager manager, OperationGate gate, AuditTrail audit) =>
        {
            var input = await JsonInput.ReadAsync(ctx.Request, "revision");
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            long revision = Integer(input, "revision", 1, long.MaxValue);
            try
            {
                await store.DeleteAsync(id, revision, ctx.RequestAborted);
                // The durable commit is authoritative. Request disconnect must not leave old credentials active.
                await manager.ApplyAsync(id, CancellationToken.None);
                audit.Add("onebot_connection_delete", "succeeded");
                return Results.Json(new { ok = true });
            }
            catch { audit.Add("onebot_connection_delete", "failed"); throw; }
        });
    }
    private static async Task<IResult> Save(string? id, HttpContext ctx, IOneBotConnectionStore store,
        IOneBotConnectionManager manager, IInstanceStore instances, OneBotNodeRegistry registry, OperationGate gate, AuditTrail audit)
    {
        var input = await JsonInput.ReadAsync(ctx.Request, Fields);
        using var operation = await gate.EnterAsync(ctx.RequestAborted);
        var previous = id is null ? null : store.Snapshot().FirstOrDefault(x => x.Id == id)
            ?? throw new ClientFault("ONEBOT_CONNECTION_NOT_FOUND", 404);
        if (id is null && input.ContainsKey("revision")) throw new ClientFault("ONEBOT_REVISION_INVALID");
        long? expected = id is null ? null : Integer(input, "revision", 1, long.MaxValue);
        string instanceId = input.Text("instanceId", 64);
        var instance = await instances.GetAsync(instanceId, ctx.RequestAborted);
        MigrationService.ClearSensitive(instance);
        var config = new OneBotConnection
        {
            Id = id ?? DeviceFactory.NewId(), Name = input.Text("name", 64).Trim(), InstanceId = instanceId,
            Kind = input.Text("kind", 32), Enabled = input.Flag("enabled"),
            Host = input.ContainsKey("host") ? input.Text("host", 64) : "127.0.0.1",
            Port = input.ContainsKey("port") ? (int)Integer(input, "port", 1024, 65535) : 3001,
            Url = input.Text("url", 2048, true).Trim(),
            AccessToken = Secret(input, "accessToken", previous?.AccessToken),
            HttpSecret = Secret(input, "httpSecret", previous?.HttpSecret),
            HeartbeatSeconds = input.ContainsKey("heartbeatSeconds") ? (int)Integer(input, "heartbeatSeconds", 5, 3600) : 15,
            ReconnectSeconds = input.ContainsKey("reconnectSeconds") ? (int)Integer(input, "reconnectSeconds", 1, 300) : 3,
            RequestTimeoutSeconds = input.ContainsKey("requestTimeoutSeconds") ? (int)Integer(input, "requestTimeoutSeconds", 1, 120) : 15,
            ReportSelfMessage = input.Flag("reportSelfMessage", true)
        };
        try
        {
            var saved = await store.SaveAsync(config, expected, ctx.RequestAborted);
            await manager.ApplyAsync(saved.Id, CancellationToken.None);
            audit.Add("onebot_connection_save", "succeeded");
            return Results.Json(View(saved, registry));
        }
        catch { audit.Add("onebot_connection_save", "failed"); throw; }
    }
    public static OneBotConnectionView View(OneBotConnection config, OneBotNodeRegistry registry) => new(
        config.Id, config.Name, config.InstanceId, config.Kind, config.Enabled, config.Host, config.Port, config.Url,
        config.AccessToken.Length != 0, config.HttpSecret.Length != 0, config.HeartbeatSeconds, config.ReconnectSeconds,
        config.RequestTimeoutSeconds, config.ReportSelfMessage, config.Revision, registry.Snapshot().FirstOrDefault(x => x.Id == config.Id));
    private static long Integer(JsonObject input, string name, long minimum, long maximum) =>
        input[name] is JsonValue v && v.TryGetValue<long>(out long n) && n >= minimum && n <= maximum
            ? n : throw new ClientFault("INVALID_" + name.ToUpperInvariant());
    private static string Secret(JsonObject input, string name, string? previous)
    {
        if (!input.ContainsKey(name)) return previous ?? "";
        if (input[name] is not JsonValue v || !v.TryGetValue<string>(out var text) || text.Length > 4096)
            throw new ClientFault("ONEBOT_SECRET_INVALID");
        return text;
    }
}
