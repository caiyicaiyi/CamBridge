# GitHub 发布与 Release 操作指南

所有代码、文档、许可证、CI/Release 自动化工作流和发布文案均已为你准备好。你只需要按下面 **4 步** 复制命令执行即可发布给朋友和同学使用。

---

## 第一步：在 GitHub 上新建一个空仓库

1. 打开 https://github.com/new
2. **Repository name** 填 `CamBridge`
3. **Description** 建议填：
   `Ultra-lightweight native Windows Rust virtual camera & mic bridge for Android (Win32 UI + Windows Media Foundation + OBS Virtual Camera)`
4. 选择 **Public**（公开开源，朋友和同学都能直接下载 Release）
5. **不要**勾选 `Add a README` / `.gitignore` / `license`（本地仓库已经全部包含）
6. 点击 **Create repository**，记下你的仓库地址（例如 `https://github.com/<你的用户名>/CamBridge.git`）。

---

## 第二步：推送代码到 GitHub（复制执行）

在仓库根目录 `D:\Projects\Orca\CamBridge\CamBridge` 打开 PowerShell，把 `<你的用户名>` 替换成你自己的 GitHub 用户名：

```powershell
# 1. 确认当前工作区干净
git status

# 2. 绑定你的 GitHub 远程仓库（若已绑定过可先 git remote remove origin）
git remote add origin https://github.com/<你的用户名>/CamBridge.git

# 3. 将当前已验收分支推送为 GitHub 的 main 分支
git push -u origin caiyi/CamBridge:main
```

推送完成后，GitHub Actions（`.github/workflows/ci.yml`）会自动在 `windows-latest` 上跑一遍 `fmt + clippy + test + release build`，几分钟后仓库首页就会亮起绿色通过徽章。

---

## 第三步：创建 Tag 自动触发 GitHub Release（最省事！）

只需要推送一个 `v0.3.0` 标签，`.github/workflows/release.yml` 会自动编译 Windows x64 Release、打包 `cambridge-0.3.0-win64.zip`、生成 `SHA256SUMS.txt` 并创建 GitHub Release：

```powershell
git tag -a v0.3.0 -m "CamBridge v0.3.0"
git push origin v0.3.0
```

等待 2~3 分钟后，打开 `https://github.com/<你的用户名>/CamBridge/releases`：
1. 点击刚自动生成的 `v0.3.0` Release 右上角的 **Edit（编辑）**。
2. 把本地 [docs/RELEASE_NOTES_v0.3.0.md](RELEASE_NOTES_v0.3.0.md) 里的内容完整复制粘贴到 Release 描述框中。
3. 点击 **Update release** 保存即可！

---

## 备选方案：手动上传本机已打好的安装包

如果你不想等 GitHub Actions，也可以在 GitHub 网页点 **Releases → Draft a new release**：
1. Tag 选或输入 `v0.3.0`，Title 填 `CamBridge v0.3.0 — Windows 原生手机虚拟摄像头与麦克风`。
2. 正文直接粘贴 [docs/RELEASE_NOTES_v0.3.0.md](RELEASE_NOTES_v0.3.0.md)。
3. 把本地 `dist\cambridge-0.3.0-win64.zip` 拖进附件区，点击 **Publish release** 即可把链接发给朋友/同学！

---

## 给朋友/同学发链接时建议补充的两句话

- 把你的 Release 页面链接发给他们：`https://github.com/<你的用户名>/CamBridge/releases/latest`
- 顺便提醒：若电脑尚未装 `adb` / `scrcpy` / `OBS Virtual Camera`，按 Release 页面里的 3 步说明装一次（或用 Scoop 一行 `scoop install adb scrcpy`）即可永久双击直连！
