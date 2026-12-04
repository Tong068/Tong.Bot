using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Services;

namespace Lagrange.Core.Internal.Services.Login;

[EventSubscribe<UnusualPasswordLoginEventReq>(Protocols.MacOs)]
[Service("trpc.login.ecdh.EcdhService.SsoNTLoginPasswordLoginUnusualDevice", RequestType.D2Auth, EncryptType.EncryptEmpty)]
internal class UnusualPasswordLoginService : BaseService<UnusualPasswordLoginEventReq, UnusualPasswordLoginEventResp>
{
    protected override ValueTask<ReadOnlyMemory<byte>> Build(UnusualPasswordLoginEventReq input, BotContext context)
    {
        if (context.Config.SignProvider is not TongMacSignProvider || input.Proof.Length == 0
            || context.Keystore.State.MacPasswordA1.Length == 0)
            throw new InvalidOperationException("TONG_MAC_PASSWORD_UNUSUAL_PROOF_REQUIRED");
        return new(NTLoginCommon.Encode(context, new NTLoginPasswordLoginUnusualDeviceReqBody
        {
            A1 = context.Keystore.State.MacPasswordA1,
            UnusualDeviceCheckSucceedSig = input.Proof
        }));
    }

    protected override ValueTask<UnusualPasswordLoginEventResp> Parse(ReadOnlyMemory<byte> input, BotContext context)
    {
        var state = NTLoginCommon.Decode<NTLoginPasswordLoginUnusualDeviceRspBody>(context, input, out var info, out var response);
        if (state == NTLoginRetCode.LOGIN_SUCCESS)
        {
            NTLoginCommon.SaveMacAccount(context, response.Account);
            NTLoginCommon.SaveTicket(context, response.Tickets);
        }
        return new(new UnusualPasswordLoginEventResp(state, info is null ? null : (info.StrTipsTitle, info.StrTipsContent)));
    }
}
