using Tong.Bot.Domain;

namespace Tong.Bot.Web;

public static class Configuration
{
    public static ClientSettings Load()
    {
        static string? Env(string name)
        {
            var value = Environment.GetEnvironmentVariable("TONG_BOT_" + name);
            return string.IsNullOrWhiteSpace(value) ? null : value;
        }
        var origin = Env("ADMIN_ORIGIN") ?? "http://127.0.0.1:8080";
        if (!Uri.TryCreate(origin, UriKind.Absolute, out var uri) || uri.GetLeftPart(UriPartial.Authority) != origin
            || !string.IsNullOrEmpty(uri.UserInfo) || (uri.Scheme != "https" && !(uri.Scheme == "http" && uri.IsLoopback)))
            throw new InvalidOperationException("ADMIN_ORIGIN_INVALID");
        var signUrl = Env("SIGN_URL");
        if (signUrl is not null && (!Uri.TryCreate(signUrl, UriKind.Absolute, out var signUri)
            || signUri.Scheme is not ("http" or "https") || signUri.UserInfo.Length != 0 || signUri.Query.Length != 0 || signUri.Fragment.Length != 0))
            throw new InvalidOperationException("SIGN_URL_INVALID");
        if (signUrl is not null)
        {
            var normalized = new Uri(signUrl);
            signUrl = normalized.AbsolutePath.TrimEnd('/').Length == 0
                ? new Uri(normalized, "api/").AbsoluteUri : signUrl.TrimEnd('/') + "/";
        }
        var signToken = Env("SIGN_TOKEN");
        var tokenFile = Env("SIGN_TOKEN_FILE");
        if (signToken is null && tokenFile is not null) signToken = File.ReadAllText(tokenFile).TrimEnd('\r', '\n');
        if (signToken is not null && (signToken.Length is < 4 or > 256 || signToken.Any(c => c is < '!' or > '~')))
            throw new InvalidOperationException("SIGN_TOKEN_INVALID");
        var onebotToken = Env("ONEBOT_TOKEN");
        if (onebotToken is not null && (onebotToken.Length < 16 || onebotToken.Any(char.IsWhiteSpace)))
            throw new InvalidOperationException("ONEBOT_TOKEN_TOO_SHORT");
        bool secure = Env("SECURE_COOKIE") is not "false" && uri.Scheme == "https";
        if (uri.Scheme == "https" && !secure) throw new InvalidOperationException("SECURE_COOKIE_REQUIRED");
        return new ClientSettings
        {
            DataDirectory = Path.GetFullPath(Env("DATA") ?? "data"), AdminOrigin = origin, SecureCookie = secure,
            SignUrl = signUrl, SignToken = signToken, OneBotToken = onebotToken,
            OneBotInstanceId = Env("ONEBOT_INSTANCE"), ReverseWebSocketUrl = Env("REVERSE_WS_URL"),
            HttpEventUrl = Env("HTTP_EVENT_URL"), HttpEventSecret = Env("HTTP_EVENT_SECRET")
        };
    }
}
