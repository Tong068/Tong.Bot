using System.Text.Json.Nodes;
using Lagrange.Core.Common;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Events;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Internal.Packets.System;
using Lagrange.Core.Utility;

namespace Lagrange.Core.Internal.Context;

internal static class TongLoginBridge
{
    // Reporting has its own completion contract. A valid SSO response carries
    // no automatic claim about O3 authentication or business acceptance.
    internal static Tong.Sign.MacOS.MacReportTransportResult MacReportResult(BotSsoPacket response)
    {
        int hostStatus = response.RetCode != 0 ? response.RetCode
            : response.TongMacTrpcCode1 is { } first && first != 0 ? first
            : response.TongMacTrpcCode2 ?? 0;
        return new(false, hostStatus, 0, response.RetCode, response.Data.ToArray());
    }
    internal static void Bind(BotContext context,ProtocolEvent input,BotSsoPacket packet)
    {
        if (context.Config.SignProvider is TongMacSignProvider)
        {
            packet.TongOperation = input switch
            {
                KeyExchangeEventReq => "mac_key_exchange",
                EasyLoginEventReq => "mac_easy_login",
                PasswordLoginEventReq => "mac_password",
                NewDeviceLoginEventReq => "mac_new_device",
                UnusualEasyLoginEventReq => "mac_easy_confirmation",
                UnusualPasswordLoginEventReq => "mac_password_confirmation",
                TransEmp31EventReq => "mac_qr_fetch",
                TransEmp12EventReq => "mac_qr_poll",
                LoginEventReq { Cmd: LoginEventReq.Command.Tgtgt } => "mac_qr_a1",
                _ => null
            };
            return;
        }
        if (context.Config.SignProvider is not TongSignProvider) return;
        packet.TongOperation=input switch {
            KeyExchangeEventReq => "key_exchange",
            EasyLoginEventReq => "easy_login",
            PasswordLoginEventReq r => r.Captcha==null ? "password" : "captcha_continue",
            NewDeviceLoginEventReq => "new_device",
            TransEmp31EventReq { UnusualSig:null } => "qr_fetch",
            TransEmp12EventReq => "qr_poll",
            LoginEventReq { Cmd:LoginEventReq.Command.Tgtgt } when context.Config.Protocol==Protocols.Linux => "a1",
            _ => null
        };
        // Unusual EasyLogin requires an additional decoded confirmation proof that stock
        // Lagrange does not forward. Android SMS/unknown login flows remain explicit failures.
    }
    internal static async Task CompleteAsync(BotContext context,BotSsoPacket request,ProtocolEvent response)
    {
        if (context.Config.SignProvider is not TongSignProvider provider || request.TongOperation==null) return;
        JsonObject result=response switch {
            KeyExchangeEventResp => new() { ["kind"]="key_exchange_ready" },
            TransEmp31EventResp => new() { ["kind"]="qr_available" },
            TransEmp12EventResp { State:TransEmp12EventResp.TransEmpState.Confirmed, Data:not null } qr => new() { ["kind"]="qr_confirmed",["uin"]=qr.Uin },
            TransEmp12EventResp { State:TransEmp12EventResp.TransEmpState.WaitingForScan or TransEmp12EventResp.TransEmpState.WaitingForConfirm } => new() { ["kind"]="qr_waiting" },
            TransEmp12EventResp { State:TransEmp12EventResp.TransEmpState.CodeExpired or TransEmp12EventResp.TransEmpState.Invalid } => new() { ["kind"]="qr_expired" },
            TransEmp12EventResp => new() { ["kind"]="rejected" },
            PasswordLoginEventResp nt => NtResult(context,nt.State),
            NewDeviceLoginEventResp nd => NtResult(context,nd.State),
            EasyLoginEventResp easy => easy.State == NTLoginRetCode.LOGIN_SUCCESS
                ? NtResult(context,easy.State) : new() { ["kind"]="rejected" },
            LoginEventResp { RetCode:0 } login => WtSuccess(context,login),
            LoginEventResp => new() { ["kind"]="rejected" },
            _ => throw new NotSupportedException("TONG_UNMAPPED_LOGIN_RESPONSE")
        };
        await provider.CompleteLoginAsync(request,result);
    }
    private static JsonObject WtSuccess(BotContext c,LoginEventResp r)
    {
        if (!r.Tlvs.TryGetValue(0x543,out var uid)) throw new NotSupportedException("TONG_NT_UID_REQUIRED");
        string actual=ProtoHelper.Deserialize<ThirdPartyLoginResponse>(uid).CommonInfo.RspNT.Uid;
        return new() { ["kind"]="succeeded",["uin"]=c.Keystore.Uin,["uid"]=actual };
    }
    private static JsonObject NtResult(BotContext c,NTLoginRetCode code) => code switch {
        NTLoginRetCode.LOGIN_SUCCESS => new() { ["kind"]="succeeded",["uin"]=c.Keystore.Uin,["uid"]=c.Keystore.Uid },
        NTLoginRetCode.LOGIN_ERROR_PROOF_WATER => new() { ["kind"]="challenge",["challenge"]=new JsonObject { ["kind"]="captcha" } },
        NTLoginRetCode.LOGIN_ERROR_NEW_DEVICE => new() { ["kind"]="challenge",["challenge"]=new JsonObject { ["kind"]="new_device" } },
        NTLoginRetCode.LOGIN_ERROR_UNUSUAL_DEVICE => throw new NotSupportedException("TONG_PASSWORD_DEVICE_QR_DECODER_REQUIRED: stock unusual EasyLogin is a different flow"),
        _ => new() { ["kind"]="rejected" }
    };
}
