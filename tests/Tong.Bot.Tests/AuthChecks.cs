using Microsoft.AspNetCore.Http;
using Tong.Bot.Domain;
using Tong.Bot.Security;
using Tong.Bot.Web;

namespace Tong.Bot.Tests;

public static class AuthChecks
{
    public static async Task RunAsync()
    {
        var dir = Path.Combine(Path.GetTempPath(), "tong-auth-test-" + Guid.NewGuid().ToString("N"));
        var previousName = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME");
        var previousPassword = Environment.GetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD");
        try
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", "test-admin");
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", "test-only-password-9341");
            var settings = new ClientSettings { DataDirectory = dir, AdminOrigin = "http://127.0.0.1:8080", SecureCookie = false };
            var auth = new AdminAuth(settings);
            if (File.ReadAllText(Path.Combine(dir, "admin.json")).Contains("test-only-password")) throw new Exception("PLAINTEXT_PASSWORD");
            await RejectAsync(() => auth.LoginAsync("test-admin", "wrong", default), "ADMIN_LOGIN_FAILED");
            var session = await auth.LoginAsync("test-admin", "test-only-password-9341", default);
            var ctx = new DefaultHttpContext();
            ctx.Request.Headers.Origin = settings.AdminOrigin;
            ctx.Request.Headers["X-Tong-Admin"] = "1";
            Reject(() => auth.ValidateMutation(ctx, session), "ADMIN_CSRF_REJECTED");
            ctx.Request.Headers["X-CSRF-Token"] = session.Csrf;
            auth.ValidateMutation(ctx, session);
            ctx.Request.Headers.Origin = "https://foreign.example";
            Reject(() => auth.ValidateMutation(ctx, session), "ADMIN_ORIGIN_REJECTED");
            auth.SetCookie(ctx, session);
            string cookie = ctx.Response.Headers.SetCookie.ToString();
            if (!cookie.Contains("httponly", StringComparison.OrdinalIgnoreCase) || !cookie.Contains("samesite=strict", StringComparison.OrdinalIgnoreCase)) throw new Exception("COOKIE_FLAGS");
            var revoked = auth.Revoked(session.Id);
            ctx.Request.Headers.Origin = settings.AdminOrigin;
            ctx.Items["admin"] = session;
            var accessor = new HttpContextAccessor { HttpContext = ctx };
            var gate = new OperationGate(accessor, auth);
            using var held = await gate.EnterAsync(default);
            var queued = gate.EnterAsync(default);
            auth.Logout(ctx, session);
            try { using var unexpected = await queued; throw new Exception("REVOKED_QUEUED_MUTATION_STARTED"); }
            catch (OperationCanceledException) { }
            Reject(() => auth.ValidateMutation(ctx, session), "ADMIN_SESSION_REQUIRED");
            if (!revoked.IsCancellationRequested) throw new Exception("SESSION_STREAM_NOT_REVOKED");
            if (auth.Find(session.Id) is not null) throw new Exception("SESSION_NOT_REVOKED");
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", "other-test-password");
            var restarted = new AdminAuth(settings);
            await restarted.LoginAsync("test-admin", "test-only-password-9341", default);
            await RejectAsync(() => restarted.LoginAsync("test-admin", "other-test-password", default), "ADMIN_LOGIN_FAILED");
            if (restarted.Find(session.Id) is not null) throw new Exception("SESSION_PERSISTED");
            for (int i = 0; i < 3; i++) await RejectAsync(() => auth.LoginAsync("test-admin", "wrong", default), "ADMIN_LOGIN_FAILED");
            await RejectAsync(() => auth.LoginAsync("test-admin", "wrong", default), "ADMIN_LOGIN_RATE_LIMIT");
            if (!OperatingSystem.IsWindows() && File.GetUnixFileMode(Path.Combine(dir, "admin.json")) != (UnixFileMode.UserRead | UnixFileMode.UserWrite)) throw new Exception("PRIVATE_MODE");
            Console.WriteLine("PASS admin hash, exact origin, CSRF, cookie flags, logout, restart, rate limit, permissions");
        }
        finally
        {
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_USERNAME", previousName);
            Environment.SetEnvironmentVariable("TONG_BOT_ADMIN_PASSWORD", previousPassword);
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
        }
    }
    private static void Reject(Action action, string code)
    { try { action(); } catch (ClientFault e) when (e.Code == code) { return; } throw new Exception("EXPECTED_" + code); }
    private static async Task RejectAsync(Func<Task<AdminSession>> action, string code)
    { try { await action(); } catch (ClientFault e) when (e.Code == code) { return; } throw new Exception("EXPECTED_" + code); }
}
