# CamBridge v0.3.0 — 用 Android 手机做极致轻量的 Windows 虚拟摄像头（& 手机麦克风）

> 免费 · 开源（MIT） · 零水印 · 零广告 · 无需打开 OBS Studio · 无需 scrcpy 窗口 · 最小化到托盘不断流

## ✨ 版本亮点

- **极致轻量原生体验**：纯 Rust + 原生 Win32 界面 + Windows 内置 Media Foundation H.264 解码，单文件仅 **~2.8 MB**，开着界面推流 **1080P@30FPS** 总内存仅 **~30 MB**，零 OpenGL/独显驱动唤醒、零外部 FFmpeg 强依赖。
- **彻底解决最小化黑屏 / 断流**：不依赖窗口采集和屏幕截图，关闭主窗口自动隐藏到系统托盘，腾讯会议 / 浏览器 / 直播软件画面持续稳定输出。
- **实时镜头控制（零重连）**：支持在推流过程中直接调节 **硬件变焦（+/-）**、开关 **手机补光灯**，以及实时 **曝光补偿 / 对比度** 微调、**水平镜像 / 90° 旋转 / 缩放模式**。
- **手机麦克风转发（v0.3.0 新增）**：支持采集手机麦克风 48kHz 立体声 PCM 并通过 Windows WASAPI 输出到指定音频设备（配合免费的 [VB-CABLE](https://vb-audio.com/Cable/) 即可在腾讯会议中直接选择手机麦克风！）。
- **USB & 无线 Wi-Fi ADB 双模**：插上 USB 即插即用，也支持一键开启 Wi-Fi 无线连接，摆脱数据线束缚。

---

## 📦 下载与 3 步快速上手

1. **下载下方 `cambridge-0.3.0-win64.zip` 并解压**（包含 `cambridge.exe`、`LICENSE`、`THIRD_PARTY_NOTICES.md`、`README.md`）。
2. **确认前置组件已就绪（只需准备一次）**：
   - **手机端**：在 Android「开发者选项」中开启 **USB 调试**（Android 12+ 支持摄像头直采），**手机无需安装任何 App**。
   - **电脑端**：
     - [ADB](https://developer.android.com/tools/releases/platform-tools) 与 [scrcpy 5.2](https://github.com/Genymobile/scrcpy/releases)（推荐使用 Scoop：`scoop install adb scrcpy`）。
     - **OBS Virtual Camera 驱动**：已安装 OBS Studio 33.x 即可（日常使用**不需要打开** OBS Studio！若用便携版只需运行一次其 `virtualcam-install.bat` 注册驱动）。
     - *（可选）* 如需把**手机麦克风**接入腾讯会议，安装免费的 [VB-CABLE Virtual Audio Device](https://vb-audio.com/Cable/)，在 CamBridge 音频输出选择 `CABLE Input`，腾讯会议麦克风选择 `CABLE Output` 即可。
3. **双击运行 `cambridge.exe`**：
   - 软件会自动识别手机、选中后置主摄并开始向 **OBS Virtual Camera** 输出 1080P@30FPS。
   - 打开 **腾讯会议 / Chrome / Edge / Brave**，摄像头选择 **OBS Virtual Camera** 即可看到清晰画面！
   - 点击右上角 `×` 隐藏到托盘，后台持续静音推流。

---

## 🔧 常见问题（FAQ）

- **问：提示「设备未授权」怎么办？**
  插上 USB 后解锁手机，在弹出的「允许 USB 调试」弹窗中勾选「一律允许」并点击确认即可。
- **问：提示「OBS 虚拟摄像头被占用」怎么办？**
  检查是否同时打开了 OBS Studio 并开启了虚拟摄像头，关闭 OBS 虚拟摄像头后 CamBridge 会自动重连。
- **问：支持手动调焦吗？**
  底层 `scrcpy-server 5.2` 使用 Android Camera2 连续自动对焦/自动测光（`TEMPLATE_RECORD`），CamBridge 提供零重连的实时**硬件变焦 / 补光灯**与**实时曝光/对比度微调**。
- **问：Windows Defender / 杀毒软件提示未签名程序？**
  因为这是个人开源项目未购买商业代码签名证书，可点击「仍要运行」或直接克隆源码自行 `cargo build --release` 编译验证。

---

## 🔐 校验信息（SHA256）

```text
e28901a736e03a793426c08011031d626db74c165121837e03d0881180ebe036  cambridge-0.3.0-win64.zip
```
（若使用 GitHub Actions Tag 自动发布，Actions 会自动构建并附带最新的 `SHA256SUMS.txt`。）
