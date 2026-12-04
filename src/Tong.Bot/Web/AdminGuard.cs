using System.Text.Json;
using Tong.Bot.Domain;
using Tong.Bot.Security;

namespace Tong.Bot.Web;

public static class AdminGuard
{
    public static void UseTongGuard(this WebApplication app)
    {
        app.Use(async (ctx, next) =>
        {
            var originalAbort = ctx.RequestAborted;
            CancellationTokenSource? sessionAbort = null;
            ctx.Response.Headers["X-Content-Type-Options"] = "nosniff";
            ctx.Response.Headers["Referrer-Policy"] = "no-referrer";
            ctx.Response.Headers["X-Frame-Options"] = "DENY";
            if (ctx.Request.Path.StartsWithSegments("/admin")) ctx.Response.Headers.CacheControl = "no-store";
            ctx.Response.Headers["Content-Security-Policy"] = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";
            try
            {
                if (ctx.Request.Path.StartsWithSegments("/admin/api"))
                {
                    ctx.Response.Headers.CacheControl = "no-store";
                    var auth = ctx.RequestServices.GetRequiredService<AdminAuth>();
                    bool login = ctx.Request.Path == "/admin/api/auth/login";
                    bool sessionEndpoint = ctx.Request.Path == "/admin/api/session" && HttpMethods.IsGet(ctx.Request.Method);
                    var session = auth.Find(ctx);
                    if (!login && !sessionEndpoint && session is null) throw new ClientFault("ADMIN_SESSION_REQUIRED", 401);
                    if (!HttpMethods.IsGet(ctx.Request.Method) && !HttpMethods.IsHead(ctx.Request.Method))
                        auth.ValidateMutation(ctx, session, login);
                    ctx.Items["admin"] = session;
                    if (session is not null && ctx.Request.Path != "/admin/api/auth/logout")
                    {
                        sessionAbort = CancellationTokenSource.CreateLinkedTokenSource(originalAbort, auth.Revoked(session.Id));
                        var remaining = session.Expires - DateTimeOffset.UtcNow;
                        sessionAbort.CancelAfter(remaining > TimeSpan.Zero ? remaining : TimeSpan.Zero);
                        ctx.RequestAborted = sessionAbort.Token;
                    }
                }
                await next();
            }
            catch (Exception error) when (!ctx.Response.HasStarted)
            {
                var (status, code) = error switch
                {
                    ClientFault fault => (fault.Status, fault.Code),
                    JsonException => (400, "JSON_INVALID"),
                    BadHttpRequestException bad => (bad.StatusCode, "REQUEST_INVALID"),
                    OperationCanceledException => (408, "REQUEST_CANCELLED"),
                    _ => (500, "INTERNAL_ERROR")
                };
                if (status >= 500)
                {
                    // The exception may contain protocol material: log only type and generated correlation ID.
                    var id = Guid.NewGuid().ToString("N");
                    app.Logger.LogError("Service diagnostic {Code} {Type} {Correlation}", code, error.GetType().Name, id);
                    ctx.Response.Headers["X-Tong-Error"] = id;
                }
                ctx.Response.StatusCode = status;
                await ctx.Response.WriteAsJsonAsync(new { error = code }, cancellationToken: originalAbort);
            }
            catch (OperationCanceledException) when (ctx.RequestAborted.IsCancellationRequested) { }
            finally { ctx.RequestAborted = originalAbort; sessionAbort?.Dispose(); }
        });
    }
}
