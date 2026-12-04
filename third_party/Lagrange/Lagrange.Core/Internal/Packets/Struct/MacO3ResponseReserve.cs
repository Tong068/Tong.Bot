using Lagrange.Proto;

namespace Lagrange.Core.Internal.Packets.Struct;

// Response-only native reserve tag22. Request TrpcRsp has a different owner.
[ProtoPackable]
internal partial class MacO3ResponseReserve
{
    [ProtoMember(22)] public MacO3ResponseStatus? Status { get; set; }
}
[ProtoPackable]
internal partial class MacO3ResponseStatus
{
    [ProtoMember(1)] public int Code1 { get; set; }
    [ProtoMember(2)] public int Code2 { get; set; }
    [ProtoMember(3)] public byte[]? Message { get; set; }
}
