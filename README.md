# CamBridge

CamBridge 是一款基于 Rust 编写的 Windows 11 原生虚拟摄像头桌面软件，通过 USB 将 Android 手机摄像头直接转换为系统级 DirectShow 虚拟摄像头（复用已注册的 **OBS Virtual Camera** 共享内存队列），适用于腾讯会议、Chrome / Edge / Brave 浏览器、视频通话、桌面拍摄与后续机器人视觉采集。

## 核心特性

- **无需运行 OBS Studio 主程序**：原生 Rust 直接写入 OBS Studio 33.x 的 `OBSVirtualCamVideo` 共享内存队列，不覆盖任何现有 OBS 配置。
- **无 scrcpy 桌面窗口**：Rust 直接通过 ADB 驱动 `scrcpy-server`（v5.2 协议），不依赖窗口采集或屏幕截图。
- **最小化 / 隐藏托盘不中断推流**：输出分辨率与窗口尺寸/可见性完全解耦；隐藏或最小化窗口时自动关闭预览与 GPU 纹理上传，后台仍稳定输出 1080P@30FPS NV12。
- **低延迟与有界队列**：端到端 NV12 管线 + 零拷贝恒等路径（实测 Release 帧发布延迟 ~0.11~0.16 ms），有界丢弃旧帧队列防止延迟积压与内存增长。
- **中文 Fluent 风格桌面界面 & 系统托盘**：自动加载系统微软雅黑字体、支持 Windows DPI 缩放、镜像 / 90°旋转 / 缩放实时生效、一键诊断、单实例运行与 USB 断开自动重连。
- **免费、开源、本地、零水印**：无账号、无广告、正常使用无需互联网，手机端无需永久安装 App（退出自动清理临时 `scrcpy-server` JAR）。

## 运行前置条件

1. Windows 11 x64（已开启手机 USB 调试）
2. 本机已安装并可被自动发现（PATH 或 Scoop 默认目录）：
   - `adb.exe`
   - `scrcpy` 5.2（含 `scrcpy-server`）
   - `ffmpeg.exe`
   - 已注册 **OBS Virtual Camera**（OBS Studio 33.x 安装或运行过 `virtualcam-install.bat`，日常使用**无需打开** OBS Studio）

## 快速使用

### 图形界面（推荐）
直接双击运行 `cambridge.exe`：
- 首次启动会自动连接已就绪的 Android 手机、选择默认后置主摄（`camera_id = 0`）并开始输出 `1920x1080 @ 30fps` 到 **OBS Virtual Camera**。
- 在腾讯会议或浏览器中选择 **OBS Virtual Camera** 即可使用。
- 点击右上角关闭按钮默认隐藏至系统托盘并在后台持续推流；右键托盘图标可打开主窗口、启停摄像头、重连、进入设置或完全退出。

### 命令行控制（支持单实例 IPC）

```powershell
# 启动桌面界面并自动推流（若已在运行则通知现有实例开始推流）
cambridge.exe --start

# 通知运行中的实例停止推流
cambridge.exe --stop

# 后台托盘静默启动
cambridge.exe --tray

# 查询运行中实例状态与实时 FPS/延迟统计（JSON）
cambridge.exe --status

# 优雅退出运行中的实例并释放所有资源
cambridge.exe --quit

# 列出已连接 Android 设备 / 枚举摄像头与分辨率
cambridge.exe --list-devices
cambridge.exe --list-cameras

# 运行完整环境与设备诊断
cambridge.exe --diagnose

# 无界面直出模式（适合脚本与自动化测试，0 表示运行至 Ctrl+C）
cambridge.exe --headless-run 30
```

## 默认配置

配置文件自动保存于 `%APPDATA%\CamBridge\config.toml`：

```toml
camera_id = "0"
width = 1920
height = 1080
fps = 30
bitrate = 16000000
codec = "h264"
audio = false
preview = false
auto_reconnect = true
auto_start_on_launch = true
minimize_to_tray = true
launch_on_startup = false
```

## 从源码构建与打包

```powershell
# 开发检查与测试
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test

# 一键构建 Release 并生成 dist/cambridge-0.1.0-win64.zip 及 SHA256
.\scripts\build-release.ps1
```

Scoop 清单示例见 [scripts/cambridge.json](scripts/cambridge.json)。

## 已知限制与后续路线（P2）

- 当前默认通过外部 `ffmpeg.exe` 管道进行低延迟 H.264 → NV12 解码；后续可基于 `VideoDecoder` trait 新增纯 Rust Windows Media Foundation 硬件解码后端。
- 后续规划（P2）：硬件加速解码、无线 ADB、4K / 高帧率（120/240fps）模式、手动曝光/对焦/变焦控制、OpenCV 采集接口、手机麦克风与局域网视频输出。
- 配置文件目前仅支持单用户交互会话内单实例；跨多 Windows 终端会话并发控制将在后续版本完善。

## 文档与许可证

- 架构与二进制协议说明：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 技术决策记录：[docs/DECISIONS.md](docs/DECISIONS.md)
- 开发指南：[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)
- 测试与实机验收报告：[docs/TESTING.md](docs/TESTING.md)
- 项目进度：[docs/STATUS.md](docs/STATUS.md)
- 许可证：[LICENSE](LICENSE)（MIT）及第三方组件/字体声明：[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
