using System.Text.Json.Nodes;
using Lagrange.Core;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Events.EventArgs;
using Lagrange.Core.Message;
using Lagrange.Core.Message.Entities;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

public sealed partial class RuntimeManager
{
    private void WireEvents(Slot slot, Run run, BotContext bot)
    {
        bool Current() => IsCurrent(slot,run) && ReferenceEquals(run.Bot,bot);
        JsonObject Base(string post) => new() { ["time"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["self_id"] = bot.BotUin, ["post_type"] = post };
        void Emit(JsonObject data) { if (Current()) events.OneBot(run.Record.Id,data); }
        bot.EventInvoker.RegisterEvent<BotTransportDiagnosticEvent>((_,e) => {
            if (!Current()) return;
            events.Publish("protocol.transport",run.Record.Id,new JsonObject {
                ["code"] = e.Code, ["phase"] = e.Phase, ["attempt"] = run.Attempt,
                ["expected_connection"] = e.ExpectedConnection, ["actual_connection"] = e.ActualConnection,
                ["connected"] = e.Connected, ["identity_matches"] = e.IdentityMatches,
                ["account_matches"] = e.AccountMatches, ["cancelled"] = e.Cancelled });
        });
        bot.EventInvoker.RegisterEvent<BotQrCodeEvent>((_,e) => { if (Current()) { run.Qr = e.Image.ToArray(); run.State = "waiting_scan"; Lifecycle(run,"waiting_scan"); } });
        bot.EventInvoker.RegisterEvent<BotQrCodeQueryEvent>((_,e) => {
            if (!Current()) return;
            if (e.State == BotQrCodeQueryEvent.TransEmpState.WaitingForConfirm && run.State != "waiting_confirm") { run.State = "waiting_confirm"; Lifecycle(run,"waiting_confirm"); }
            if (e.State is BotQrCodeQueryEvent.TransEmpState.CodeExpired or BotQrCodeQueryEvent.TransEmpState.Canceled or BotQrCodeQueryEvent.TransEmpState.Invalid)
            { run.Qr = null; run.Error = "qr_" + e.State.ToString().ToLowerInvariant(); }
        });
        bot.EventInvoker.RegisterEvent<BotOfflineEvent>((_,e) => { if (Current()) { run.State = "disconnected"; if (e.Reason == BotOfflineEvent.Reasons.Kicked) run.Error = "qq_kicked"; } });
        bot.EventInvoker.RegisterEvent<BotLoginEvent>((_,e) => { if (Current() && e.State != 0) run.Error = "QQ_LOGIN_REJECTED_" + e.State; });
        bot.EventInvoker.RegisterEvent<BotLogEvent>((_,e) => {
            if (!Current()) return;
            // Never serialize raw SDK logs: they may include QR URLs, packet bodies or credentials.
            events.Publish("protocol.log",run.Record.Id,new JsonObject { ["code"] = "QQ_PROTOCOL_DIAGNOSTIC", ["level"] = e.Level.ToString() });
        });
        bot.EventInvoker.RegisterEvent<BotMessageEvent>((_,e) => {
            if (!Current()) return;
            var msg = e.Message; var data = MessageObject(run,msg,true); Emit(data);
            var (group,peer) = MessageIndex.Chat(msg);
            bool outgoing = msg.Contact.Uin == bot.BotUin;
            if (!run.Messages.MarkLogged(data["message_id"]!.GetValue<int>())) return;
            if (!group && outgoing) peer = msg.Receiver.Uin;
            string chat = msg.Contact is BotGroupMember m ? SafeName(m.Group.GroupName,peer) : ContactName(outgoing ? msg.Receiver : msg.Contact);
            events.Qq(new QqLog(DateTimeOffset.UtcNow,run.Record.Id,bot.BotUin,outgoing ? "out" : "in","message",group ? "group" : "private",peer,
                chat,msg.Contact.Uin,ContactName(msg.Contact),Preview(msg.Entities)));
        });
        bot.EventInvoker.RegisterEvent<BotGroupMemberIncreaseEvent>((_,e) => {
            var data = Base("notice"); data["notice_type"] = "group_increase"; data["sub_type"] = e.InvitorUin != 0 ? "invite" : "approve";
            data["group_id"] = e.GroupUin; data["user_id"] = e.MemberUin; data["operator_id"] = e.OperatorUin;
            data["inviter_id"] = e.InvitorUin; data["qq_type"] = e.Type; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotGroupMemberDecreaseEvent>((_,e) => {
            var data = Base("notice"); data["notice_type"] = "group_decrease";
            data["sub_type"] = e.OperatorUin is null || e.OperatorUin == e.UserUin ? "leave" : e.UserUin == bot.BotUin ? "kick_me" : "kick";
            data["group_id"] = e.GroupUin; data["user_id"] = e.UserUin; data["operator_id"] = e.OperatorUin; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotGroupRecallEvent>((_,e) => {
            var data = Base("notice"); data["notice_type"] = "group_recall"; data["group_id"] = e.GroupUin;
            data["user_id"] = e.AuthorUin; data["operator_id"] = e.OperatorUin; data["message_id"] = run.Messages.Find(true,e.GroupUin,e.Sequence);
            data["qq_sequence"] = e.Sequence.ToString(); data["tip"] = e.Tip; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotFriendRecallEvent>((_,e) => {
            var data = Base("notice"); data["notice_type"] = "friend_recall"; data["user_id"] = e.AuthorUin;
            data["message_id"] = run.Messages.Find(false,e.PeerUin,e.Sequence); data["qq_sequence"] = e.Sequence.ToString(); data["tip"] = e.Tip; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotGroupNudgeEvent>((_,e) => {
            var data = Base("notice"); data["notice_type"] = "notify"; data["sub_type"] = "poke"; data["group_id"] = e.GroupUin;
            data["user_id"] = e.OperatorUin; data["target_id"] = e.TargetUin; data["action"] = e.Action; data["suffix"] = e.Suffix; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotFriendRequestEvent>((_,e) => {
            var data = Base("request"); data["request_type"] = "friend"; data["user_id"] = e.InitiatorUin;
            data["comment"] = e.Message; data["source"] = e.Source; data["flag"] = "friend:" + e.InitiatorUin + ":" + Guid.NewGuid().ToString("N");
            data["approval_supported"] = false; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotGroupJoinNotificationEvent>((_,e) => {
            var n = e.Notification;
            if (n.State != BotGroupNotificationState.Wait) return;
            var data = Base("request"); data["request_type"] = "group"; data["sub_type"] = "add";
            data["group_id"] = n.GroupUin; data["user_id"] = n.TargetUin; data["comment"] = n.Comment;
            data["flag"] = $"group:{n.GroupUin}:{n.Sequence}:add"; data["filtered"] = n.IsFiltered; data["approval_supported"] = false; Emit(data);
        });
        bot.EventInvoker.RegisterEvent<BotGroupInviteNotificationEvent>((_,e) => {
            var n = e.Notification;
            if (n.State != BotGroupNotificationState.Wait) return;
            var data = Base("request"); data["request_type"] = "group"; data["sub_type"] = "invite";
            data["group_id"] = n.GroupUin; data["user_id"] = n.InviterUin; data["target_id"] = n.TargetUin; data["comment"] = "";
            data["flag"] = $"group:{n.GroupUin}:{n.Sequence}:invite"; data["filtered"] = n.IsFiltered; data["approval_supported"] = false; Emit(data);
        });
    }
    private static JsonObject Segment(string type, JsonObject data) => new() { ["type"] = type, ["data"] = data };
    private static JsonObject MessageObject(Run run, BotMessage message, bool asEvent)
    {
        var (group,peer) = MessageIndex.Chat(message);
        var array = new JsonArray(); var unsupported = new JsonArray();
        foreach (var entity in message.Entities)
        {
            switch (entity)
            {
                case TextEntity text: array.Add(Segment("text",new JsonObject { ["text"] = text.Text })); break;
                case MentionEntity at: array.Add(Segment("at",new JsonObject { ["qq"] = at.Uin == 0 ? "all" : at.Uin.ToString() })); break;
                case FaceEntity face: array.Add(Segment("face",new JsonObject { ["id"] = face.FaceId.ToString() })); break;
                case ReplyEntity reply:
                    var id = run.Messages.Find(group,peer,reply.SrcSequence);
                    if (id is not null) array.Add(Segment("reply",new JsonObject { ["id"] = id.ToString() }));
                    else { array.Add(Segment("text",new JsonObject { ["text"] = "[回复未缓存消息]" })); unsupported.Add("uncached_reply"); }
                    break;
                case RichMediaEntityBase media:
                    var kind = media is ImageEntity ? "image" : media is RecordEntity ? "record" : media is VideoEntity ? "video" : "file";
                    array.Add(Segment(kind,new JsonObject { ["file"] = media.FileUuid, ["url"] = media.FileUrl, ["name"] = media.FileName })); break;
                case LightAppEntity app: array.Add(Segment("json",new JsonObject { ["data"] = app.Payload })); break;
                case UnsupportedEntity unknown:
                    array.Add(Segment("text",new JsonObject { ["text"] = "[未支持消息段:" + unknown.Kind + "]" })); unsupported.Add(unknown.Kind); break;
                default:
                    var name = entity.GetType().Name;
                    array.Add(Segment("text",new JsonObject { ["text"] = "[未支持消息段:" + name + "]" })); unsupported.Add(name); break;
            }
        }
        var sender = message.Contact is BotGroupMember member ? Member(member) : new JsonObject { ["user_id"] = message.Contact.Uin, ["nickname"] = message.Contact.Nickname };
        var result = new JsonObject { ["time"] = message.Time, ["self_id"] = run.Bot?.BotUin ?? run.Record.Tickets.Uin,
            ["message_type"] = group ? "group" : "private", ["sub_type"] = group ? "normal" : message.Type == MessageType.Temp ? "group" : "friend",
            ["message_id"] = run.Messages.Add(message,run.Bot?.BotUin ?? run.Record.Tickets.Uin), ["user_id"] = message.Contact.Uin,
            ["message"] = array, ["raw_message"] = Preview(message.Entities), ["font"] = 0, ["sender"] = sender };
        if (group) result["group_id"] = peer;
        if (unsupported.Count != 0) result["unsupported_segments"] = unsupported;
        if (asEvent) result["post_type"] = message.Contact.Uin == run.Bot?.BotUin ? "message_sent" : "message";
        return result;
    }
    private static string Preview(IEnumerable<IMessageEntity> chain)
    {
        var preview = string.Concat(chain.Select(e => e switch {
            TextEntity t => t.Text, MentionEntity a => a.Display ?? (a.Uin == 0 ? "@全体成员" : "@"+a.Uin), FaceEntity f => "[表情:"+f.FaceId+"]",
            ImageEntity => "[图片]", RecordEntity => "[语音]", VideoEntity => "[视频]", ReplyEntity => "[回复]", LightAppEntity => "[卡片]", _ => "[未支持消息段:"+e.GetType().Name+"]" }));
        preview = new string(preview.Where(c => !char.IsControl(c) || c is '\n' or '\t').ToArray());
        return preview.Length <= 4096 ? preview : preview[..4096] + "…";
    }
    private static string SafeName(string? name,long id)
    {
        var clean = new string((name ?? "").Where(c => !char.IsControl(c)).ToArray());
        return string.IsNullOrWhiteSpace(clean) ? id.ToString() : clean[..Math.Min(clean.Length,128)];
    }
    private static string ContactName(BotContact contact) => SafeName(contact switch {
        BotGroupMember m when !string.IsNullOrWhiteSpace(m.MemberCard) => m.MemberCard,
        BotFriend f when !string.IsNullOrWhiteSpace(f.Remarks) => f.Remarks,
        _ => contact.Nickname },contact.Uin);
    private void Lifecycle(Run run,string state,string? code=null)
    {
        string summary = state switch { "starting" => "正在启动协议实例", "waiting_scan" => "二维码已就绪，等待扫码", "waiting_confirm" => "已扫码，等待手机确认",
            "online" => "QQ 登录和在线登记成功", "disconnected" => "QQ 连接断开", "reconnecting" => "正在尝试恢复连接",
            "stopped" => "实例已停止，保留登录票据", "logged_out" => "实例已注销，清除本地登录票据", "error" => "协议运行失败", _ => "协议状态更新" };
        events.Qq(new QqLog(DateTimeOffset.UtcNow,run.Record.Id,run.Bot?.BotUin ?? run.Record.Tickets.Uin,"system","lifecycle","system",0,"",
            0,"",summary,code));
    }
}
