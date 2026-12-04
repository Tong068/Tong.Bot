using System.Net;
using System.Net.Sockets;
using Microsoft.AspNetCore.Connections;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

/// <summary>Owns configured transports only. It never starts, stops, or edits a QQ runtime.</summary>
public sealed class OneBotConnectionManager(IOneBotConnectionStore store, ClientSettings settings,
    IRuntimeManager runtime, IActionDispatcher dispatcher, EventHub hub, OneBotNodeRegistry nodes) : IOneBotConnectionManager, IHostedService, IAsyncDisposable
{
    private readonly SemaphoreSlim gate = new(1);
    private readonly Dictionary<string, Generation> active = new(StringComparer.Ordinal);
    private bool stopped;

    private sealed class Generation(OneBotConnection config)
    {
        public OneBotConnection Config { get; } = config;
        public CancellationTokenSource Stop { get; } = new();
        public WebApplication? Listener;
        public OneBotTransportService? Worker;
    }

    public async Task StartAsync(CancellationToken cancellationToken)
    {
        foreach (var config in store.Snapshot()) await ApplyAsync(config.Id, cancellationToken);
    }

    public async Task ApplyAsync(string id, CancellationToken ct = default)
    {
        if (!await gate.WaitAsync(TimeSpan.FromSeconds(15), ct)) throw new ClientFault("onebot_apply_busy", 503);
        try
        {
            if (stopped) throw new ClientFault("onebot_manager_stopped", 503);
            var config = store.Snapshot().SingleOrDefault(x => x.Id == id);
            if (active.TryGetValue(id, out var previous))
            {
                if (config == previous.Config && !previous.Stop.IsCancellationRequested) return;
                // Once the durable revision changed, caller cancellation cannot leave old credentials serving.
                try { await Close(previous); }
                catch
                {
                    nodes.Set(id, previous.Config.Kind, previous.Config.InstanceId, "error", "transport_stop_failed");
                    throw new ClientFault("onebot_transport_stop_failed", 503);
                }
                active.Remove(id);
                config = store.Snapshot().SingleOrDefault(x => x.Id == id);
            }
            if (config is null) { nodes.Remove(id); return; }
            if (!config.Enabled) { nodes.Set(id, config.Kind, config.InstanceId, "disabled"); return; }
            var generation = new Generation(config);
            try
            {
                Validate(config);
                nodes.Set(id, config.Kind, config.InstanceId, "starting");
                if (config.Kind is "http_api" or "forward_ws") await OpenListener(generation);
                else
                {
                    var workerSettings = new ClientSettings
                    {
                        DataDirectory = settings.DataDirectory, AdminOrigin = settings.AdminOrigin,
                        OneBotInstanceId = config.InstanceId, OneBotToken = config.AccessToken, HttpEventSecret = config.HttpSecret
                    };
                    generation.Worker = new OneBotTransportService(workerSettings, runtime, dispatcher, hub, nodes,
                        new OneBotTransportOptions
                        {
                            HeartbeatInterval = TimeSpan.FromSeconds(config.HeartbeatSeconds),
                            RequestTimeout = TimeSpan.FromSeconds(config.RequestTimeoutSeconds),
                            ReconnectInterval = TimeSpan.FromSeconds(config.ReconnectSeconds)
                        }, config);
                    nodes.Set(id, config.Kind, config.InstanceId, "connecting");
                    await generation.Worker.StartAsync(generation.Stop.Token);
                }
                active.Add(id, generation);
            }
            catch (Exception error)
            {
                try { await Close(generation); }
                catch
                {
                    // Keep the cancelled generation owned until a later apply confirms disposal.
                    active[id] = generation;
                    nodes.Set(id, config.Kind, config.InstanceId, "error", "transport_stop_failed");
                    throw new ClientFault("onebot_transport_stop_failed", 503);
                }
                nodes.Set(id, config.Kind, config.InstanceId, "error", SafeError(error));
            }
        }
        finally { gate.Release(); }
    }

    private async Task OpenListener(Generation generation)
    {
        var config = generation.Config;
        var builder = WebApplication.CreateSlimBuilder(new WebApplicationOptions
        {
            Args = [], ApplicationName = typeof(OneBotConnectionManager).Assembly.GetName().Name,
            EnvironmentName = "Production"
        });
        // No console lifetime or inherited URLs: a node owns only its explicitly configured socket.
        builder.Logging.ClearProviders();
        builder.Services.AddSingleton<IHostLifetime, NodeLifetime>();
        builder.WebHost.UseUrls([]);
        builder.WebHost.ConfigureKestrel(kestrel =>
        {
            // Override inherited Kestrel:Endpoints without resetting immutable host identity settings.
            kestrel.Configure(new ConfigurationBuilder().Build());
            kestrel.AddServerHeader = false;
            kestrel.Limits.MaxRequestBodySize = OneBotEndpoints.MaxRequestBytes;
            kestrel.Limits.MaxConcurrentConnections = 128;
            kestrel.Limits.MaxConcurrentUpgradedConnections = 64;
            kestrel.Listen(IPAddress.Parse(config.Host), config.Port);
        });
        builder.Services.Configure<HostOptions>(host => host.ShutdownTimeout = TimeSpan.FromSeconds(5));
        // These instances are externally owned and shared with the parent service provider.
        builder.Services.AddSingleton(settings);
        builder.Services.AddSingleton(runtime);
        builder.Services.AddSingleton(dispatcher);
        builder.Services.AddSingleton(hub);
        builder.Services.AddSingleton(nodes);
        var app = builder.Build();
        generation.Listener = app;
        app.UseWebSockets();
        OneBotEndpoints.MapConnection(app, config, generation.Stop.Token);
        using var startup = CancellationTokenSource.CreateLinkedTokenSource(generation.Stop.Token);
        startup.CancelAfter(TimeSpan.FromSeconds(5));
        await app.StartAsync(startup.Token);
        nodes.Set(config.Id, config.Kind, config.InstanceId, "listening");
    }

    private sealed class NodeLifetime : IHostLifetime
    {
        public Task WaitForStartAsync(CancellationToken cancellationToken) => Task.CompletedTask;
        public Task StopAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    }

    private static async Task Close(Generation generation)
    {
        await generation.Stop.CancelAsync();
        // Await both stop and disposal before the caller may bind/reconnect a replacement.
        if (generation.Listener is { } listener)
        {
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            try { await listener.StopAsync(deadline.Token); }
            finally
            {
                var disposal = listener.DisposeAsync().AsTask();
                try { await disposal.WaitAsync(TimeSpan.FromSeconds(5)); }
                catch
                {
                    _ = disposal.ContinueWith(t => { _ = t.Exception; }, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted, TaskScheduler.Default);
                    throw;
                }
                generation.Listener = null;
            }
        }
        if (generation.Worker is { } worker)
        {
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            try
            {
                await worker.StopAsync(deadline.Token);
                // BackgroundService.StopAsync may return on its wait token; observe actual completion too.
                if (worker.ExecuteTask is not null) await worker.ExecuteTask.WaitAsync(deadline.Token);
            }
            catch (OperationCanceledException) when (worker.ExecuteTask?.IsCompleted == true) { }
            finally
            {
                if (worker.ExecuteTask?.IsCompleted != false) { worker.Dispose(); generation.Worker = null; }
            }
        }
        generation.Stop.Dispose();
    }

    public async Task StopAsync(CancellationToken cancellationToken)
    {
        // A shutdown cancellation must not allow active listeners to outlive their owner.
        await gate.WaitAsync(CancellationToken.None);
        try
        {
            if (stopped) return;
            stopped = true;
            foreach (var generation in active.Values)
            {
                await Close(generation);
                nodes.Set(generation.Config.Id, generation.Config.Kind, generation.Config.InstanceId, "stopped");
            }
            active.Clear();
        }
        finally { gate.Release(); }
    }
    public async ValueTask DisposeAsync() => await StopAsync(CancellationToken.None);

    private static void Validate(OneBotConnection config)
    {
        if (config.Kind is not ("http_api" or "forward_ws" or "reverse_ws" or "http_post")) throw new ClientFault("invalid_kind");
        if (config.InstanceId.Length is 0 or > 64 || config.InstanceId.Any(char.IsControl)) throw new ClientFault("invalid_instance_id");
        if (config.HeartbeatSeconds is < 1 or > 3600 || config.ReconnectSeconds is < 1 or > 300 || config.RequestTimeoutSeconds is < 1 or > 120)
            throw new ClientFault("invalid_intervals");
        if (config.Kind != "http_post" || config.AccessToken.Length != 0)
            if (!OneBotEndpoints.ValidToken(config.AccessToken)) throw new ClientFault("token_required");
        if (config.Kind is "http_api" or "forward_ws")
        {
            if (!IPAddress.TryParse(config.Host, out _) || config.Port is < 1024 or > 65535) throw new ClientFault("invalid_listener");
        }
        else if (config.Url.Length > 2048 || config.Url.Any(char.IsControl) || !Uri.TryCreate(config.Url, UriKind.Absolute, out var url) ||
            url.UserInfo.Length != 0 || url.Fragment.Length != 0 || url.Query.Length != 0 ||
            (config.Kind == "reverse_ws" ? url.Scheme is not ("ws" or "wss") : url.Scheme is not ("http" or "https")))
            throw new ClientFault("invalid_configured_url");
    }

    private static string SafeError(Exception error)
    {
        for (Exception? current = error; current is not null; current = current.InnerException)
        {
            if (current is AddressInUseException || current is SocketException { SocketErrorCode: SocketError.AddressAlreadyInUse }) return "address_in_use";
            if (current is SocketException { SocketErrorCode: SocketError.AccessDenied }) return "bind_access_denied";
        }
        return error is ClientFault fault ? fault.Code : error is OperationCanceledException ? "listener_start_timeout" : "listener_start_failed";
    }
}
