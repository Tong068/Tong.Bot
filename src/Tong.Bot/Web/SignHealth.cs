using System.Net.Http.Headers;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.Web;

public sealed class SignHealth(ClientSettings settings) : IDisposable
{
    private readonly HttpClient _http = new(new SocketsHttpHandler { AllowAutoRedirect = false, UseCookies = false }) { Timeout = TimeSpan.FromSeconds(10) };
    private readonly SemaphoreSlim _gate = new(1);
    private DateTimeOffset _expires;
    private JsonObject? _cached;
    public async Task<JsonObject> GetAsync(CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            if (_cached is not null && _expires > DateTimeOffset.UtcNow) return (JsonObject)_cached.DeepClone();
            if (string.IsNullOrWhiteSpace(settings.SignUrl) || string.IsNullOrWhiteSpace(settings.SignToken))
                return new JsonObject { ["configured"] = false, ["healthy"] = false, ["error"] = "sign_not_configured", ["profiles"] = new JsonArray() };
            try
            {
                var root = new Uri(settings.SignUrl.TrimEnd('/') + "/");
                // Only the service deployment root and authenticated capability route; never /sign.
                using var health = await _http.GetAsync(new Uri(root, "/healthz"), ct);
                using var request = new HttpRequestMessage(HttpMethod.Get, new Uri(root, "tong/v1/capabilities"));
                request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", settings.SignToken);
                using var capability = await _http.SendAsync(request, ct);
                var raw = JsonNode.Parse(await capability.Content.ReadAsStringAsync(ct));
                bool valid = health.IsSuccessStatusCode && capability.IsSuccessStatusCode && raw?["code"]?.GetValue<int>() == 0;
                var profiles = new JsonArray();
                if (valid && raw?["value"]?["profiles"] is JsonArray items)
                    foreach (var item in items)
                    {
                        string? profile = item?["profile"]?.GetValue<string>();
                        if (profile is not null && Profiles.Valid(profile)) profiles.Add(new JsonObject
                        { ["profile"] = profile, ["available"] = item?["full_lifecycle"]?.GetValue<bool>() == true, ["transport"] = profile == Profiles.Mac ? "/api/tong/macos/v1/contexts" : "/api/tong/v1/contexts" });
                    }
                _cached = new JsonObject { ["configured"] = true, ["healthy"] = valid, ["profiles"] = profiles,
                    ["hostOs"] = valid ? raw?["value"]?["host_os"]?.GetValue<string>() : null,
                    ["hostArch"] = valid ? raw?["value"]?["host_arch"]?.GetValue<string>() : null,
                    ["error"] = valid ? null : "sign_capability_rejected" };
            }
            catch (Exception) when (!ct.IsCancellationRequested)
            { _cached = new JsonObject { ["configured"] = true, ["healthy"] = false, ["error"] = "sign_service_unavailable", ["profiles"] = new JsonArray() }; }
            _expires = DateTimeOffset.UtcNow.AddSeconds(10);
            return (JsonObject)_cached.DeepClone();
        }
        finally { _gate.Release(); }
    }
    public void Dispose() { _http.Dispose(); _gate.Dispose(); }
}
