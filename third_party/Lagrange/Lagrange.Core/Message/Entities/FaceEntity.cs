using Lagrange.Core.Internal.Packets.Message;
using Lagrange.Core.Utility;

namespace Lagrange.Core.Message.Entities;

public class FaceEntity : IMessageEntity
{
    public int FaceId { get; init; }

    public bool IsLarge { get; internal init; }

    Elem[] IMessageEntity.Build()
    {
        if (FaceId is < 0 or > 65535 || IsLarge) throw new NotSupportedException("FACE_VARIANT_UNSUPPORTED");
        return FaceId < 260 ? [new Elem { Face = new Face { Index = (uint)FaceId } }]
            : [new Elem { CommonElem = new CommonElem { ServiceType = 33, PbElem = ProtoHelper.Serialize(new QSmallFaceExtra { FaceId = (uint)FaceId }) } }];
    }

    IMessageEntity? IMessageEntity.Parse(List<Elem> elements, Elem target)
    {
        if (target.Face is { } face) return new FaceEntity { FaceId = (int)face.Index };

        return target.CommonElem switch
        {
            { ServiceType: 33 } small => new FaceEntity { FaceId = (int)ProtoHelper.Deserialize<QSmallFaceExtra>(small.PbElem.Span).FaceId },
            { ServiceType: 37 } large => new FaceEntity { FaceId = (int)ProtoHelper.Deserialize<QBigFaceExtra>(large.PbElem.Span).FaceId, IsLarge = true },
            _ => null
        };
    }

    string IMessageEntity.ToPreviewString() => "[表情]";
}
