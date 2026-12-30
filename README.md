<p align="right"><strong>简体中文</strong> · <a href="./README.en.md">English</a></p>

<p align="center">
  <img src="./assets/readme/gateway.svg" width="100%" alt="Gateway Switch · Windows IPv4 网关切换与自动回退">
</p>

**Gateway Switch** 让你从 Windows 托盘切换主路由、旁路网关和 DHCP。若运行在 NAS 上的旁路网关掉线，程序可以自动切回主路由，同时恢复 DNS。

**[下载 Windows x64 便携版](https://github.com/zaxchou/gateway-switch-windows/releases/download/v4.0.0/GatewaySwitch-4.0.0-windows-x64.zip)**　·　[预发布说明](https://github.com/zaxchou/gateway-switch-windows/releases/tag/v4.0.0)　·　[从源码构建](./docs/build.md)

<p align="center">
  <img src="./screenshots/switch.png" width="730" alt="切换网关页，当前使用旁路网关，DNS 固定为主路由，可切回主路由或恢复 DHCP">
</p>

截图使用文档专用地址。程序没有预设局域网 IP。查看 [浅色界面](./screenshots/light.png) · [网络状态](./screenshots/network.png) · [自动回退](./screenshots/failover.png) · [偏好设置](./screenshots/prefs.png) · [诊断](./screenshots/diagnostics.png)

## 第一次使用

适用于 Windows 10 / 11 x64，同一局域网内有两个 IPv4 网关。解压后运行 `gateway-switch.exe`。当前预发布版未签名，首次切换请在能直接操作的电脑上进行，并记下原配置。

1. **选择网卡。** 在「切换网关」中选择以太网或 WLAN。可先在「网络状态」核对当前 IPv4、前缀和默认网关。
2. **打开「地址设置」。** 填写为这台电脑预留的静态 IPv4、前缀长度、主路由和旁路网关。三个地址要在同一网段且互不相同。保存只会记录这张网卡的方案。
3. **确认切换。** 选择目标，核对网卡、地址和 DNS，再批准管理员授权。程序会回读 Windows 配置。以后可直接右击托盘图标切换。

| 选择 | 本机 IPv4 | 默认网关 | DNS |
| --- | --- | --- | --- |
| 旁路网关 | 保存的静态地址 | 旁路网关 | 默认使用主路由，开启「DNS 跟随网关」后使用旁路网关 |
| 主路由 | 同一静态地址 | 主路由 | 主路由 |
| 自动获取 | DHCP | DHCP | 自动获取 |

**避免地址冲突。** 请在路由器上预留地址，或选用 DHCP 地址池以外的空闲主机地址。前缀长度对应子网掩码，例如 `255.255.255.0` 对应 `24`。程序只能检查其他本机网卡是否占用了这个地址。静态切换会替换原有配置，恢复 DHCP 需要网络有 DHCP 服务，无法恢复早先的手动设置。

## 旁路网关掉线时

在「自动回退」里开启保护并让程序留在托盘。默认每 **30 秒**检查一次，可选 10、15、30、60、120、180 或 300 秒。

- **限定网卡。** 只保护开启时选定的网卡，且仅在其单一静态地址、前缀和旁路网关与保存的方案一致时探测。切到主路由或 DHCP 后进入待命。
- **先复测。** 首次异常后再快速检查两次。连续三次失败且主路由通过检查时，保留静态地址，将网关和 DNS 都改为主路由。检查间隔不含超时、复测和应用配置所需的时间。
- **手动切回。** 结果显示在托盘通知和「诊断 → 操作日志」。旁路恢复后由你决定何时切回。退出程序或电脑休眠期间不监测。

主路由在局域网可达，并不保证外网可用。运营商故障、VPN 或防火墙拦截探测也可能触发回退。

## 登录时自动运行

「偏好设置 → 登录时自动启动」默认关闭。普通启动沿用当前程序路径，开启自动回退后仍需授权。若当前 Windows 账户具备管理员权限，可先开启自动回退，再选择「管理员启动 · 自动回退」并确认。建议同时开启「启动时隐藏窗口」。

管理员启动会把程序复制到 Program Files，在当前用户登录时通过任务计划程序以管理员权限启动整个应用，无需保存密码。手动重开仍可能弹出 UAC。升级时请退出旧实例，运行新版并重新选择管理员启动。卸载前请选择「关闭」移除任务，退出后再删除副本。详见 [启动与故障排查](./docs/operations.md)。

## 网络与隐私

网卡方案保存在本机的 `%LOCALAPPDATA%\GatewaySwitch\settings.json`。诊断使用 ICMP 探测网关和 `223.5.5.5`。自动回退可能向 `119.29.29.29` 或局域网网关查询 `example.com` 的 A 记录。[查看探测条件](./docs/operations.md)

反馈问题时请隐藏 IP、DNS、网卡名称和标识，避免上传配置文件或未经处理的截图。

## 许可

[MIT](./LICENSE) · 原生 Rust + Win32。部分窗口绘制和测试代码源自 Fermata，见 [原始许可](./LICENSE-Fermata) 与 [第三方声明](./THIRD-PARTY.txt)。
