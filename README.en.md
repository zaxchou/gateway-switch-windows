<p align="right"><a href="./README.md">简体中文</a> · <strong>English</strong></p>

<p align="center">
  <img src="./assets/readme/gateway.svg" width="100%" alt="Gateway Switch for Windows · IPv4 switching and automatic failover">
</p>

**Gateway Switch** lets you switch between your main router, an alternate IPv4 gateway and DHCP from the Windows tray. If a gateway hosted on a NAS goes offline, the app can move both the default route and DNS back to the main router. Enable automatic failback to switch back once the alternate gateway passes three consecutive internet checks.

**[Download v4.2.5 for Windows x64](https://github.com/zaxchou/gateway-switch-windows/releases/download/v4.2.5/GatewaySwitch-4.2.5-windows-x64.zip)** · [Pre-release notes](https://github.com/zaxchou/gateway-switch-windows/releases/tag/v4.2.5) · [Build from source](./docs/build.md)

<p align="center">
  <img src="./screenshots/english.png" width="730" alt="Switch page with the alternate gateway active and DNS fixed to the main router">
</p>

Screenshots use documentation addresses. The app ships without a LAN address or gateway preset.

In v4.2.1 and later, select **Preferences → Theme → Light** or **Dark**. The address editor, confirmations and alerts follow your saved choice. Windows controls the appearance of UAC prompts.

On the Failover page, the first switch shows the main router used during an outage. The second shows the alternate gateway used after recovery. **DNS after return** shows which DNS server the saved policy will use.

## Get started

Use Windows 10 or 11 x64 with two IPv4 gateways on the same subnet. Extract the portable ZIP and run `gateway-switch.exe`. Click the tray icon or launch the app again to open the main window. This pre-release is unsigned. Record the original settings and make your first change on a computer you can access locally.

1. **Select the adapter** on Switch. Check its address, prefix and default gateway on Network.
2. **Open Addresses.** Enter a static IPv4 address reserved for this PC, its prefix length and both gateway addresses. All three hosts must be distinct and on the same subnet. Saving pins the adapter and stores the profile without applying it.
3. **Choose a gateway** and review the adapter, IP and DNS before approving the change. The app reads back the Windows settings. Right-click the tray icon for subsequent switches.

| Choice | IPv4 address | DNS |
| --- | --- | --- |
| Alternate gateway | Saved static address | Main router by default, or the alternate with DNS follows gateway |
| Main router | Same static address | Main router |
| Automatic | DHCP | Automatic |

Reserve the address on your router or choose an unused address outside the DHCP pool. A mask of `255.255.255.0` corresponds to prefix `24`. The app checks for conflicts with other local adapters only. Switching replaces previous settings. Restoring DHCP requires a DHCP server and cannot recover earlier manual settings.

## Gateway and internet ping

Every page shows gateway and internet ping. Press **F5** or click **Refresh** to update both. Diagnostics shows average and peak latency and missed replies for each target over the last 16 checks. Only replies count toward latency. Changing the adapter or gateway resets the history. Blocked ICMP can also cause missing replies.

The visible window refreshes every six seconds by default. Disable auto refresh in Diagnostics if needed. The tray tooltip shows the last sample and its time. As of v4.1.3, minimizing the window or hiding it in the tray stops the UI timer. Failover and recovery checks keep their own schedule. The activity log retains the last 12 entries in memory.

## Automatic failover

Enable Failover for the selected adapter and keep the app in the tray. The default interval is **30 seconds**. Choose 10, 15, 30, 60, 120, 180 or 300 seconds.

Monitoring runs only when the protected adapter has exactly the saved static address, prefix and alternate gateway. The first failure triggers two quick retries. After three failed samples and a successful local check of the main router, the app keeps the static address and changes both gateway and DNS to the main router. Timeouts, retries and Windows changes take additional time. Switch back manually when ready, or enable **Return to alternate** before an outage (off by default).

After a verified automatic failover, the app checks internet access through the alternate at the selected interval. Three consecutive successes trigger a return using this adapter’s saved DNS policy. At the default interval, the third success is usually about a minute after the first. Manually switching that adapter or disabling failback cancels the pending return. Restarting the app rechecks the saved adapter and profile and restarts the count.

Each recovery probe briefly adds a system-wide host route to one probe IP. Other traffic to that IP can also use the alternate until cleanup. The route is removed immediately after the probe and has a five-second lifetime. Existing connections may drop when gateways change. If the return fails verification, the app attempts to restore the main router and pauses further return attempts for five minutes.

A responsive router does not guarantee internet access. An upstream outage, VPN or blocked probes can trigger failover. Quitting or sleeping suspends monitoring.

## Start minimized to tray

In v4.2.4 and later, **Preferences → Start minimized to tray** defaults to on. Turn it off to show the main window on the next launch. Upgrades keep the saved **Start in tray** choice. This setting leaves sign-in and failover preferences unchanged.

## Start at sign-in

Startup is off by default. After saving the adapter profile, v4.2.3 lets you enable unattended monitoring from either page.

- In **Failover**, turn on **Fail over to main router** and choose **Enable both**. **Failover only** keeps your existing sign-in preference.
- In **Preferences → Start at sign-in**, choose **Administrator · failover**. If monitoring is off, confirm both in one dialog. If it is already on, just confirm administrator startup.
- **Standard** launches the current executable at sign-in. Monitoring still requires approval.

The app verifies the scheduled task before displaying **Administrator**. This task launches the protected copy in Program Files as administrator at sign-in. No password is stored. Manual launches can still prompt for approval. Turning off sign-in leaves monitoring active while the app is open. Turning off failover also removes its administrator task, leaving standard startup alone. Upgrading does not create a task.

For a manual upgrade, exit the old instance, run the new version and reselect Administrator to refresh the copy. Choose Off before removing the app to delete the task.

## About & updates

Press **F12** or select [About & updates](./screenshots/about-en.png) to see your version and open the GitHub repo. To support the project, choose **Star on GitHub** and click **Star** on the repository page.

If you use v4.1.3 or earlier, upgrade manually once. Choose **Check now** under **About & updates** (**Updates** on earlier versions). If a newer release is available, choose **Install & restart** and confirm. Only Gateway Switch restarts.

- **Check daily** is off by default. Enable it to check about 75 seconds after launch and every 24 hours thereafter. A tray notification announces new releases.
- **Install automatically** is off by default. Enabling it also enables daily checks. Gateway changes, active probes and pending failback defer installation. Turning daily checks off also disables automatic installation.
- **Include previews** is on by default for both manual and automatic checks. Turn it off for stable releases only.

Update requests go to GitHub over HTTPS and contain no adapter settings. The app checks the ZIP against the SHA-256 reported by GitHub and verifies the executable architecture and version. Builds are unsigned and retain current privileges. Enable automatic installation only if you trust this repository.

Only the running copy is replaced. When the app runs from Program Files, your portable copy stays unchanged. The old executable stays beside the new one as a versioned `.bak` file. If startup fails before the new process acknowledges the handoff, the app attempts to restore the backup. To restore manually, exit, move the new executable aside and rename the backup to the original filename.

## Privacy and license

Profiles stay in `%LOCALAPPDATA%\GatewaySwitch\settings.json`. Diagnostics ping your gateway and `223.5.5.5`. Failover may query `119.29.29.29` or your routers for the A record of `example.com`. Remove network details from screenshots and never attach your settings file to an issue.

[MIT](./LICENSE) · Native Rust and Win32. Portions of the window renderer and tests are adapted from Fermata. See [Fermata license](./LICENSE-Fermata) and [third-party notices](./THIRD-PARTY.txt).
