# CamBridge

CamBridge 是一款基于 Rust 编写的 Windows 原生虚拟摄像头桌面软件，可通过 USB 将 Android 手机摄像头转换为电脑端应用程序（腾讯会议、Chrome、Edge、Brave、OBS 等）可直接调用的虚拟摄像头。

## 核心特性

- **无需打开 OBS Studio 主程序**：直接写入已注册的 OBS Virtual Camera 共享内存队列（兼容 OBS Studio 33.x）。
- **无 scrcpy 桌面窗口**：Rust 直接驱动 `scrcpy-server`（兼容 v5.2）并解码视频流，完全不依赖窗口采集或屏幕截图。
- **最小化 / 后台稳定运行**：关闭主窗口默认隐藏到系统托盘，画面输出与窗口可见性彻底解耦。
- **开源、本地、零水印**：无账号、无广告、正常使用无需互联网，手机端无需永久安装 App。
- **1080P 30FPS 低延迟**：端到端 NV12 管线配合有界帧队列，避免画面积压与冗余像素格式转换。
- **中文 Fluent 风格界面 & 命令行控制**：支持单实例控制、托盘快捷操作、可选实时预览、镜像/旋转/缩放与诊断工具。

## 文档索引

- 架构与二进制协议说明：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 技术决策记录：[docs/DECISIONS.md](docs/DECISIONS.md)
- 开发指南：[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)
- 测试与验收矩阵：[docs/TESTING.md](docs/TESTING.md)
- 项目进度：[docs/STATUS.md](docs/STATUS.md)
- 第三方许可说明：[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)

## 许可证

CamBridge 源码采用 MIT 许可证发布，详见第三方组件说明 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
