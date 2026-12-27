# CamBridge (v0.2.0)

CamBridge 是一款极致轻量的 Windows 11 原生 Rust 虚拟摄像头桌面软件：通过 **纯 Win32 原生界面 + Windows 系统内置 Media Foundation H.264 解码器 + 原生 OBS Virtual Camera 共享内存队列**，将 Android 手机摄像头（USB 或无线 ADB）直接转换为腾讯会议、Chrome / Edge / Brave、直播与视觉采集可用的系统级虚拟摄像头。

## v0.2.0 核心特性与实测指标

- **极致轻量（`2.70 MB` 单可执行文件）**：彻底移除 `eframe`/`egui`/OpenGL 与 FFmpeg 强依赖；实测**连打开主窗口 + 1080P@30FPS 实时解码推流**整机总私有内存仅 **`28.2 MB`**、CPU 仅占整机 **`0.65%`**，零 NVIDIA OpenGL 驱动常驻，零 `ffmpeg.exe` 子进程。
- **内置 Windows Media Foundation H.264 解码**：默认优先使用系统原生 `CMSH264DecoderMFT` 低延迟直出 NV12（保留 FFmpeg 管道作为可选回退）。
- **纯 Win32 原生中文界面与系统托盘**：支持 ComCtl32 v6 Windows 11 视觉样式、Per-Monitor DPI v2 缩放、系统微软雅黑 ClearType 字体、纯 GDI `640×360 @ 15fps` 可选实时预览；关闭主窗口瞬间隐藏到托盘且后台推流零中断。
- **无需打开 OBS Studio / 无 scrcpy 桌面窗口**：直接写入 OBS Studio 33.x `OBSVirtualCamVideo` 共享内存队列，不覆盖任何 OBS 配置文件。
- **P2 无线与镜头硬件控制**：
  - **无线 ADB**：支持 USB 一键开启 Wi-Fi ADB（`tcpip 5555` 自动获取手机局域网 IP 并连接）、手动输入 `IP:端口` 连接与断开。
  - **Camera2 硬件控制**：支持镜头变焦（`camera_zoom`，如超广角 `0.65x` ~ `10x`）、补光灯/手电筒开关（`camera_torch`）、高速帧率模式（`camera_high_speed`），以及实时生效的水平镜像、90° 旋转、等比例缩放。
- **100% 开源纯净**：64 个外部运行时 Rust Crate 全部为纯 `MIT / Apache-2.0 / Unlicense` 许可，零第三方内嵌字体，无水印、无广告、无账号。

## 运行前置条件

1. Windows 11 x64（手机开启 USB 调试）
2. 本机已安装（自动发现）：
   - `adb.exe`
   - `scrcpy-server`（5.2）
   - 已注册 **OBS Virtual Camera**（日常使用**无需运行** OBS Studio）
   - `ffmpeg.exe`（**可选**，仅在手动切换或回退 FFmpeg 解码器时使用）

## 命令行控制

```powershell
# 启动桌面界面并自动推流（单实例：若已在运行则通知现有实例）
cambridge.exe --start
cambridge.exe --stop
cambridge.exe --tray
cambridge.exe --status
cambridge.exe --quit

# 设备、摄像头与环境诊断
cambridge.exe --list-devices
cambridge.exe --list-cameras
cambridge.exe --diagnose

# 无线 ADB 快捷命令
cambridge.exe --wireless-enable
cambridge.exe --wireless-connect 192.168.1.50:5555

# 无界面直出与镜头参数（默认使用系统原生 Media Foundation 解码）
cambridge.exe --headless-run 30 --decoder mf --zoom 2.0 --torch
```

## 构建与打包

```powershell
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
.\scripts\build-release.ps1
```

Scoop 清单示例见 [scripts/cambridge.json](scripts/cambridge.json)。

## 文档与许可证

- 架构与二进制协议：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 技术决策记录：[docs/DECISIONS.md](docs/DECISIONS.md)
- 开发指南：[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)
- 测试与实测报告：[docs/TESTING.md](docs/TESTING.md)
- 项目进度：[docs/STATUS.md](docs/STATUS.md)
- 许可证：[LICENSE](LICENSE)（MIT）与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
