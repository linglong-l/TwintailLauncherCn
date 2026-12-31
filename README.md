# TTL_Linglong-l

基于上游 [`TwintailTeam/TwintailLauncher`](https://github.com/TwintailTeam/TwintailLauncher) 的个人 fork，当前聚焦 **Linux** 下的中国大陆国服游戏启动，并加入可选的 GitHub 镜像前缀确认与回退机制。

国内用户可优先考虑[`an-anime-team/anime-games-launcher`](https://github.com/an-anime-team/anime-games-launcher) 该作者的仓库存在GenShin和Honkai: Star Rail

**以上仓库均实测可以运行，TwintailTeam的launcher实测可以使用XXMI Libs并正确替换模型**

当前实测，**gamescope** 可能会导致游戏启动崩溃

- 当前默认分支：`cn-linglongl`
- 软件名称：`TTL_Linglong-l`（fork 显示名，用于区分上游 `TwintailLauncher`）
- 版本：`2.5.5-cn.3`
- 当前已接入并实测的国服游戏：`原神（国服）`、`崩坏：星穹铁道（国服）`
- 开源协议：GPL-3.0（与上游一致）

> 本分支是个人维护的实验性 fork，不是上游官方发行版。未启用应用内自动更新与上游自动发版工作流；维护者推送 `ttl-v<version>` 标签后由本 fork 的 `.github/workflows/build-cn.yml` 在 GitHub Actions 云端构建并发布 Release。

## 目录

- [当前实际状态](#当前实际状态)
- [功能说明](#功能说明)
- [安装与使用](#安装与使用)
- [从源码构建](#从源码构建)
- [分支策略与上游同步](#分支策略与上游同步)
- [数据目录覆盖](#数据目录覆盖)
- [开发文档](#开发文档)
- [来源与协议](#来源与协议)
- [免责声明](#免责声明)

## 当前实际状态

### 已验证项

- Linux 下国服原神 7.3.0：启动、文件校验优先更新、Direct3D 11 初始化正常。
- Linux 下星铁国服 4.7.0：以 Proton 启动正常，`Player.log` 记录 Unity/Direct3D 11 与国服版本号。
- 自动门禁：`cargo test` 31 项通过；`pnpm test:frontend` 6 项通过；`pnpm run build` 通过。
- Linux 构建：已在 Ubuntu 22.04 LTS（glibc 2.35，与上游 `ubuntu-22.04` 构建基线一致）容器中重建 `deb`、`rpm`；包内所有 ELF 的最高 glibc 符号要求为 `GLIBC_2.34`，不高于 Ubuntu 22.04 LTS 的 glibc 2.35。Flatpak `.flatpak` 单文件 bundle 已重建并在 `org.gnome.Platform//50` 内通过启动冒烟，包内全部 ELF（含 indicator/dbusmenu 运行库）最高要求 `GLIBC_2.34`；AUR PKGBUILD 可在本地生成（尚未提交到 AUR）。
- 镜像流程：镜像前缀设置、下载前询问、镜像失败回退直连、取消下载、失败原因查看已实现；Runner 镜像下载与大文件下载已实测。
- 国服/国际服双清单加载与左下角区域切换已实现。

### 尚未充分验证 / 已知限制

- 国服清单 **已随本仓库与全部分发包内置**（`game-manifests-cn/`），由官方国服 HYP/下载器 API 的真实数据生成；仅当内置资源缺失时才会回退读取外部目录。部分游戏官方数据不提供的字段（例如 `telemetry_hosts`、旧版本完整清单）保持为空，不做伪造。
- XXMI、FPS 解锁在国服环境下的运行时兼容性尚未实测（代码路径已保留）。
- Windows 构建与运行未由本 fork 验证。
- Flatpak bundle 已完成构建、导入、动态库检查与 `org.gnome.Platform//50` 内启动冒烟（12 秒未崩溃）；脚本会补入 GNOME 运行时缺少的 `libayatana-appindicator3` / `libdbusmenu` 运行库。完整 GUI 交互与游戏启动回归仍待补做。
- 旧版本数据库迁移到新表结构尚未在真实旧库上完整验证。
- Runner 下载的“直连 / 关闭取消 / 超时回退直连”等分支仅做了部分人工验证。
- `deb` / `rpm` 的分发包名、二进制名、desktop 与安装路径已使用 `twintaillauncher-cn`，可与上游系统包并存；但 Tauri identifier、默认数据目录与日志文件名仍沿用上游值，同一用户同时运行仍会共享数据，需使用 `--data-dir` 或 Flatpak 隔离。
- 本 fork 通过 GitHub Actions 云端构建并在 GitHub Releases 发布 `ttl-v<version>` 标签对应的分发包（当前为 `ttl-v2.5.5-cn.3`，仅 amd64）；也可按下文自行本地构建。

## 功能说明

### 国服与本 fork 改动

- 内置国服清单支持 `hk4e_cn`（原神国服）、`hkrpg_cn`（星铁国服）、`nap_cn`（绝区零国服）、`hyg_cn`（星布谷地国服）与 `bh3_cn`（崩坏3国服）；无官方 build 数据的 `abc_cn` 不会生成清单。
- 国服下载默认音频语言为 `zh-cn`、区域为 `cn_official`，安装界面可按游戏选择音频语言；国服预下载（`preload`）为空对象。
- 国服启动适配：`YuanShen.exe -> gimi`、`StarRail.exe -> srmi` 等；国服引擎日志路径与 Discord RPC 图标适配。
- 清单同源约束：全球服安装只接受 `TwintailTeam/game-manifests` 清单，国服安装只接受 `local/game-manifests-cn` 清单；更新/修复/预下载等维护入口遇到来源不匹配会拒绝操作。
- 左下角可在 Global / China 之间按游戏家族切换，并显示对应区域与版本。
- 应用内更新检查已禁用；应用身份版本为 `2.5.5-cn.3`。

### GitHub 镜像设置

- 设置页可填写自己的 GitHub 镜像前缀；**本项目不提供、不运营任何镜像**。
- 前缀留空即禁用镜像，始终直连；设置页提供“禁用镜像”按钮。
- 仅会改写 `https://github.com/...` 形式的链接；非 GitHub 链接与带凭据/伪装的地址不会改写，也不会询问。
- 只有在已配置镜像且本次下载确实会走镜像时才会弹窗询问，按钮为 **取消 / 直连 / 镜像**；关闭对话框视为取消，对话框等待超时（300 秒）时走直连。
- 询问结果按**本次启动**记忆：同一进程内后续下载复用上次选择，不再重复弹窗；选择「取消」只中止当前这次操作，之后的下载自动改走直连。修改镜像前缀会立即作废已记忆的选择并重新询问。该选择只存在内存中，不写入数据库。
- 镜像下载失败、超时（连接 20 秒 / 下载无进度 30 秒）或校验和不匹配时自动回退直连。
- 失败原因会显示在对话框与下载队列的“查看原因”中；取消任务会清理未完成临时文件。
- 启动阶段的仓库同步同样遵循镜像询问流程；如果前端尚未就绪，会等待对话框能力就绪后再显示提示。

## 安装与使用

> 本 fork 推送 `ttl-v<version>` 标签后由 `build-cn.yml` 云端构建并在 GitHub Releases 发布附件（标签 `ttl-v<version>`），也可按下文自行本地构建。当前不提供 arm64 分发包。
>
> 每个 Release 均附带 `SHA256SUMS` 校验文件；下载附件后请在同一目录执行 `sha256sum -c SHA256SUMS` 校验，校验通过后再安装。

本 fork 支持的 Linux 分发包：

| 分发包         | 适用发行版              | 说明                                                                                                                                                                                                        |
| -------------- | ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| DEB            | Debian / Ubuntu 系      | `sudo apt install ./twintaillauncher-cn_<version>_amd64.deb`                                                                                                                                                |
| RPM            | Fedora / Red Hat 系     | `sudo dnf install ./twintaillauncher-cn-<version>-1.x86_64.rpm`                                                                                                                                             |
| Flatpak bundle | 已安装 Flatpak 的 Linux | `flatpak install --user ./twintaillauncher-cn_<version>_x86_64.flatpak`；仅单文件 bundle，不提供 Flatpak 仓库                                                                                               |
| Arch package   | Arch Linux 系           | `sudo pacman -U ./twintaillauncher-cn-<arch_version>-1-x86_64.pkg.tar.zst`（`<arch_version>` 为版本号中的 `-` 替换为 `.`，如 `2.5.5.cn.3`）；由云端 `scripts/build_arch_pkg.sh` 从 deb 生成 |
| AUR / PKGBUILD | Arch Linux 系           | 使用 `scripts/generate_linux_pkgs.sh` 在本地生成 `twintaillauncher-cn-bin` / `twintaillauncher-cn` / `twintaillauncher-cn-git` 的 PKGBUILD（`ttl-bin/`、`ttl-stable-src/`、`ttl-git/`）后执行 `makepkg -si` |

> 分发包名、二进制名（`twintaillauncher-cn`）、desktop 文件与安装路径统一带 `-cn` 后缀，以便与上游系统包并存；`identifier` 保持 `twintaillauncher` 不变，默认数据目录与日志仍与上游相同。

明确不提供：

- **AppImage**
- **Flatpak 仓库 / Flathub 提交**
- **应用内自动更新**
- **上游自动发版工作流**（`build.yml` 等保持禁用；本 fork 使用 `build-cn.yml`）

### 国服清单

`game-manifests-cn/` 随仓库提供，并通过 Tauri `bundle.resources`、deb/rpm 与 Flatpak 内置到 `resources/game-manifests-cn/`，无需用户另行准备外部目录。清单由 `scripts/generate_cn_manifests.py` 在线生成：全局基线 `extra` 从 GitHub 的 `TwintailTeam/game-manifests` 拉取，国服数据从官方国服 HYP/下载器 API 获取，生成结果仅包含 HTTPS 数据地址，不伪造版本、URL、校验和、大小或名称。网络请求优先；无法访问网络时可回退读取 `--cache-dir`（默认 `.cache/cn`）中的本地缓存；若网络与缓存都不可用，则保留现有内置 `game-manifests-cn/` 清单，国服支持不会因 GitHub 不可达而消失。

应用按以下顺序查找国服清单源目录：

1. 环境变量 `TTL_CN_MANIFESTS_PATH`（覆盖内置清单，便于调试或临时更新）
2. 内置资源目录 `<resources>/game-manifests-cn`
3. 旧版外部目录 `$HOME/.local/twintaillauncher-cn/game-manifests-cn`

源目录必须包含 `repository.json`。应用启动时会在任何 GitHub 网络同步之前，将内置国服清单静态同步到数据目录的 `manifests/local/game-manifests-cn` 并加载（不要求源目录是 git 仓库，也不要求 `origin` remote），因此即使全新安装、离线、无任何本地缓存或 GitHub 不可达，国服清单也始终可用；`--install=` 快速启动同样不依赖 GitHub。旧版外部 git 仓库若仍存在，只会尽力更新后再由内置静态文件覆盖。若 GitHub 清单同步失败但国服或已缓存的本地清单已加载，应用会记录警告并继续启动，不因网络问题阻断国服启动。

当前国服清单包含：

- `hyg_cn`：星布谷地国服（`PetitPlanet.exe`，1.0.0）
- `nap_cn`：绝区零国服（`ZenlessZoneZero.exe`，3.4.0）
- `hkrpg_cn`：崩坏：星穹铁道国服（`StarRail.exe`，4.8.0）
- `hk4e_cn`：原神国服（`YuanShen.exe`，7.3.0）
- `bh3_cn`：崩坏3国服（`BH3.exe`，9.2.0）

### 首次启动提示

- 首次同步官方清单仓库时会按设置的镜像配置询问下载方式；若未配置镜像则直接直连。
- 下载队列支持暂停/恢复、取消与失败原因查看；取消与暂停是不同状态。
- 断网约 15 秒后队列会自动暂停，网络恢复后自动继续；手动暂停不会被自动恢复。

## 从源码构建

环境要求与完整开发说明见 [DEVELOPMENT.md](DEVELOPMENT.md)。常用命令：

```shell
pnpm install                 # 安装前端依赖
pnpm dev:tauri               # 开发运行
pnpm run build               # 前端 TypeScript + Vite 构建
pnpm run build:linux         # 构建 Linux deb / rpm
pnpm run build:native        # 按当前系统构建
pnpm run build:flatpak       # 生成 dist-packages/ 下的 .flatpak bundle
pnpm run generate:aur        # 生成 ttl-bin / ttl-stable-src / ttl-git 的 PKGBUILD
python3 scripts/generate_cn_manifests.py --output game-manifests-cn  # 从官方国服 API 重新生成内置清单
```

注意事项：

- 构建 Linux 分发包可使用 `pnpm run build:linux`。**不要直接用 `cargo build --release` 覆盖 release 二进制**：Tauri 未启用 `custom-protocol` feature 时窗口会加载开发地址并出现空白页。
- Flatpak bundle 构建需要本机已有 `flatpak` 与 `org.gnome.Platform//50` 运行时；脚本直接复用已构建的 Tauri 二进制与资源，并从本机（或 `FLATPAK_APPINDICATOR_LIBS_DIR`）补入 indicator/dbusmenu 运行库，不创建或发布 Flatpak 仓库。脚本会检查包内所有 ELF 的 GLIBC 符号版本，超过 `GLIBC_MAX`（默认 `2.35`，即 Ubuntu 22.04 LTS 基线）会直接失败。若宿主 glibc 高于运行时（例如 Fedora 45 的 glibc 2.44 对 GNOME 50 运行时的 2.42），需先在较旧 glibc 环境（如 Ubuntu 22.04 容器）构建二进制；云端 `build-cn.yml` 在 Ubuntu 22.04 上构建二进制与 indicator/dbusmenu 运行库。
- `generate:aur` 的 `ttl-bin` 校验和默认从 GitHub Releases 下载对应版本的 `.deb`（标签 `ttl-v<version>`）；Release 未提供 arm64 附件时其校验和会标记为 `SKIP`，不影响 x86_64 生成。若想直接使用本地构建的 deb，可执行：

```shell
LOCAL_DEB_DIR=src-tauri/target/x86_64-unknown-linux-gnu/release/bundle/deb \
SKIP_GIT_FETCH=1 \
bash scripts/generate_linux_pkgs.sh
```

- 生成的 `ttl-bin/`、`ttl-stable-src/`、`ttl-git/` 与 `dist-packages/` 已被 `.gitignore` 忽略。

## 分支策略与上游同步

| 分支                       | 作用                                                  | 维护方式               |
| -------------------------- | ----------------------------------------------------- | ---------------------- |
| `cn-linglongl`（默认分支） | 本 fork 的开发分支，包含国服支持、镜像流程与打包改动  | 人工维护               |
| `stable`                   | 上游 `TwintailTeam/TwintailLauncher` 的 `stable` 镜像 | 自动 fast-forward 同步 |
| `master`                   | 上游 `master` 镜像                                    | 自动 fast-forward 同步 |
| `cef-experimental`         | 上游 `cef-experimental` 镜像                          | 自动 fast-forward 同步 |

`.github/workflows/sync-upstream.yml` 每天北京时间约 `03:23`（UTC `19:23`）以及手动触发时同步上述上游镜像分支：

- 只允许 fast-forward，绝不 force push；上游与 fork 分支分叉时跳过并报告。
- 明确排除 `cn-linglongl`。
- 使用 `GITHUB_TOKEN` 推送，不依赖第三方 action。

fork 中保留的五个上游工作流（`build.yml`、`sync-locales.yml`、`update-aur.yml`、`update-copr.yml`、`update-winget.yml`）已额外加仓库守卫，且当前在 GitHub 仓库中处于手动禁用状态；不要重新启用它们来向 fork 发版或同步上游翻译。本 fork 的发版使用 `.github/workflows/build-cn.yml`（推送 `ttl-v<version>` 标签或手动触发）。

## 数据目录覆盖

默认数据目录与上游相同（Linux：`~/.local/share/twintaillauncher`）。如需与上游版本或其他副本隔离，可通过命令行参数或环境变量指定独立目录（命令行优先于环境变量，支持 `~`）：

```shell
twintaillauncher-cn --data-dir ~/.local/share/twintaillauncher-cn
# 或
TWINTAIL_DATA_DIR=~/.local/share/twintaillauncher-cn twintaillauncher-cn
```

指定后 `storage.db`、`manifests/`、extras 与日志都会写入该目录。Linux 下单实例 D-Bus 名称会按数据目录生成，因此不同数据目录的实例可以并存；Windows 单实例仍按应用 identifier 判断。Flatpak 分发包使用应用 ID `io.github.linglong_l.TwintailLauncherCn`，与上游 `app.twintaillauncher.ttl` 相互隔离。

> 已有数据不会自动迁移；需要时请手动复制旧目录内容。

## 开发文档

- 环境准备、常用命令、模块结构、下载队列与镜像策略、国服清单接入、打包流程、测试现状与排障说明：见 [DEVELOPMENT.md](DEVELOPMENT.md)。

## 来源与协议

本仓库为 fork，来源与参考项目：

| 角色                 | 用户/仓库                            |
| -------------------- | ------------------------------------ |
| 上游（fork 来源）    | `TwintailTeam/TwintailLauncher`      |
| 游戏清单             | `TwintailTeam/game-manifests`        |
| 国服游戏清单         | 本仓库内置 `game-manifests-cn/`（官方国服 API 生成） |
| 运行器清单           | `TwintailTeam/runner-manifests`      |
| 下载库               | `TwintailTeam/fischl-rs`             |
| 参考实现（启动器）   | `an-anime-team/anime-games-launcher` |
| 参考实现（游戏集成） | `an-anime-team/game-integrations`    |

- 本 fork 遵循上游原始开源协议：GNU General Public License v3.0（GPL-3.0）。
- 仓库根目录的 `LICENSE` 为原始协议全文，未做修改，并随分发一并携带。
- 本 fork 的全部修改同样以 GPL-3.0 协议分发。

## 免责声明

- 本项目主要面向中国大陆国服游戏的启动与学习研究；当前实测覆盖原神国服与星铁国服。
- 本项目仅为学习项目，不接受任何费用。
- 第三方镜像由用户自行配置与选择，本项目不提供、不运营、不保证任何镜像的可用性与安全性。
- 如若侵权，联系删除。
