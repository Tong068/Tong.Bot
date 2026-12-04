using Lagrange.Core.Common.Entity;
using Lagrange.Core.Message;
using Tong.Bot.Domain;

namespace Tong.Bot.Runtime;

internal sealed class MessageIndex
{
    private readonly object _gate = new();
    private readonly Dictionary<int, BotMessage> _messages = new();
    private readonly Dictionary<string, int> _ids = new(StringComparer.Ordinal);
    private readonly Queue<(int Id, string Key)> _order = new();
    private readonly HashSet<int> _logged = new();
    private int _next;
    internal static (bool Group, long Peer) Chat(BotMessage message) => message.Contact is BotGroupMember member
        ? (true, member.Group.Uin) : message.Receiver is BotGroup group ? (true, group.Uin)
        : (false, message.Contact.Uin);
    internal int Add(BotMessage message, long self)
    {
        var (group, peer) = Chat(message);
        if (!group && peer == self) peer = message.Receiver.Uin;
        var key = $"{group}:{peer}:{message.Contact.Uin}:{message.Sequence}";
        lock (_gate)
        {
            if (_ids.TryGetValue(key, out var found)) { _messages[found] = message; return found; }
            if (_next == int.MaxValue) throw new ClientFault("message_index_exhausted", 503);
            var id = ++_next; _ids.Add(key, id); _messages.Add(id, message); _order.Enqueue((id, key));
            while (_order.Count > 2048) { var old = _order.Dequeue(); _messages.Remove(old.Id); _ids.Remove(old.Key); _logged.Remove(old.Id); }
            return id;
        }
    }
    internal BotMessage Get(int id) { lock (_gate) return _messages.GetValueOrDefault(id) ?? throw new ClientFault("message_not_cached", 404); }
    internal bool MarkLogged(int id) { lock (_gate) return _logged.Add(id); }
    internal int? Find(bool group, long peer, ulong sequence)
    {
        lock (_gate) return _messages.Where(x => x.Value.Sequence == sequence &&
            (group ? x.Value.Contact is BotGroupMember m && m.Group.Uin == peer : x.Value.Contact.Uin == peer || x.Value.Receiver.Uin == peer))
            .Select(x => (int?)x.Key).FirstOrDefault();
    }
}
