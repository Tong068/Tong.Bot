using System.Globalization;
using System.Text;
using System.Text.Json.Nodes;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Common.Interface;
using Lagrange.Core.Message;
using Lagrange.Core.Message.Entities;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

public sealed partial class RuntimeManager
{
    public static IReadOnlyList<string> SupportedActions { get; } = ["get_login_info", "get_status", "get_version_info", "get_friend_list", "get_group_list",
        "get_group_info", "get_group_member_list", "get_group_member_info", "get_stranger_info", "send_private_msg", "send_group_msg", "send_msg", "get_msg", "delete_msg"];
    public async Task<JsonNode?> InvokeAsync(string id, string action, JsonObject parameters, CancellationToken ct = default)
    {
        if (!SupportedActions.Contains(action)) throw new ClientFault("action_unsupported", 501);
        if (action == "get_status")
        {
            var s = await GetStatusAsync(id, ct);
            return new JsonObject { ["online"] = s.Online, ["good"] = s.Online && s.SignHealthy && s.TokenReady };
        }
        if (action == "get_version_info") return new JsonObject { ["app_name"] = "Tong.Bot", ["app_version"] = "0.1.0", ["protocol_version"] = "v11" };
        var slot = _slots.GetOrAdd(id, _ => new());
        await slot.Gate.WaitAsync(ct);
        try
        {
            var run = slot.Current ?? throw new ClientFault("runtime_not_online", 409);
            var bot = run.Bot;
            if (bot is null || !bot.IsOnline || !bot.IsConnected || run.Stopping) throw new ClientFault("runtime_not_online", 409);
            ct.ThrowIfCancellationRequested();
            switch (action)
            {
                case "get_login_info": return new JsonObject { ["user_id"] = bot.BotUin, ["nickname"] = bot.BotInfo?.Name ?? run.Record.Tickets.Nickname };
                case "get_friend_list": return new JsonArray((await bot.FetchFriends()).Select(x => (JsonNode)new JsonObject {
                    ["user_id"] = x.Uin, ["nickname"] = x.Nickname, ["remark"] = x.Remarks }).ToArray());
                case "get_group_list": return new JsonArray((await bot.FetchGroups()).Select(x => (JsonNode)Group(x)).ToArray());
                case "get_group_info":
                    var group = (await bot.FetchGroups(Bool(parameters,"no_cache"))).FirstOrDefault(x => x.Uin == Number(parameters,"group_id"));
                    return group is null ? throw new ClientFault("group_not_found",404) : Group(group);
                case "get_group_member_list": return new JsonArray((await bot.FetchMembers(Number(parameters,"group_id"))).Select(x => (JsonNode)Member(x)).ToArray());
                case "get_group_member_info":
                    var member = (await bot.FetchMembers(Number(parameters,"group_id"),Bool(parameters,"no_cache"))).FirstOrDefault(x => x.Uin == Number(parameters,"user_id"));
                    return member is null ? throw new ClientFault("member_not_found",404) : Member(member);
                case "get_stranger_info":
                    var stranger = await bot.FetchStranger(Number(parameters,"user_id"));
                    return new JsonObject { ["user_id"] = stranger.Uin, ["nickname"] = stranger.Nickname, ["sex"] = Sex(stranger.Gender), ["age"] = stranger.Age };
                case "get_msg": return MessageObject(run, run.Messages.Get(checked((int)Number(parameters,"message_id"))), false);
                case "delete_msg": await bot.RecallMessage(run.Messages.Get(checked((int)Number(parameters,"message_id")))); return new JsonObject();
                case "send_private_msg": case "send_group_msg": case "send_msg":
                    bool toGroup = action == "send_group_msg" || action == "send_msg" && (parameters["message_type"]?.ToString() == "group" || parameters["group_id"] is not null);
                    long target = Number(parameters, toGroup ? "group_id" : "user_id");
                    var chain = BuildMessage(run, parameters, toGroup, target);
                    // Do not abandon a mutation at HTTP cancellation: retain the operation lane until its real result.
                    var sent = toGroup ? await bot.SendGroupMessage(target, chain) : await bot.SendFriendMessage(target, chain);
                    int messageId = run.Messages.Add(sent, bot.BotUin);
                    if (run.Messages.MarkLogged(messageId))
                        events.Qq(new QqLog(DateTimeOffset.UtcNow, id, bot.BotUin, "out", "message", toGroup ? "group" : "private",
                            target, ContactName(sent.Receiver), bot.BotUin, ContactName(sent.Contact), Preview(chain)));
                    return new JsonObject { ["message_id"] = messageId };
                default: throw new ClientFault("action_unsupported",501);
            }
        }
        catch (ClientFault) { throw; }
        catch (Exception ex) { throw new ClientFault(ErrorCode(ex),502); }
        finally { slot.Gate.Release(); }
    }
    private static MessageChain BuildMessage(Run run, JsonObject p, bool group, long peer)
    {
        var chain = new MessageChain();
        if (p["message"] is JsonValue value && value.TryGetValue<string>(out var text))
        {
            if (!Bool(p,"auto_escape") && text.Contains("[CQ:",StringComparison.Ordinal)) throw new ClientFault("cq_string_unsupported",501);
            chain.Add(new TextEntity(text)); return chain;
        }
        if (p["message"] is not JsonArray segments || segments.Count is 0 or > 100) throw new ClientFault("message_invalid");
        foreach (var item in segments)
        {
            if (item is not JsonObject segment || segment["data"] is not JsonObject data) throw new ClientFault("segment_invalid");
            switch (segment["type"]?.ToString())
            {
                case "text": chain.Add(new TextEntity(data["text"]?.GetValue<string>() ?? throw new ClientFault("text_required"))); break;
                case "at":
                    var qq = data["qq"]?.ToString();
                    chain.Add(new MentionEntity(qq == "all" ? 0 : Number(data,"qq"), qq == "all" ? "@全体成员" : null)); break;
                case "face":
                    var face = Number(data,"id",true); if (face > 65535) throw new ClientFault("face_id_invalid");
                    chain.Add(new FaceEntity { FaceId = (int)face }); break;
                case "reply":
                    if (!int.TryParse(data["id"]?.ToString(), NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var replyId))
                        throw new ClientFault("invalid_reply_id");
                    var source = run.Messages.Get(replyId);
                    var (sourceGroup, sourcePeer) = MessageIndex.Chat(source);
                    if (!sourceGroup && sourcePeer == run.Bot!.BotUin) sourcePeer = source.Receiver.Uin;
                    if (sourceGroup != group || sourcePeer != peer) throw new ClientFault("reply_chat_mismatch");
                    chain.Add(new ReplyEntity(source)); break;
                case "image":
                    var file = data["file"]?.GetValue<string>() ?? "";
                    if (!file.StartsWith("base64://",StringComparison.Ordinal) || file.Length > 699061) throw new ClientFault("image_source_unsupported",501);
                    byte[] bytes; try { bytes = Convert.FromBase64String(file[9..]); } catch (FormatException) { throw new ClientFault("image_invalid"); }
                    if (bytes.Length is 0 or > 524288) throw new ClientFault("image_size_invalid");
                    if (!(bytes.AsSpan().StartsWith(new byte[]{137,80,78,71,13,10,26,10}) || bytes.AsSpan().StartsWith(new byte[]{255,216,255})
                        || bytes.AsSpan().StartsWith("GIF8"u8) || bytes.Length > 12 && bytes.AsSpan(0,4).SequenceEqual("RIFF"u8) && bytes.AsSpan(8,4).SequenceEqual("WEBP"u8)))
                        throw new ClientFault("image_format_unsupported",501);
                    chain.Add(new ImageEntity(new MemoryStream(bytes), disposeOnCompletion:true)); break;
                default: throw new ClientFault("message_segment_unsupported",501);
            }
        }
        if (Encoding.UTF8.GetByteCount(string.Concat(chain.OfType<TextEntity>().Select(x => x.Text))) > 32768) throw new ClientFault("message_too_large",413);
        return chain;
    }
    private static long Number(JsonObject p,string key,bool zero=false) => long.TryParse(p[key]?.ToString(),NumberStyles.None,CultureInfo.InvariantCulture,out var n) && n >= (zero ? 0 : 1)
        ? n : throw new ClientFault("invalid_"+key);
    private static bool Bool(JsonObject p,string key) => p[key] is JsonValue v && v.TryGetValue<bool>(out var b) && b;
    private static string Sex(BotGender gender) => gender == BotGender.Male ? "male" : gender == BotGender.Female ? "female" : "unknown";
    private static JsonObject Group(BotGroup g) => new() { ["group_id"] = g.Uin, ["group_name"] = g.GroupName, ["member_count"] = g.MemberCount, ["max_member_count"] = g.MaxMember };
    private static JsonObject Member(BotGroupMember m) => new() {
        ["group_id"] = m.Group.Uin, ["user_id"] = m.Uin, ["nickname"] = m.Nickname, ["card"] = m.MemberCard ?? "",
        ["sex"] = Sex(m.Gender), ["age"] = m.Age, ["area"] = "", ["join_time"] = m.JoinTime, ["last_sent_time"] = m.LastMsgTime,
        ["level"] = m.GroupLevel.ToString(CultureInfo.InvariantCulture), ["role"] = m.Permission.ToString().ToLowerInvariant(),
        ["title"] = m.SpecialTitle ?? "", ["unfriendly"] = false, ["title_expire_time"] = 0, ["card_changeable"] = false };
}
