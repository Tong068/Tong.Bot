using System.Text.Json.Nodes;
using Tong.Bot.Domain;

namespace Tong.Bot.OneBot;

internal static class OneBotCatalog
{
    internal static IReadOnlyList<ActionDescriptor> Create()
    {
        var friend = new JsonObject { ["user_id"] = 10001, ["nickname"] = "示例昵称", ["remark"] = "示例备注" };
        var group = new JsonObject { ["group_id"] = 10001, ["group_name"] = "示例群", ["member_count"] = 10, ["max_member_count"] = 200 };
        var member = new JsonObject
        {
            ["group_id"] = 10001, ["user_id"] = 10002, ["nickname"] = "示例昵称", ["card"] = "群名片",
            ["sex"] = "unknown", ["age"] = 0, ["area"] = "", ["join_time"] = 0, ["last_sent_time"] = 0,
            ["level"] = "", ["role"] = "member", ["unfriendly"] = false, ["title"] = "",
            ["title_expire_time"] = 0, ["card_changeable"] = false
        };
        var result = new List<ActionDescriptor>
        {
            Describe("get_login_info", "获取所选实例的实际登录 QQ 号和昵称。", [], new JsonObject { ["user_id"] = 10001, ["nickname"] = "示例昵称" }),
            Describe("get_status", "查询在线状态和整体健康状态；online=null 表示未知。", [], new JsonObject { ["online"] = true, ["good"] = true }),
            Describe("get_version_info", "查询运行时实现名称、版本和 OneBot 协议版本。", [], new JsonObject { ["app_name"] = "Tong.Bot", ["app_version"] = "0.1.0", ["protocol_version"] = "v11" }),
            Describe("get_friend_list", "查询当前账号的好友列表，包含 QQ 号、昵称和备注。", [], new JsonArray(friend)),
            Describe("get_group_list", "查询当前账号加入的群列表及成员数量。", [], new JsonArray(group.DeepClone())),
            Describe("get_group_info", "查询指定群的信息；no_cache=true 要求运行时刷新。", ["group_id", "no_cache"], group),
            Describe("get_group_member_list", "查询指定群的成员列表，部分字段可能仅在单独查询时可用。", ["group_id"], new JsonArray(member.DeepClone())),
            Describe("get_group_member_info", "查询指定群成员信息、角色和群名片。", ["group_id", "user_id", "no_cache"], member)
        };
        foreach (string action in new[] { "send_private_msg", "send_group_msg", "send_msg" })
        {
            string[] fields = action == "send_private_msg" ? ["user_id", "message", "auto_escape"] : action == "send_group_msg" ?
                ["group_id", "message", "auto_escape"] : ["message_type", "user_id", "group_id", "message", "auto_escape"];
            result.Add(Describe(action, (action == "send_private_msg" ? "向指定 QQ 发送私聊消息。" : action == "send_group_msg" ? "向指定群发送消息。" :
                "根据 message_type 或唯一目标 ID 发送私聊/群聊消息。") + "必须显式选择目标并执行；成功仅在收到真实 message_id 后返回，超时结果未知，请勿自动重试。",
                fields, new JsonObject { ["message_id"] = 123 }));
        }
        return result;
    }
    private static ActionDescriptor Describe(string action, string description, string[] fields, JsonNode data)
    {
        var parameters = new JsonObject();
        var example = new JsonObject();
        foreach (string field in fields)
        {
            parameters[field] = field switch
            {
                "user_id" or "group_id" => new JsonObject
                {
                    ["type"] = "integer|string", ["required"] = action != "send_msg", ["minimum"] = 1,
                    ["description"] = field == "user_id" ? "QQ 号；十进制正 int64。" : "群号；十进制正 int64。"
                },
                "no_cache" => new JsonObject { ["type"] = "boolean", ["required"] = false, ["default"] = false, ["description"] = "刷新缓存。" },
                "auto_escape" => new JsonObject { ["type"] = "boolean", ["required"] = false, ["default"] = false, ["description"] = "仅字符串可设为 true；整段按原样纯文本发送。" },
                "message_type" => new JsonObject { ["type"] = "string", ["required"] = false, ["enum"] = new JsonArray("private", "group"), ["description"] = "省略时必须且仅提供一个目标 ID。" },
                _ => new JsonObject
                {
                    ["type"] = "string|object|array", ["required"] = true, ["description"] = "CQ 字符串、单段或消息段数组；最多100段，文本合计32KiB UTF-8；任何未知字段/段将整条拒绝。",
                    ["messageSegments"] = new JsonArray(
                        Segment("text", "text", "字符串，1..65536 字符"), Segment("at", "qq", "正 int64 或 all"),
                        Segment("face", "id", "0..65535"), Segment("image", "file", "base64://，PNG/JPEG/GIF/WEBP，解码后≤512KiB；禁止URL/路径"),
                        Segment("reply", "id", "int32，必须在所选实例本次运行消息索引中存在"))
                }
            };
            if (field.EndsWith("_id"))
            {
                // Deliberately invalid placeholders prevent executing examples against real recipients.
                if (action != "send_msg" || field == "user_id") example[field] = field == "user_id" ? "<填写QQ号>" : "<填写群号>";
            }
            if (field == "message") example[field] = new JsonArray(new JsonObject { ["type"] = "text", ["data"] = new JsonObject { ["text"] = "请编辑后显式发送" } });
        }
        return new(action, description, parameters, example,
            new JsonObject { ["status"] = "ok", ["retcode"] = 0, ["data"] = data.DeepClone(), ["echo"] = null });
    }
    private static JsonObject Segment(string type, string field, string description) => new()
        { ["type"] = type, ["data"] = new JsonObject { [field] = description } };
}
