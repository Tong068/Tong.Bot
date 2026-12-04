using System.Net.Http.Headers;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

internal sealed class SignLease : IDisposable
{
    private readonly HttpClient _http;
    private readonly string _name, _profile;
    private readonly SemaphoreSlim _lane = new(1, 1);
    private string? _context, _instance;
    private ulong _eventSeq;
    internal int HeartbeatSeconds { get; private set; } = 30;
    internal SignLease(string url, string token, string name, string profile)
    {
        _name = name; _profile = profile;
        _http = new HttpClient { BaseAddress = Tong.Sign.MacOS.TongMacSdkClient.NormalizeBaseUrl(url), Timeout = TimeSpan.FromSeconds(15) };
        _http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", token);
    }
    internal async Task RegisterAsync(string context, CancellationToken ct)
    {
        await _lane.WaitAsync(ct);
        try
        {
            var value = await PostAsync("tong/v1/instances", new JsonObject { ["name"] = _name, ["profile"] = _profile, ["context_id"] = context }, ct);
            _instance = value["instance_id"]!.GetValue<string>(); _context = context;
            HeartbeatSeconds = value["heartbeat_seconds"]?.GetValue<int>() ?? throw new ClientFault("sign_lease_interval_missing",502);
            if (HeartbeatSeconds is < 1 or > 3600) throw new ClientFault("sign_lease_interval_invalid",502);
        }
        finally { _lane.Release(); }
    }
    internal async Task HeartbeatAsync(BotContext bot, string state, CancellationToken ct)
    {
        await _lane.WaitAsync(ct);
        try
        {
            if (_instance is null) return;
            var prefix = _profile == Profiles.Mac ? "tong/macos/v1/contexts/" : "tong/v1/contexts/";
            using var response = await _http.GetAsync(prefix + _context, ct);
            var status = await ReadAsync(response, ct);
            var generation = status["generation"]?.GetValue<ulong>() ?? 1;
            var connection = status["connection_generation"]?.GetValue<ulong>() ?? 0;
            if (state == "connected" && (!bot.IsConnected || connection == 0)) return;
            await PostAsync("tong/v1/instances/" + _instance + "/heartbeat", new JsonObject {
                ["generation"] = generation, ["connection_generation"] = connection,
                ["event_seq"] = ++_eventSeq, ["state"] = state,
                ["account"] = state == "online" ? bot.BotUin.ToString(System.Globalization.CultureInfo.InvariantCulture) : null
            }, ct);
        }
        finally { _lane.Release(); }
    }
    private async Task<JsonObject> PostAsync(string path, JsonObject payload, CancellationToken ct)
    {
        var json = payload.ToJsonString(); var key = Guid.NewGuid().ToString("N");
        for (var attempt = 0; ; attempt++)
        {
            try
            {
                using var request = new HttpRequestMessage(HttpMethod.Post, path) { Content = new StringContent(json, Encoding.UTF8, "application/json") };
                request.Headers.Add("Idempotency-Key", key);
                using var response = await _http.SendAsync(request, ct);
                if ((int)response.StatusCode == 504) throw new HttpRequestException("SIGN_LEASE_OUTCOME_UNKNOWN");
                return await ReadAsync(response, ct);
            }
            catch (HttpRequestException) when (attempt == 0 && !ct.IsCancellationRequested) { }
        }
    }
    private static async Task<JsonObject> ReadAsync(HttpResponseMessage response, CancellationToken ct)
    {
        var root = JsonNode.Parse(await response.Content.ReadAsStringAsync(ct)) as JsonObject;
        if (!response.IsSuccessStatusCode || root?["code"]?.GetValue<int>() != 0) throw new ClientFault("sign_lease_rejected", 502);
        return root["value"] as JsonObject ?? throw new ClientFault("sign_response_invalid", 502);
    }
    public void Dispose() => _http.Dispose();
}
