using Microsoft.AspNetCore.Http.Features;
using Microsoft.Extensions.FileProviders;
using Tong.Bot.Domain;
using Tong.Bot.OneBot;
using Tong.Bot.Runtime;
using Tong.Bot.Security;
using Tong.Bot.Storage;
using Tong.Bot.Web;

var builder = WebApplication.CreateBuilder(args);
if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("ASPNETCORE_URLS"))) builder.WebHost.UseUrls("http://127.0.0.1:8080");
builder.Logging.ClearProviders();
builder.Logging.AddSimpleConsole(options => { options.SingleLine = true; options.TimestampFormat = "yyyy-MM-dd HH:mm:ss "; });
builder.Logging.SetMinimumLevel(LogLevel.Warning);
builder.WebHost.ConfigureKestrel(options =>
{
    options.AddServerHeader = false;
    options.Limits.MaxRequestBodySize = 2 * 1024 * 1024;
    options.Limits.MaxConcurrentConnections = 256;
    options.Limits.MaxConcurrentUpgradedConnections = 128;
});
builder.Services.Configure<FormOptions>(options =>
{
    options.MultipartBodyLengthLimit = 600 * 1024;
    options.MemoryBufferThreshold = 600 * 1024;
    options.ValueLengthLimit = 1024;
    options.ValueCountLimit = 4;
    options.MultipartHeadersLengthLimit = 8192;
});
builder.Services.ConfigureHttpJsonOptions(options =>
{
    options.SerializerOptions.MaxDepth = 32;
    options.SerializerOptions.AllowDuplicateProperties = false;
});
var settings = Tong.Bot.Web.Configuration.Load();
builder.Services.AddSingleton(settings);
builder.Services.AddSingleton<IInstanceStore, FileInstanceStore>();
builder.Services.AddSingleton<IRuntimeManager, RuntimeManager>();
builder.Services.AddOneBot();
builder.Services.AddSingleton<IOneBotConnectionStore, FileOneBotConnectionStore>();
builder.Services.AddOneBotConnections();
builder.Services.AddSingleton<AdminAuth>();
builder.Services.AddSingleton<AuditTrail>();
builder.Services.AddSingleton<OperationGate>();
builder.Services.AddHttpContextAccessor();
builder.Services.AddSingleton<SignHealth>();
builder.Services.AddSingleton<MigrationService>();
builder.Services.AddSingleton<MigrationPreviews>();
builder.Services.AddHostedService(sp => sp.GetRequiredService<MigrationPreviews>());

var app = builder.Build();
_ = app.Services.GetRequiredService<AdminAuth>();
app.UseTongGuard();
app.UseWebSockets(new WebSocketOptions { KeepAliveInterval = TimeSpan.FromSeconds(30) });
app.MapGet("/healthz", () => Results.Json(new { service = "Tong.Bot", version = "0.1.0", healthy = true }));
app.MapAdmin();
app.MapOneBotConnections();
app.MapOneBot();

var webRoot = app.Environment.WebRootPath ?? Path.Combine(app.Environment.ContentRootPath, "wwwroot");
if (Directory.Exists(webRoot))
{
    var provider = new PhysicalFileProvider(webRoot);
    app.UseStaticFiles(new StaticFileOptions { FileProvider = provider, RequestPath = "/admin", OnPrepareResponse = context =>
    {
        context.Context.Response.Headers.CacheControl = context.File.Name == "index.html" ? "no-store" : "public,max-age=3600";
    }});
    app.MapGet("/admin/{**path:nonfile}", (string? path) => path is not null && path.StartsWith("api/", StringComparison.Ordinal)
        ? Results.NotFound() : Results.File(Path.Combine(webRoot, "index.html"), "text/html"));
}
else app.MapGet("/admin/{**path}", () => Results.Json(new { error = "WEB_BUILD_REQUIRED", command = "npm ci --prefix web && npm run build --prefix web" }, statusCode: 503));
if (string.IsNullOrWhiteSpace(settings.OneBotInstanceId)) app.MapGet("/", () => Results.Redirect("/admin/"));
await app.RunAsync();

public partial class Program;
