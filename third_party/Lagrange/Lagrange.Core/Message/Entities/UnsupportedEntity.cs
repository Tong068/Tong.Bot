using Lagrange.Core.Internal.Packets.Message;

namespace Lagrange.Core.Message.Entities;

// Do not retain arbitrary raw QQ payloads in logs or persisted state.
public sealed class UnsupportedEntity : IMessageEntity
{
    public string Kind { get; init; } = "unknown";
    Elem[] IMessageEntity.Build() => throw new NotSupportedException("MESSAGE_ENTITY_UNSUPPORTED");
    IMessageEntity? IMessageEntity.Parse(List<Elem> elements, Elem target) => null;
    string IMessageEntity.ToPreviewString() => "[未支持消息段:" + Kind + "]";
}
