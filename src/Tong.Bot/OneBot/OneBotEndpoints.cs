using System.Globalization;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.Extensions.DependencyInjection.Extensions;
using Microsoft.AspNetCore.WebUtilities;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

public static class OneBotEndpoints
{
    public const int MaxRequestBytes = 1024 * 1024;
    public static IServiceCollection AddOneBot(this IServiceCollection services)
    {
        services.TryAddSingleton<EventHubOptions>();
        services.TryAddSingleton<EventHub>();
        services.TryAddSingleton<IEventSink>(sp => sp.GetRequiredService<EventHub>());
        services.TryAddSingleton<ActionDispatcher>();
        services.TryAddSingleton<IActionDispatcher>(sp => sp.GetRequiredService<ActionDispatcher>());
        services.TryAddSingleton<OneBotNodeRegistry>();
        services.TryAddSingleton<OneBotTransportOptions>();
        services.AddHostedService<OneBotTransportService>();
        return services;
    }
    public static IServiceCollection AddOneBotConnections(this IServiceCollection services)
    {
        services.TryAddSingleton<OneBotConnectionManager>();
        services.TryAddSingleton<IOneBotConnectionManager>(sp => sp.GetRequiredService<OneBotConnectionManager>());
        services.AddHostedService(sp => sp.GetRequiredService<OneBotConnectionManager>());
        return services;
    }

    internal static void MapConnection(WebApplication app, OneBotConnection config, CancellationToken stopped)
    {
        // This application owns exactly one node/instance; never expose arbitrary instance routing.
        RequestDelegate handler = context => HandleAsync(context, config, stopped);
        if (config.Kind == "http_api") app.MapMethods("/{action}", ["GET", "POST"], handler);
        else
        {
            app.MapGet("/", handler);
            app.MapGet("/api", handler);
            app.MapGet("/event", handler);
            app.MapGet("/universal", handler);
        }
    }

    public static IEndpointRouteBuilder MapOneBot(this IEndpointRouteBuilder routes)
    {
        routes.MapMethods("/onebot/{instanceId}/{action}", ["GET", "POST"], HandleAsync);
        routes.MapGet("/onebot/{instanceId}", HandleAsync);
        var settings = routes.ServiceProvider.GetRequiredService<ClientSettings>();
        if (!string.IsNullOrWhiteSpace(settings.OneBotInstanceId))
        {
            // A one-segment action route doesn't intercept /api/admin/... or /assets/... .
            routes.MapMethods("/{action}", ["GET", "POST"], HandleAsync);
            routes.MapGet("/", HandleAsync);
        }
        return routes;
    }

    private static Task HandleAsync(HttpContext context) => HandleAsync(context, null, default);
    private static async Task HandleAsync(HttpContext context, OneBotConnection? config, CancellationToken stopped)
    {
        using var requestLifetime = config is null ? null : CancellationTokenSource.CreateLinkedTokenSource(context.RequestAborted, stopped);
        if (requestLifetime is not null) context.RequestAborted = requestLifetime.Token;
        var settings = context.RequestServices.GetRequiredService<ClientSettings>();
        int auth = Authenticate(context, config?.AccessToken ?? settings.OneBotToken);
        if (auth != 0)
        {
            if (auth == 401) context.Response.Headers.WWWAuthenticate = "Bearer";
            await RespondAsync(context, ActionDispatcher.Failure(1000 + auth, auth == 503 ? "onebot_token_not_configured" : auth == 401 ? "token_required" : "invalid_token"), auth);
            return;
        }
        if (config is not null && (config.Kind == "http_api" && context.WebSockets.IsWebSocketRequest ||
            config.Kind == "forward_ws" && !context.WebSockets.IsWebSocketRequest))
        { await RespondAsync(context, ActionDispatcher.Failure(1404, "transport_not_enabled"), 404); return; }
        string? instanceId = config?.InstanceId ?? context.Request.RouteValues["instanceId"]?.ToString() ?? settings.OneBotInstanceId;
        if (string.IsNullOrEmpty(instanceId))
        {
            await RespondAsync(context, ActionDispatcher.Failure(1404, "instance_not_bound"), 404); return;
        }
        string? action = context.Request.RouteValues["action"]?.ToString();
        if (config?.Kind == "forward_ws") action = context.Request.Path.Value?.Trim('/') is { Length: > 0 } path ? path : null;
        if (context.WebSockets.IsWebSocketRequest)
        {
            if (action is not (null or "api" or "event" or "universal"))
            { await RespondAsync(context, ActionDispatcher.Failure(1404, "unsupported"), 404); return; }
            var runtime = context.RequestServices.GetRequiredService<IRuntimeManager>();
            InstanceStatus status;
            try
            {
                using var statusDeadline = CancellationTokenSource.CreateLinkedTokenSource(context.RequestAborted);
                statusDeadline.CancelAfter(TimeSpan.FromSeconds(config?.RequestTimeoutSeconds ?? 15));
                var pending = runtime.GetStatusAsync(instanceId, statusDeadline.Token);
                try { status = await pending.WaitAsync(statusDeadline.Token); }
                catch
                {
                    _ = pending.ContinueWith(t => { _ = t.Exception; }, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted, TaskScheduler.Default);
                    throw;
                }
            }
            catch (ClientFault) { await RespondAsync(context, ActionDispatcher.Failure(1404, "instance_not_found"), 404); return; }
            catch (OperationCanceledException)
            {
                if (!context.RequestAborted.IsCancellationRequested) await RespondAsync(context, ActionDispatcher.Failure(1504, "runtime_timeout"), 200);
                return;
            }
            using var socket = await context.WebSockets.AcceptWebSocketAsync();
            var registry = context.RequestServices.GetRequiredService<OneBotNodeRegistry>();
            string nodeId = config?.Id ?? "forward:" + Guid.NewGuid().ToString("N");
            if (config is null) registry.Set(nodeId, "forward_ws", instanceId, "connected");
            try
            {
                await OneBotSocket.RunAsync(socket, instanceId, status.Uin, action != "event", action != "api",
                    context.RequestServices.GetRequiredService<IActionDispatcher>(), context.RequestServices.GetRequiredService<EventHub>(),
                    context.RequestAborted, delivery: config is null ? null : new OneBotDeliveryOptions(runtime,
                        TimeSpan.FromSeconds(config.HeartbeatSeconds), TimeSpan.FromSeconds(config.RequestTimeoutSeconds), config.ReportSelfMessage));
                if (config is null) registry.Set(nodeId, "forward_ws", instanceId, "disconnected");
            }
            catch (Exception e)
            {
                string code = e is HubGapException gap ? gap.Code : "connection_closed";
                if (!stopped.IsCancellationRequested) registry.Set(nodeId, "forward_ws", instanceId, config is null ? "error" : "listening", code);
            }
            return;
        }
        if (action is null) { await RespondAsync(context, ActionDispatcher.Failure(1404, "unsupported"), 404); return; }
        JsonNode? echo = null;
        try
        {
            var parameters = await ReadParametersAsync(context.Request, context.RequestAborted);
            if (parameters.TryGetPropertyValue("echo", out var suppliedEcho)) { echo = suppliedEcho?.DeepClone(); parameters.Remove("echo"); }
            var dispatcher = context.RequestServices.GetRequiredService<IActionDispatcher>();
            using var deadline = config is null ? null : CancellationTokenSource.CreateLinkedTokenSource(context.RequestAborted);
            deadline?.CancelAfter(TimeSpan.FromSeconds(config!.RequestTimeoutSeconds));
            var result = await dispatcher.DispatchAsync(instanceId, action, parameters, echo, deadline?.Token ?? context.RequestAborted);
            int retcode = result["retcode"]!.GetValue<int>();
            await RespondAsync(context, result, retcode is 1400 or 1404 ? retcode - 1000 : 200);
        }
        catch (ClientFault fault) { await RespondAsync(context, ActionDispatcher.Failure(1000 + fault.Status, fault.Code, echo), fault.Status); }
        catch (JsonException) { await RespondAsync(context, ActionDispatcher.Failure(1400, "malformed_json", echo), 400); }
        catch (BadHttpRequestException) { await RespondAsync(context, ActionDispatcher.Failure(1400, "invalid_request", echo), 400); }
        catch (InvalidDataException) { await RespondAsync(context, ActionDispatcher.Failure(1400, "invalid_form", echo), 400); }
        catch (OperationCanceledException) when (context.RequestAborted.IsCancellationRequested) { }
    }

    internal static int Authenticate(HttpContext context, string? expected)
    {
        if (!ValidToken(expected)) return 503;
        string? supplied = null;
        if (context.Request.Headers.TryGetValue("Authorization", out var header))
        {
            if (header.Count != 1 || !header[0]!.StartsWith("Bearer ", StringComparison.OrdinalIgnoreCase)) return 403;
            supplied = header[0]![7..];
        }
        if (context.Request.Query.TryGetValue("access_token", out var query))
        {
            if (query.Count != 1 || (supplied is not null && supplied != query[0])) return 403;
            supplied = query[0];
        }
        if (string.IsNullOrEmpty(supplied)) return 401;
        if (!ValidToken(supplied)) return 403;
        return CryptographicOperations.FixedTimeEquals(SHA256.HashData(Encoding.UTF8.GetBytes(supplied)),
            SHA256.HashData(Encoding.UTF8.GetBytes(expected!))) ? 0 : 403;
    }
    internal static bool ValidToken(string? token) => token is { Length: > 0 and <= 4096 } && token.All(c => c is >= '!' and <= '~');

    private static async Task<JsonObject> ReadParametersAsync(HttpRequest request, CancellationToken ct)
    {
        var result = new JsonObject();
        foreach (var pair in request.Query)
        {
            if (pair.Key == "access_token") continue;
            if (pair.Value.Count != 1) throw new ClientFault("duplicate_field");
            result.Add(pair.Key, JsonValue.Create(pair.Value[0]));
        }
        if (HttpMethods.IsGet(request.Method)) return result;
        string media = request.ContentType?.Split(';', 2)[0].Trim().ToLowerInvariant() ?? "";
        if (media is not ("application/json" or "application/x-www-form-urlencoded")) throw new ClientFault("unsupported_content_type", 406);
        if (request.ContentLength > MaxRequestBytes) throw new ClientFault("request_too_large", 413);
        JsonObject body;
        if (media == "application/json") body = ProtocolValue.ParseObject(await ReadLimitedAsync(request.Body, ct));
        else
        {
            // Buffer with a strict bound before ASP.NET's form decoder, including chunked requests.
            byte[] bytes = await ReadLimitedAsync(request.Body, ct);
            using var buffered = new MemoryStream(bytes);
            using var reader = new FormReader(buffered, Encoding.UTF8)
            {
                KeyLengthLimit = 128, ValueLengthLimit = MaxRequestBytes, ValueCountLimit = 32
            };
            var form = await reader.ReadFormAsync(ct);
            body = new JsonObject();
            foreach (var pair in form)
            {
                if (pair.Value.Count != 1) throw new ClientFault("duplicate_field");
                body.Add(pair.Key, JsonValue.Create(pair.Value[0]));
            }
        }
        foreach (var pair in body)
        {
            if (result.ContainsKey(pair.Key)) throw new ClientFault("duplicate_field");
            result.Add(pair.Key, pair.Value?.DeepClone());
        }
        return result;
    }
    internal static async Task<byte[]> ReadLimitedAsync(Stream stream, CancellationToken ct)
    {
        using var buffer = new MemoryStream();
        byte[] chunk = new byte[8192];
        int count;
        while ((count = await stream.ReadAsync(chunk, ct)) > 0)
        {
            if (buffer.Length + count > MaxRequestBytes) throw new ClientFault("request_too_large", 413);
            buffer.Write(chunk, 0, count);
        }
        return buffer.ToArray();
    }
    private static async Task RespondAsync(HttpContext context, JsonObject result, int status)
    {
        context.Response.StatusCode = status;
        context.Response.Headers.CacheControl = "no-store";
        await context.Response.WriteAsJsonAsync(result, context.RequestAborted);
    }
}

internal static class OneBotSocket
{
    public static async Task RunAsync(WebSocket socket, string instanceId, long selfId, bool api, bool events,
        IActionDispatcher dispatcher, EventHub hub, CancellationToken ct, long? afterSequence = null, Action<long>? sent = null,
        OneBotDeliveryOptions? delivery = null, Action<long>? skipped = null)
    {
        using var stopped = CancellationTokenSource.CreateLinkedTokenSource(ct);
        using var writes = new SemaphoreSlim(1);
        using var subscription = events ? hub.SubscribeOneBot(afterSequence, instanceId) : null;
        if (subscription?.Error is not null) throw subscription.Error;
        using var connection = subscription is null ? CancellationTokenSource.CreateLinkedTokenSource(stopped.Token) :
            CancellationTokenSource.CreateLinkedTokenSource(stopped.Token, subscription.Disconnected);
        async Task Send(JsonObject data)
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(connection.Token);
            deadline.CancelAfter(delivery?.RequestTimeout ?? TimeSpan.FromSeconds(15));
            await writes.WaitAsync(deadline.Token);
            try { await socket.SendAsync(Encoding.UTF8.GetBytes(data.ToJsonString()).AsMemory(), WebSocketMessageType.Text, true, deadline.Token); }
            finally { writes.Release(); }
        }
        async Task Receive()
        {
            byte[] chunk = new byte[8192];
            while (!connection.IsCancellationRequested)
            {
                using var body = new MemoryStream();
                ValueWebSocketReceiveResult part;
                do
                {
                    part = await socket.ReceiveAsync(chunk.AsMemory(), connection.Token);
                    if (part.MessageType == WebSocketMessageType.Close) return;
                    if (part.MessageType != WebSocketMessageType.Text) throw new HubGapException("text_required", 0);
                    if (body.Length + part.Count > OneBotEndpoints.MaxRequestBytes) throw new HubGapException("request_too_large", 0);
                    body.Write(chunk, 0, part.Count);
                } while (!part.EndOfMessage);
                if (!api) continue; // /event responses are ignored by the OneBot specification.
                JsonNode? echo = null;
                JsonObject response;
                try
                {
                    var request = ProtocolValue.ParseObject(body.ToArray());
                    echo = request["echo"]?.DeepClone();
                    ProtocolValue.Only(request, "action", "params", "echo");
                    string action = ProtocolValue.String(request["action"]);
                    var parameters = !request.ContainsKey("params") ? new JsonObject() :
                        request["params"] as JsonObject ?? throw new ClientFault("invalid_params");
                    using var actionDeadline = CancellationTokenSource.CreateLinkedTokenSource(connection.Token);
                    if (delivery is not null) actionDeadline.CancelAfter(delivery.RequestTimeout);
                    response = await dispatcher.DispatchAsync(instanceId, action, parameters, echo, actionDeadline.Token);
                }
                catch (ClientFault fault) { response = ActionDispatcher.Failure(1400, fault.Code, echo); }
                catch (JsonException) { response = ActionDispatcher.Failure(1400, "malformed_json", echo); }
                await Send(response);
            }
        }
        async Task Push()
        {
            await foreach (var item in OneBotDelivery.ReadAsync(subscription!, instanceId, selfId, delivery, skipped, connection.Token))
            { await Send(item.Data); if (item.Sequence > 0) sent?.Invoke(item.Sequence); }
        }
        Task[] tasks = [];
        try
        {
            if (events) await Send(OneBotTransportService.Lifecycle(selfId, "connect"));
            tasks = events ? [Receive(), Push()] : [Receive()];
            try { await await Task.WhenAny(tasks); }
            catch (Exception) when (subscription?.Error is not null) { throw subscription.Error; }
        }
        finally
        {
            await stopped.CancelAsync();
            try { await Task.WhenAll(tasks); } catch (Exception) { /* all tasks are observed; original cause is retained below */ }
            if (socket.State is WebSocketState.Open or WebSocketState.CloseReceived)
            {
                using var closeTimeout = new CancellationTokenSource(TimeSpan.FromSeconds(2));
                try { await socket.CloseOutputAsync(subscription?.Error is null ? WebSocketCloseStatus.NormalClosure : WebSocketCloseStatus.PolicyViolation,
                    subscription?.Error is HubGapException gap ? gap.Code : "connection_closed", closeTimeout.Token); }
                catch (Exception) { socket.Abort(); }
            }
        }
        if (subscription?.Error is not null) throw subscription.Error;
    }
}
