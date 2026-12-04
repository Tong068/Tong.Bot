using System.Net.Http.Headers;
using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

internal static class SignCapabilities
{
    internal static async Task ValidateAsync(ClientSettings settings, string profile, CancellationToken ct)
    {
        using var http = new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = false, UseCookies = false }) {
            BaseAddress = Tong.Sign.MacOS.TongMacSdkClient.NormalizeBaseUrl(settings.SignUrl!), Timeout = TimeSpan.FromSeconds(15) };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", settings.SignToken!);
        using var response = await http.GetAsync("tong/v1/capabilities", ct);
        var root = JsonNode.Parse(await response.Content.ReadAsStringAsync(ct));
        if (!response.IsSuccessStatusCode || root?["code"]?.GetValue<int>() != 0) throw new ClientFault("sign_capability_rejected",503);
        var entry = (root?["value"]?["profiles"] as JsonArray)?.FirstOrDefault(x => x?["profile"]?.GetValue<string>() == profile);
        if (entry?["full_lifecycle"]?.GetValue<bool>() != true) throw new ClientFault("sign_profile_unavailable",503);
        using var healthResponse = await http.GetAsync(new Uri(http.BaseAddress, "/healthz"), ct);
        var health = JsonNode.Parse(await healthResponse.Content.ReadAsStringAsync(ct))?["value"];
        if (!healthResponse.IsSuccessStatusCode || health?["security_sources_available"]?.GetValue<bool>() != true)
            throw new ClientFault("sign_security_source_unavailable",503);
        if (profile == Profiles.Mac && (entry?["policy"]?.GetValue<string>() != Tong.Sign.MacOS.TongMacSdkClient.DetectionPolicy
            || health?["macos_detection_policy_revision"]?.GetValue<int>() != 1))
            throw new ClientFault("sign_mac_policy_mismatch",503);
    }
}
