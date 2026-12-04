using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.AspNetCore.Http.Features;
using Tong.Bot.Domain;
using Tong.Bot.OneBot;
using Tong.Bot.Security;
using Tong.Bot.Storage;

namespace Tong.Bot.Web;

public static class AdminEndpoints
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    public static void MapAdmin(this WebApplication app)
    {
        var group = app.MapGroup("/admin/api");
        group.MapGet("/session", (HttpContext ctx, AdminAuth auth) =>
        {
            var session = auth.Find(ctx);
            return Results.Json(new { authenticated = session is not null, initialized = auth.Initialized,
                csrf = session?.Csrf, username = session?.Username });
        });
        group.MapPost("/auth/login", async (HttpContext ctx, AdminAuth auth, AuditTrail audit) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "username", "password");
            try
            {
                var session = await auth.LoginAsync(body.Text("username", 64), body.Text("password", 256), ctx.RequestAborted);
                auth.SetCookie(ctx, session);
                audit.Add("admin_login", "succeeded");
                return Results.Json(new { csrf = session.Csrf, username = session.Username });
            }
            catch { audit.Add("admin_login", "failed"); throw; }
        });
        group.MapPost("/auth/logout", (HttpContext ctx, AdminAuth auth, MigrationPreviews previews, AuditTrail audit) =>
        {
            var session = (AdminSession)ctx.Items["admin"]!;
            previews.RemoveSession(session.Id);
            auth.Logout(ctx, session);
            audit.Add("admin_logout", "succeeded");
            return Results.Json(new { ok = true });
        });
        group.MapGet("/instances", async (IRuntimeManager runtime, CancellationToken ct) => Results.Json(await runtime.ListAsync(ct)));
        group.MapPost("/instances", async (HttpContext ctx, IInstanceStore store, IRuntimeManager runtime, OperationGate gate, AuditTrail audit) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "displayName", "profile", "deviceName");
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            if ((await store.ListAsync(ctx.RequestAborted)).Count >= 32) throw new ClientFault("INSTANCE_LIMIT", 429);
            string profile = body.Text("profile", 64);
            var device = DeviceFactory.Create(profile);
            string name = body.Text("deviceName", 64, true);
            if (name.Length != 0) device = device with { Name = name, Model = profile == Profiles.Linux ? name : device.Model };
            var record = new InstanceRecord { Id = DeviceFactory.NewId(), DisplayName = body.Text("displayName", 128), Profile = profile, Device = device };
            await store.SaveAsync(record, false, ctx.RequestAborted);
            audit.Add("instance_create", "succeeded");
            return Results.Json(await runtime.GetStatusAsync(record.Id, ctx.RequestAborted));
        });
        group.MapPatch("/instances/{id}", async (string id, HttpContext ctx, IInstanceStore store, IRuntimeManager runtime, OperationGate gate) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "displayName", "deviceName");
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            var record = await store.GetAsync(id, ctx.RequestAborted);
            if (body.ContainsKey("displayName")) record = record with { DisplayName = body.Text("displayName", 128) };
            if (body.ContainsKey("deviceName"))
            {
                var status = await runtime.GetStatusAsync(id, ctx.RequestAborted);
                if (record.Device.Bound || status.State is not ("offline" or "stopped" or "error")) throw new ClientFault("DEVICE_BOUND_REQUIRES_NEW_LOGIN_INSTANCE", 409);
                string name = body.Text("deviceName", 64);
                record = record with { Device = record.Device with { Name = name, Model = record.Profile == Profiles.Linux ? name : record.Device.Model } };
            }
            await store.SaveAsync(record, true, ctx.RequestAborted);
            return Results.Json(await runtime.GetStatusAsync(id, ctx.RequestAborted));
        });
        group.MapPost("/instances/{id}/start", async (string id, HttpContext ctx, IRuntimeManager runtime, OperationGate gate) =>
        {
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            await runtime.StartAsync(id, ctx.RequestAborted);
            return Results.Json(await runtime.GetStatusAsync(id, ctx.RequestAborted));
        });
        group.MapPost("/instances/{id}/stop", async (string id, HttpContext ctx, IRuntimeManager runtime, OperationGate gate) =>
        {
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            await runtime.StopAsync(id, false, ctx.RequestAborted);
            return Results.Json(await runtime.GetStatusAsync(id, ctx.RequestAborted));
        });
        group.MapPost("/instances/{id}/logout", async (string id, HttpContext ctx, IRuntimeManager runtime, OperationGate gate, AuditTrail audit) =>
        {
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            await runtime.StopAsync(id, true, ctx.RequestAborted);
            audit.Add("account_logout", "succeeded");
            return Results.Json(await runtime.GetStatusAsync(id, ctx.RequestAborted));
        });
        group.MapGet("/instances/{id}/qr", async (string id, IRuntimeManager runtime, CancellationToken ct) =>
            Results.File(await runtime.GetQrAsync(id, ct), "image/png"));
        group.MapGet("/catalog", (IActionDispatcher dispatcher) => Results.Json(dispatcher.Catalog));
        group.MapPost("/debug/upload", (Delegate)MediaUpload.Handle);
        group.MapGet("/nodes", (OneBotNodeRegistry nodes) => Results.Json(nodes.Snapshot()));
        group.MapGet("/sign/status", async (SignHealth health, CancellationToken ct) => Results.Json(await health.GetAsync(ct)));
        group.MapPost("/debug/call", async (HttpContext ctx, IActionDispatcher dispatcher) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "instanceId", "action", "params", "echo");
            if (body["params"] is not null and not JsonObject) throw new ClientFault("PARAMS_OBJECT_REQUIRED");
            return Results.Json(await dispatcher.DispatchAsync(body.Text("instanceId", 64), body.Text("action", 128),
                body["params"]?.AsObject() ?? new(), body["echo"], ctx.RequestAborted));
        });
        group.MapGet("/logs", (EventHub hub) => Results.Json(hub.SnapshotQq(limit: 512).Select(x => x.Data)));
        group.MapGet("/audit", (AuditTrail audit) => Results.Json(audit.Snapshot()));
        group.MapGet("/streams/status", (EventHub hub) => Results.Json(new { streams = hub.GetStatistics(), persistence = false, retention = "memory-only; latest 512 records; cleared at restart" }));
        group.MapGet("/events", StreamEvents);
        group.MapMigration();
    }

    // Kept separately mappable so integration checks run these exact handlers with an offline runtime.
    public static void MapMigration(this RouteGroupBuilder group)
    {
        group.MapPost("/instances/{id}/export", async (string id, HttpContext ctx, IRuntimeManager runtime, MigrationService migration, OperationGate gate, AuditTrail audit) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "password", "stopSource");
            string password = body.Text("password", 1024);
            MigrationService.ValidatePassword(password);
            bool stopSource = body.Flag("stopSource", true);
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            InstanceRecord? record = null;
            try
            {
                record = await runtime.SnapshotAsync(id, stopSource, ctx.RequestAborted);
                var bytes = migration.Encrypt(record, password);
                audit.Add("state_export", "succeeded", record.Tickets.Uin);
                return Results.File(bytes, "application/octet-stream", "tong-login-state.tongstate");
            }
            catch { audit.Add("state_export", "failed"); throw; }
            finally { if (record is not null) MigrationService.ClearSensitive(record); }
        });
        group.MapPost("/migration/preview", async (HttpContext ctx, MigrationService migration, MigrationPreviews previews, OperationGate gate, AuditTrail audit) =>
        {
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            byte[]? bytes = null;
            InstanceRecord? record = null;
            try
            {
                var upload = await ReadMigrationUploadAsync(ctx);
                bytes = upload.Data;
                record = migration.Decrypt(bytes, upload.Password);
                var preview = migration.Preview(record);
                ctx.RequestAborted.ThrowIfCancellationRequested();
                string previewId = previews.Put(((AdminSession)ctx.Items["admin"]!).Id, record);
                audit.Add("state_preview", "succeeded", record.Tickets.Uin);
                return Results.Json(new { previewId, account = preview.MaskedAccount, profile = record.Profile,
                    deviceName = record.Device.Name, deviceModel = record.Device.Model, hasTickets = preview.HasTickets,
                    conditions = new[] { "停止源实例后再启动目标，避免同时运行。", "QQ 票据必须有效，QQ 可能要求重新验证。",
                        record.Profile == Profiles.Mac ? "Mac 必须保持原 sign 的设备标签与 GUID；更换 sign 部署需兼容的服务端设备存储，禁止导入安全 token。" : "目标重新创建 Linux sign 上下文并完成安全认证。" } });
            }
            catch { audit.Add("state_preview", "failed"); throw; }
            finally
            {
                if (bytes is not null) CryptographicOperations.ZeroMemory(bytes);
                if (record is not null) MigrationService.ClearSensitive(record);
            }
        });
        group.MapPost("/migration/import", async (HttpContext ctx, IInstanceStore store, IRuntimeManager runtime,
            MigrationService migration, MigrationPreviews previews, OperationGate gate, AuditTrail audit) =>
        {
            var body = await JsonInput.ReadAsync(ctx.Request, "previewId", "overwriteId");
            using var operation = await gate.EnterAsync(ctx.RequestAborted);
            string previewId = body.Text("previewId", 64);
            var record = previews.Peek(previewId, ((AdminSession)ctx.Items["admin"]!).Id);
            IReadOnlyList<InstanceRecord>? all = null;
            try
            {
                string overwriteId = body.Text("overwriteId", 64, true);
                bool overwrite = overwriteId.Length != 0;
                if (overwrite) InstanceValidation.ValidateId(overwriteId);
                all = await store.ListAsync(ctx.RequestAborted);
                // Check every conflicting identity, including UID/sign label, before any state change.
                if (all.Any(x => x.Id != overwriteId && (x.Id == record.Id || InstanceValidation.HasIdentityConflict(x, record))))
                    throw new ClientFault("MIGRATION_INSTANCE_CONFLICT", 409);
                string state = "stopped";
                if (overwrite)
                {
                    if (!all.Any(x => x.Id == overwriteId)) throw new ClientFault("instance_not_found", 404);
                    var status = await runtime.GetStatusAsync(overwriteId, ctx.RequestAborted);
                    if (status.Connected || status.Online || status.State is not ("stopped" or "logged_out" or "offline"))
                        throw new ClientFault("MIGRATION_TARGET_MUST_BE_STOPPED", 409);
                    state = status.State;
                    record = record with { Id = overwriteId };
                }
                else if (all.Count >= 32) throw new ClientFault("INSTANCE_LIMIT", 429);
                // No implicit StopAsync: failed preflight or write must not mutate the target runtime.
                var response = Results.Json(new InstanceStatus(record.Id, record.DisplayName, record.Profile, record.Device,
                    record.Tickets.Uin, record.Tickets.Nickname, state, false, false, false, false, null,
                    record.Tickets.Values.TryGetValue("A1", out var a1) && a1.Length != 0));
                await migration.ImportAsync(store, record, overwrite, ctx.RequestAborted);
                previews.Remove(previewId);
                audit.Add("state_import", "succeeded", record.Tickets.Uin);
                return response; // Avoid a fallible runtime read after commit/token consumption.
            }
            catch { audit.Add("state_import", "failed"); throw; }
            finally
            {
                MigrationService.ClearSensitive(record);
                if (all is not null) foreach (var existing in all) MigrationService.ClearSensitive(existing);
            }
        });
    }

    public const int MaxMigrationRequestBytes = MigrationService.MaxFileBytes + 16 * 1024;

    private static async Task<(byte[] Data, string Password)> ReadMigrationUploadAsync(HttpContext ctx)
    {
        if (ctx.Request.ContentType?.Split(';', 2)[0].Trim().Equals("multipart/form-data", StringComparison.OrdinalIgnoreCase) != true)
            throw new ClientFault("MULTIPART_REQUIRED", 415);
        if (ctx.Request.ContentLength > MaxMigrationRequestBytes) throw new ClientFault("MIGRATION_SIZE_INVALID", 413);
        var raw = new byte[MaxMigrationRequestBytes + 1];
        var originalBody = ctx.Request.Body;
        var previousForm = ctx.Features.Get<IFormFeature>();
        byte[]? fileBytes = null;
        try
        {
            int length = 0;
            while (length < raw.Length)
            {
                int read = await originalBody.ReadAsync(raw.AsMemory(length), ctx.RequestAborted);
                if (read == 0) break;
                length += read;
            }
            if (length > MaxMigrationRequestBytes) throw new ClientFault("MIGRATION_SIZE_INVALID", 413);
            using var body = new MemoryStream(raw, 0, length, writable: false, publiclyVisible: true);
            ctx.Request.Body = body;
            // Bounded seekable input: form files stay in this buffer and never spill credentials to a temp file.
            ctx.Features.Set<IFormFeature>(new FormFeature(ctx.Request, new FormOptions
            {
                MultipartBodyLengthLimit = MaxMigrationRequestBytes, MemoryBufferThreshold = MaxMigrationRequestBytes,
                ValueLengthLimit = 1024, ValueCountLimit = 2, MultipartHeadersCountLimit = 8,
                MultipartHeadersLengthLimit = 4096, MultipartBoundaryLengthLimit = 128
            }));
            IFormCollection form;
            try { form = await ctx.Request.ReadFormAsync(ctx.RequestAborted); }
            // The parser reads only the bounded in-memory body here; truncated multipart is an input error.
            catch (InvalidDataException) { throw new ClientFault("MIGRATION_FORM_INVALID"); }
            catch (IOException) { throw new ClientFault("MIGRATION_FORM_INVALID"); }
            if (form.Files.Count != 1 || form.Files[0].Name != "file" || form.Keys.Any(k => k != "password"))
                throw new ClientFault("MIGRATION_FORM_INVALID");
            if (form["password"].Count != 1) throw new ClientFault("MIGRATION_PASSWORD_REQUIRED");
            string password = form["password"].ToString();
            MigrationService.ValidatePassword(password);
            var file = form.Files[0];
            if (file.Length is <= 0 or > MigrationService.MaxFileBytes) throw new ClientFault("MIGRATION_SIZE_INVALID", 413);
            fileBytes = new byte[checked((int)file.Length)];
            using var source = file.OpenReadStream();
            await source.ReadExactlyAsync(fileBytes, ctx.RequestAborted);
            return (fileBytes, password);
        }
        catch { if (fileBytes is not null) CryptographicOperations.ZeroMemory(fileBytes); throw; }
        finally
        {
            ctx.Request.Body = originalBody;
            ctx.Features.Set(previousForm);
            CryptographicOperations.ZeroMemory(raw);
        }
    }
    private static async Task StreamEvents(HttpContext ctx, EventHub hub, AdminAuth auth)
    {
        var session = (AdminSession)ctx.Items["admin"]!;
        var cursor = ctx.Request.Query["after"].FirstOrDefault() ?? ctx.Request.Headers["Last-Event-ID"].FirstOrDefault();
        long? after = null;
        if (cursor is not null) { if (!long.TryParse(cursor, out long value) || value < 0) throw new ClientFault("CURSOR_INVALID"); after = value; }
        await using var subscription = hub.SubscribeDiagnostics(after);
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(ctx.RequestAborted, subscription.Disconnected, auth.Revoked(session.Id));
        ctx.Response.ContentType = "text/event-stream";
        ctx.Response.Headers["X-Accel-Buffering"] = "no";
        if (subscription.Error is HubGapException cursorError)
        {
            await WriteFrame(ctx, new { sequence = 0, time = DateTimeOffset.UtcNow, kind = "stream_reset", data = new { code = cursorError.Code, count = cursorError.Missed } }, null, ctx.RequestAborted);
            return;
        }
        long dropped = 0;
        try
        {
            while (!linked.IsCancellationRequested && auth.Find(session.Id) is not null)
            {
                long current = subscription.DroppedCount;
                if (current > dropped)
                {
                    await WriteFrame(ctx, new { sequence = 0, time = DateTimeOffset.UtcNow, kind = "dropped", data = new { count = current - dropped } }, null, linked.Token);
                    dropped = current;
                }
                while (subscription.Reader.TryRead(out var item))
                {
                    if (auth.Find(session.Id) is null) return;
                    await WriteFrame(ctx, item.Data, item.Sequence, linked.Token);
                }
                using var wait = CancellationTokenSource.CreateLinkedTokenSource(linked.Token);
                wait.CancelAfter(TimeSpan.FromSeconds(1));
                try { if (!await subscription.Reader.WaitToReadAsync(wait.Token)) break; }
                catch (OperationCanceledException) when (!linked.IsCancellationRequested)
                {
                    await ctx.Response.WriteAsync(": keepalive\n\n", linked.Token);
                    await ctx.Response.Body.FlushAsync(linked.Token);
                }
            }
        }
        catch (OperationCanceledException) { }
        catch (IOException) { }
    }
    private static async Task WriteFrame(HttpContext ctx, object value, long? sequence, CancellationToken ct)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(TimeSpan.FromSeconds(10));
        string text = (sequence.HasValue ? "id: " + sequence.Value + "\n" : "") + "data: " + JsonSerializer.Serialize(value, Json) + "\n\n";
        await ctx.Response.WriteAsync(text, deadline.Token);
        await ctx.Response.Body.FlushAsync(deadline.Token);
    }
}
