using Tong.Bot.Tests;

try
{
    if (args is ["--onebot-connections"])
    {
        await OneBotConnectionAdminChecks.RunAsync();
        await OneBotConnectionChecks.RunAsync();
        return 0;
    }
    await AuthChecks.RunAsync();
    await StorageChecks.RunAsync();
    await MigrationIntegrationChecks.RunAsync();
    await OneBotChecks.RunAsync();
    await OneBotConnectionAdminChecks.RunAsync();
    await OneBotConnectionChecks.RunAsync();
    Console.WriteLine("PASS all Tong.Bot offline/in-process checks. This is not a real QQ acceptance test.");
    return 0;
}
catch (Exception e)
{
    Console.Error.WriteLine(e);
    return 1;
}
