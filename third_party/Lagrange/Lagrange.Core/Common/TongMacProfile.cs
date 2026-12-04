namespace Lagrange.Core.Common;

public static class TongMacProfile
{
    // Build version is NOT WtLogin's app-client version. See docs/tong-mac-profile.md.
    public static BotAppInfo AppInfo => new()
    {
        // Native NTLoginAppInfo.version receives os.release(), not os.type().
        Os = "Mac", Kernel = "22.6.0", VendorOs = "mac",
        Qua = Tong.Sign.MacOS.TongMacSdkClient.Qua, CurrentVersion = "7.0.3-54395",
        PtVersion = "2.0.0", SsoVersion = 5, PackageName = "com.tencent.qq",
        ApkSignatureMd5 = "com.tencent.qq"u8.ToArray(), AppId = 1600001602,
        SubAppId = 537403747, AppClientVersion = 13172,
        QrCodeMiscBitMap = 32764, QrCodeTlvVersion = 0,
        SdkInfo = new WtLoginSdkInfo
        {
            SdkBuildTime = 0, SdkVersion = "nt.wtlogin.0.0.1",
            MiscBitMap = 12058620, SubSigMap = 0, MainSigMap = (Sig)169742560
        }
    };

    public static void Validate(Protocols protocol, BotAppInfo p)
    {
        var e = AppInfo;
        if (protocol != Protocols.MacOs || p.Os != e.Os || p.Kernel != e.Kernel || p.VendorOs != e.VendorOs
            || p.Qua != e.Qua || p.CurrentVersion != e.CurrentVersion || p.PtVersion != e.PtVersion
            || p.SsoVersion != e.SsoVersion || p.PackageName != e.PackageName || p.AppId != e.AppId
            || p.SubAppId != e.SubAppId || p.AppClientVersion != e.AppClientVersion || p.QrCodeMiscBitMap != e.QrCodeMiscBitMap || p.QrCodeTlvVersion != 0
            || p.ApkSignatureMd5 is null || !p.ApkSignatureMd5.AsSpan().SequenceEqual(e.ApkSignatureMd5)
            || p.SdkInfo is null || p.SdkInfo.SdkBuildTime != 0 || p.SdkInfo.SdkVersion != e.SdkInfo.SdkVersion
            || p.SdkInfo.MiscBitMap != e.SdkInfo.MiscBitMap || p.SdkInfo.SubSigMap != 0 || p.SdkInfo.MainSigMap != e.SdkInfo.MainSigMap)
            throw new NotSupportedException("TONG_MAC_PROFILE_MISMATCH");
    }
}
