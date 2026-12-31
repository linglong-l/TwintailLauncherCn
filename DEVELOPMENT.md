# TTL_Linglong-l 开发文档

本文档面向在 `cn-linglongl` 分支上开发、构建和验证本 fork 的维护者；本 fork 的软件显示名为 `TTL_Linglong-l`，内容对应本分支当前实际实现，不代表上游 `TwintailTeam/TwintailLauncher` 的完整功能。

版本策略：主/次版本跟随上游；上游为 `X.Y.Z` 时 fork 使用 `X.Y.Z-cn.<n>`（当前 `2.5.5-cn.3`），补丁号可按需调整并优先跟随上游；`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 与 `Cargo.lock` 中的版本必须保持一致。

## 目录

- [环境准备](#环境准备)
- [常用命令](#常用命令)
- [构建注意事项](#构建注意事项)
- [代码结构](#代码结构)
- [启动流程与清单同步](#启动流程与清单同步)
- [国服清单接入](#国服清单接入)
- [镜像与下载策略](#镜像与下载策略)
- [下载队列与失败原因](#下载队列与失败原因)
- [数据目录与单实例](#数据目录与单实例)
- [日志与环境变量](#日志与环境变量)
- [打包与分发](#打包与分发)
- [分支与工作流](#分支与工作流)
- [测试与验证现状](#测试与验证现状)
- [排障笔记](#排障笔记)

## 环境准备

基础依赖：

- Rust stable（`rustup`）
- Node.js
- pnpm
- Protobuf
- Tauri 2 的 Linux 系统依赖（Debian 系可参考 `.github/workflows/build.yml` 中的 `libwebkit2gtk-4.1-dev`、`libappindicator3-dev`、`librsvg2-dev`、`patchelf`、`libssl-dev`）
- 可选：`flatpak` CLI 与 `org.gnome.Platform//50` 运行时（构建 Flatpak bundle 时需要）
- 可选：`cargo-xwin`（Windows 交叉编译，本 fork 未验证该路径）

## 常用命令

```shell
pnpm install                                      # 安装前端依赖
pnpm dev:tauri                                    # 开发运行
pnpm run build                                    # tsc + vite 构建

cargo check --manifest-path src-tauri/Cargo.toml  # Rust 编译检查
cargo test --manifest-path src-tauri/Cargo.toml   # Rust 单元测试

pnpm run build:linux                              # 构建 Linux deb / rpm
pnpm run build:native                             # 按当前系统构建
pnpm run build:flatpak                            # 生成 Flatpak .flatpak bundle
pnpm run generate:aur                             # 生成 AUR PKGBUILD 到本地目录

python3 scripts/generate_cn_manifests.py --output game-manifests-cn  # 在线生成内置国服清单（GitHub 全局基线 + 官方国服 API）
python3 scripts/generate_cn_manifests.py --cache-dir /path/to/cache --output game-manifests-cn  # 网络不可用时回退本地缓存
```

## 构建注意事项

- **不要用 `cargo build --release` 直接覆盖 release 二进制**。Tauri 未启用 `custom-protocol` feature 时，窗口会按开发模式加载 `http://localhost:1420`，表现为空白页。需要使用 Tauri CLI，例如：

  ```shell
  pnpm tauri build --no-bundle --target x86_64-unknown-linux-gnu
  ```

  或直接运行 `pnpm run build:linux` 生成完整分发包。

- 资源目录解析支持两种布局：`<resource_dir>/resources` 与 `<resource_dir>/build/resources`。本地直接运行 `pnpm tauri build` 产物时资源位于后者；安装包中位于前者。新增资源时请使用 `utils::resources_dir()`，不要硬编码路径。
- build 产物目录通常为：

  - 本地当前系统：`src-tauri/target/release/`
  - Linux 交叉目标：`src-tauri/target/x86_64-unknown-linux-gnu/release/`
  - deb/rpm 位于对应目标目录下的 `bundle/deb/`、`bundle/rpm/`
  - Flatpak bundle 位于 `dist-packages/`

- 当前 `Cargo.toml` 依赖 `sha2` 用于下载校验和，`reqwest` 由 `fischl` 间接提供；不要随意降级锁文件中的依赖版本。

## 代码结构

- `src/`：React + TypeScript + Vite 前端，使用 Tauri 2 API。
- `src-tauri/src/lib.rs`：Tauri 启动流程、状态注册、命令注册和队列 worker。
- `src-tauri/src/commands/`：Tauri 命令入口（`install.rs` 安装、`settings.rs` 设置、`manifest.rs` 清单、`repository.rs` 仓库、`runners.rs` Runner、`network.rs` 网络、`queue.rs` 队列）。
- `src-tauri/src/downloading/`：游戏下载、更新、修复、预下载、Runner/Extras 下载以及下载队列。
  - `connection_monitor.rs`：断网检测与队列自动暂停/恢复。
- `src-tauri/src/utils/`：
  - `github.rs`：GitHub URL 判断、镜像前缀读写与 URL 改写。
  - `mirror_prompt.rs`：镜像确认对话框、前端就绪门闩、提示串行化、会话级选择记忆、下载尝试计划。
  - `download_policy.rs`：镜像/直连尝试序列、超时控制、取消 token、SHA-256 校验与错误组合。
  - `repo_manager.rs`：官方/国服/兼容性仓库同步与清单加载。
  - `db_manager.rs`：SQLite 迁移与数据访问。
  - `game_launch_manager.rs`：Proton/启动命令生成、XXMI/FPS 解锁、日志路径与国服进程适配。
  - `models.rs`：清单与配置数据结构。
  - `args.rs`：命令行参数解析（`--install`、`--data-dir`）。
  - `discord_rpc.rs`：Discord Rich Presence 与各 biz 图标映射。
  - `git_helpers.rs`（私有模块）：`git2` fetch/merge 封装。
  - `gpu.rs`（仅 Linux）：启动时禁用 NVIDIA DMA 渲染。
  - `shortcuts.rs`：桌面与 Steam 快捷方式读写。
  - `system_tray.rs`：托盘菜单。
  - `mod.rs`：通用工具、数据目录覆盖、资源目录解析、清单来源校验等。
- `scripts/`：
  - `generate_cn_manifests.py`：在线生成 `game-manifests-cn/`；全局 `extra` 基线从 GitHub `TwintailTeam/game-manifests`（默认 raw URL，可用 `--global-manifests-base-url` 指定 HTTPS 地址）拉取，国服数据来自官方国服 HYP/下载器 API；请求优先走网络，失败时回退 `--cache-dir`（默认 `.cache/cn`）本地缓存；网络和缓存均不可用时保留现有 `game-manifests-cn/` 内置清单。生成结果校验不含 `file://` 或非 HTTPS 数据地址。
  - `generate_linux_pkgs.sh`：生成 AUR 兼容 PKGBUILD。
  - `build_flatpak_bundle.sh`：使用已构建 Tauri 产物生成单文件 Flatpak bundle。
  - `sync_locales.sh`：上游遗留的翻译同步脚本（对应已禁用的 `sync-locales.yml`）。
  - `templates/`：PKGBUILD 模板。
- `game-manifests-cn/`：随仓库及所有分发包内置的国服清单与 `repository.json`。
- `flatpak/`：Flatpak manifest、desktop 与 metainfo 文件。
- `.github/workflows/`：
  - `sync-upstream.yml`：本 fork 的上游镜像分支自动同步工作流（活跃）。
  - 其余五个上游工作流保留仓库守卫，且在 fork 中处于手动禁用状态。

## 启动流程与清单同步

1. Rust 侧初始化数据库、日志和数据目录。
2. 启动阶段在任何 GitHub 网络请求之前调用 `ensure_bundled_cn_repository()`，把内置国服清单静态同步到数据目录并随 `load_manifests` 加载；即使全新离线启动或 `--install=` 快速启动，国服清单也始终存在。
3. 前端加载完成后调用 `frontend_ready` 命令，标记对话框能力可用。
4. 前端调用 `sync_startup_repositories` 命令；后端先同步内置国服清单并加载，再同步：
   - 官方游戏清单仓库 `TwintailTeam/game-manifests`
   - Linux 兼容性/运行器仓库 `TwintailTeam/runner-manifests`
5. 需要克隆/拉取 GitHub 仓库时通过 `mirror_prompt` 询问镜像选择，镜像失败自动回退直连；取消则跳过对应仓库更新。国服清单来自内置/本地静态目录，不触发镜像询问。
6. 同步完成后再次调用 `load_manifests` 从数据目录加载所有仓库的 `repository.json` 与清单文件。

GitHub/网络失败不会阻断已有本地清单（包括内置国服清单）的加载：若国服清单可用且已加载到内存，`sync_startup_repositories` 记录警告并返回成功，避免用户因无法连接 GitHub 无法启动；已克隆的官方/兼容性仓库仍作为本地缓存继续加载。只有国服清单也不可用等致命情况才返回 `DownloadError` 并通过对话框展示。已有仓库的 `origin` 会保持规范 GitHub URL，避免把镜像地址持久化。

分支约定：

- 官方清单仓库：release 构建拉取 `main`，debug 构建拉取 `next`（`manifest_branch()`）；首次克隆时 release 走默认分支、debug 显式指定 `next`。
- 国服清单：以随包静态目录为准同步到数据目录，不要求 `.git` 或 `origin` remote；若用户目录中仍有旧版 `.git` 克隆，只尽力更新后由静态文件覆盖。
- 国服源是本地/内置路径而非 GitHub URL，因此 `would_mirror()` 为 false，不会触发镜像询问，也不会被改写。

`load_manifests` 顺带处理废弃 Runner 的迁移下载：仅在前端已就绪或未配置镜像时执行，否则记日志延后，避免启动阶段弹窗丢失。

## 国服清单接入

国服清单已随本仓库（`game-manifests-cn/`）及全部分发包内置，由 `scripts/generate_cn_manifests.py` 从官方国服 HYP combo/basic/games 与 CN 下载器 build/patch API 生成；不得手工伪造版本、URL、校验和、大小、语言或名称。

- 来源解析优先级（`repo_manager::cn_manifests_source`）：
  1. 环境变量 `TTL_CN_MANIFESTS_PATH`
  2. 内置资源目录 `<resources>/game-manifests-cn`（`resources_dir(app)`，兼容 `resources` 与 `build/resources`）
  3. 旧版外部目录 `$HOME/.local/twintaillauncher-cn/game-manifests-cn`
- 旧默认路径 `$HOME/GitProjects/game-manifests-cn` 不再使用；已有外部仓库可用 `TTL_CN_MANIFESTS_PATH` 指定。
- 源目录必须包含 `repository.json`，否则视为不可用。
- 同步采用静态文件复制（原子覆盖 `repository.json` 与 `repository.json` 中列出的清单），写入数据目录 `manifests/local/game-manifests-cn`，不依赖 `.git` 或 `origin` remote。运行时仓库 ID 固定为 `local/game-manifests-cn`。
- 当前国服清单包含：
  - `hyg_cn.json`：星布谷地国服，`exe_filename=PetitPlanet.exe`，版本 `1.0.0`
  - `nap_cn.json`：绝区零国服，`exe_filename=ZenlessZoneZero.exe`，版本 `3.4.0`
  - `hkrpg_cn.json`：星铁国服，`exe_filename=StarRail.exe`，版本 `4.8.0`
  - `hk4e_cn.json`：原神国服，`exe_filename=YuanShen.exe`，版本 `7.3.0`
  - `bh3_cn.json`：崩坏3国服，`exe_filename=BH3.exe`，版本 `9.2.0`
  - 官方无 build 数据的 `abc_cn` 会被脚本跳过。
- 游戏参数约定：`*_cn` 默认 `audio_lang=zh-cn`、`region_code=cn_official`；国服 `extra.preload` 固定为 `{}`，`telemetry_hosts` 为空数组，`FullAudioFile.region_code` 为 `""`。
- 清单 `extra` 以 GitHub `TwintailTeam/game-manifests` 的真实上游全球清单为基线（在线拉取；网络不可用时依次回退 `--cache-dir` 缓存与现有内置清单中的真实 `extra`），仅把 `preload` 置空。
- 官方 CN combo 的 `pre_download` 均为 `null`，因此不生成预下载数据；旧版本完整清单官方未提供时不伪造，仅保留最新版本与真实可用的 patch diff。

同源校验（`utils::install_manifest_source_ok`）：

- 全球服（非 `*_cn`）安装只接受仓库 ID 为 `TwintailTeam/game-manifests` 的清单。
- 国服（`*_cn`）安装只接受仓库 ID 为 `local/game-manifests-cn` 的清单，且清单文件名必须为 `<biz>.json`（例如 `hk4e_cn.json`）。
- 下载、更新、修复、预下载等维护入口遇到不匹配时拒绝执行并弹窗。

国服启动适配包括：`yuanshen.exe -> gimi`、`starrail.exe -> srmi` 等；国服引擎日志目录支持原神 `output_log.txt` 与星铁 `Player.log`；Discord RPC 图标按 `hk4e_icon` / `hkrpg_icon` 区分。

## 镜像与下载策略

### 镜像前缀

- 存储键：`github_mirror_prefix`，默认空字符串（禁用镜像，始终直连）。
- `utils::github::mirrored`：仅把 `https://github.com` 开头且后续以 `/` 开始的地址改写为 `<prefix>/...` 形式；其他地址原样返回。
- `mirror_configured()` 为 false 或 URL 不会被改写时，不弹窗也不走镜像。

### 询问行为

- 按钮固定顺序：`取消 / 直连 / 镜像`。
- 前端关闭对话框会回传索引 0，因此索引 0 映射为取消；不存在“不再询问”选项。
- 对话框等待超时为 300 秒，超时默认走直连。
- 提示串行化（`PROMPT_LOCK`），且通过 `mark_frontend_ready()` / `wait_frontend_ready()` 等待前端事件监听就绪，避免启动阶段弹窗丢失。
- 同一批下载中只要存在会触发镜像的 GitHub URL，则整批只询问一次，生成对应 `DownloadUrlPlan`。
- **会话级选择记忆**（`SESSION_CHOICE`）：本次启动内首次询问后，后续下载复用同一选择，不再弹窗。选择只保存在进程内存中，不落盘，因此每次启动都会重新询问。
  - 记忆以镜像前缀为键：修改前缀（`update_settings_github_mirror_prefix`）会调用 `reset_session_choice()` 立即失效并重新询问。
  - `choice_to_remember()` 把「取消」记为「直连」：取消只中止当前这一次操作，本次启动后续的下载自动改走直连。
  - 提示文案（`dialogs.mirror_confirm`）明确说明镜像由用户自行配置、非本项目提供，取消将取消本次下载，超时改用直连。

### 下载执行与回退

- `DownloadUrlPlan` 在用户选择镜像时按“镜像 → 直连”排列尝试；选择直连时仅直连。
- `download_policy` 为异步下载提供保护：
  - 连接超时 20 秒；
  - 无进度超时 30 秒；
  - 支持取消 token；
  - 镜像失败、超时或 SHA-256 不匹配时清理半成品并回退直连；
  - 所有尝试均失败时返回包含每个地址原因的 `DownloadError`。
- 因为 `fischl` 客户端自带长时间重试，超时机制会中止当前 future 并切换到下一次尝试，避免镜像卡住时无进度也无错误。
- 覆盖入口包括：启动清单仓库同步、手动添加仓库、Runner 下载、Extras（FPS / XXMI）下载、Endfield `hgshim` 下载，以及游戏下载/更新/修复/预下载清单中的 GitHub URL。

## 下载队列与失败原因

- 队列任务状态：`queued`、`running`、`paused`、`cancelled`、`completed`、`failed`。
- 用户暂停与取消已区分；取消会清理临时产物且不弹错误框。
- `QueueJobView` 带 `error` 字段；下载页失败项提供“查看原因”按钮，展示后端返回的具体失败阶段与原因。
- Runner 与 Extras 下载注册取消 token；队列激活其他任务时可以中断当前任务。
- 队列最大并发数为 1（`lib.rs` 以 `start_download_queue_worker(handle, 1, ...)` 启动）；`QueueCommand::SetMaxConcurrent` 已实现但当前没有调用方。操作队列时需注意取消/暂停状态与 token 配合。
- 断网自动暂停/恢复（`downloading/connection_monitor.rs`）：后台线程每 5 秒并发探测连通性端点，优先国服/国内可达端点 `autopatchcn.yuanshen.com`、`hyp-api.mihoyo.com`、`api-takumi.mihoyo.com`，再回退 `store.steampowered.com`、`one.one.one.one`、`twintaillauncher.app`；单端点探测超时 6 秒，HTTP 200/204/405 均视为可达，快速成功时立即中止其余探测。连续 3 次失败（约 15 秒）后调用 `queue.auto_pause()` 并广播 `connection_status=offline`；恢复在线且暂停是由断网触发（`auto_paused`）时自动 `auto_resume()` 并广播 `online`。用户手动暂停不会被自动恢复。

## 数据目录与单实例

数据目录解析顺序：

1. 命令行 `--data-dir <path>` 或 `--data-dir=<path>`
2. 环境变量 `TWINTAIL_DATA_DIR`
3. Tauri 默认 `app_data_dir`（Linux 默认 `~/.local/share/twintaillauncher`）

- 支持 `~` 展开；目录不存在时自动创建。
- 覆盖范围包括 `storage.db`、`manifests/`、extras 与日志（默认日志 `<data-dir>/logs/twintaillauncher.log`）。
- Linux 单实例 D-Bus 名称会根据数据目录生成，不同数据目录可并存；Windows 仍按应用 identifier 单实例。
- 不会自动迁移旧数据目录内容。
- 分发包名、二进制名（`twintaillauncher-cn`）、desktop 与安装路径统一带 `-cn` 后缀，系统包可与上游并存；但 `identifier` 仍为 `twintaillauncher`，默认数据目录与日志文件名也保持兼容，共享同一用户数据目录同时运行仍需 `--data-dir` 隔离。
- Flatpak 使用独立应用 ID `io.github.linglong_l.TwintailLauncherCn`。
- Linux 游戏桌面快捷方式与 Steam 快捷方式在非 Flatpak 下调用 `twintaillauncher-cn`（图标名同为 `twintaillauncher-cn`），Windows 桌面快捷方式指向 `twintaillauncher-cn.exe`；Flatpak 仍使用 `flatpak run io.github.linglong_l.TwintailLauncherCn`。

## 日志与环境变量

日志由 `tauri_plugin_log` 写出，文件名固定为 `twintaillauncher.log`：

- 未覆盖数据目录时写入系统 LogDir（Linux 即 `~/.local/share/twintaillauncher/logs/`）；使用 `--data-dir` / `TWINTAIL_DATA_DIR` 时写入 `<data-dir>/logs/`。
- 单文件上限 8 MB，轮转策略 `KeepSome(5)`，时间戳使用本地时区。
- 过滤掉 `h2`、`tracing`、`hyper` 目标的噪声日志。
- 级别：debug 构建为 `Trace`；release 构建默认 `Info`，设置环境变量 `TTL_DEBUG`（任意值）后为 `Debug`。

环境变量一览：

| 变量                               | 作用                                                                        |
| ---------------------------------- | --------------------------------------------------------------------------- |
| `TWINTAIL_DATA_DIR`                | 覆盖数据目录（命令行 `--data-dir` 优先）                                    |
| `TTL_CN_MANIFESTS_PATH`            | 覆盖国服清单源目录（优先于内置 `resources/game-manifests-cn` 与旧默认目录） |
| `TTL_DEBUG`                        | release 构建下把日志级别提升到 `Debug`                                      |
| `TTL_BYPASS_NVIDIA_FIXES`          | 设置后跳过启动时的 NVIDIA DMA 渲染禁用（`utils::gpu::fuck_nvidia`）         |
| `FLATPAK_APPINDICATOR_LIBS_DIR`    | Flatpak 打包脚本的 indicator/dbusmenu 运行库来源目录                        |
| `GLIBC_MAX`                        | Flatpak 打包脚本的 glibc 基线（默认 `2.35`）                                |
| `LOCAL_DEB_DIR` / `SKIP_GIT_FETCH` | AUR 生成脚本使用本地 deb / 跳过网络 fetch                                   |
| `REPO_URL` / `GIT_BRANCH`          | AUR 生成脚本的仓库地址与分支（默认本 fork 与 `cn-linglongl`）               |

## 打包与分发

### deb / rpm

- `pnpm run build:linux` 使用 Tauri 目标 `deb`、`rpm`（`src-tauri/tauri.conf.json` 中已移除 `appimage`）。
- `Cargo.toml` 包名与 `tauri.conf.json` 的 `productName` 均为 `twintaillauncher-cn`（lib 名保持 `twintaillauncher_lib`）：Cargo 包名决定二进制名与运行时 `resource_dir()`（`../lib/twintaillauncher-cn`），`productName` 决定 deb/rpm 资源目录（`/usr/lib/twintaillauncher-cn`）、desktop 文件名与产物名，两者必须保持一致。
- deb 将 `twintaillauncher-cn.desktop` 安装到 `/usr/share/applications/`；rpm 通过 `desktopTemplate` 使用同一文件；产物为 `twintaillauncher-cn_<version>_amd64.deb` 与 `twintaillauncher-cn-<version>-1.x86_64.rpm`，二进制位于 `/usr/bin/twintaillauncher-cn`，图标名为 `twintaillauncher-cn.png`，资源位于 `/usr/lib/twintaillauncher-cn/resources/`。
- `identifier` 保持 `twintaillauncher`，默认数据目录与日志文件名不迁移。
- 构建环境兼容性：上游 Linux 发布在 `ubuntu-22.04` / `ubuntu-22.04-arm`（glibc 2.35）上构建，本 fork 以 Ubuntu 22.04 LTS（glibc 2.35）作为发布基线。`pnpm run build:linux` 使用宿主工具链；在 Fedora 45（glibc 2.44）直接构建会要求 `GLIBC_2.44`。发布用 deb/rpm 在 Ubuntu 22.04 LTS 容器中构建，产物二进制最高要求 `GLIBC_2.34`（不高于 Ubuntu 22.04 LTS 的 glibc 2.35）。
- 资源通过 `tauri.conf.json` 的 `bundle.resources`（Map 形式）打包，包含 `resources/game-manifests-cn/`、`resources/locales/`、`reaper`、`winetricks` 等；deb/rpm 包内均位于 `/usr/lib/twintaillauncher-cn/resources/`，运行时应通过 `utils::resources_dir()` 查找。已通过本地构建 deb/rpm 并检查包内 `game-manifests-cn/repository.json` 及 5 个清单文件存在。

### Flatpak bundle

- 应用 ID：`io.github.linglong_l.TwintailLauncherCn`。
- 推荐直接运行 `pnpm run build:flatpak`（即 `scripts/build_flatpak_bundle.sh`）：
  - 需要本机安装 `flatpak` 与 `org.gnome.Platform//50`；
  - 复用已构建的 release 二进制与资源，若缺失会尝试 `pnpm tauri build --no-bundle`；
  - 生成 `dist-packages/twintaillauncher-cn_<version>_x86_64.flatpak`；
  - 临时 OSTree 仓库在结束后删除，**不创建或发布 Flatpak 仓库**。
  - 注意：该脚本打包的是指定 target 下已构建的二进制，要求其 glibc 不高于运行时的 glibc。当前 Fedora 45 宿主 glibc 2.44 直接构建的二进制在 `org.gnome.Platform//50` 内会报 `GLIBC_2.44 not found`；发布 bundle 使用 Ubuntu 22.04 LTS 容器（构建环境 glibc 2.35，二进制最高要求 `GLIBC_2.34`）构建，也可改用 Flatpak SDK / `flatpak-builder` 按 manifest 在沙箱内编译。
  - Tauri 托盘后端运行时通过 `dlopen` 加载 `libayatana-appindicator3.so.1`，但 GNOME 运行时不含该库及 dbusmenu 依赖。脚本会从 `/usr/lib/<arch>-linux-gnu` 等路径（或 `FLATPAK_APPINDICATOR_LIBS_DIR`）将 `libayatana-appindicator3.so.1`、`libayatana-indicator3.so.7`、`libayatana-ido3-0.4.so.0`、`libdbusmenu-gtk3.so.4`、`libdbusmenu-glib.so.4` 打入 `/app/lib`；manifest 中对应 `appindicator-libs` 模块使用 Debian bookworm 的 deb 包。发布构建应把 `FLATPAK_APPINDICATOR_LIBS_DIR` 指向从 Debian bookworm 提取的库目录（最高要求 `GLIBC_2.29`），避免从 Fedora 宿主带入高版本 glibc 依赖。
  - 脚本在打包前会扫描包内全部 ELF 的 `GLIBC_*` 符号版本；若最高要求超过 `GLIBC_MAX`（默认 `2.35`，即 Ubuntu 22.04 LTS 基线）则直接失败。不要通过提高 `GLIBC_MAX` 绕过发布基线检查。
- Flatpak 内二进制为 `/app/bin/twintaillauncher-cn`，资源位于 `/app/lib/twintaillauncher-cn/resources/`，`--command` 为 `twintaillauncher-cn`；desktop 的 `Icon` 仍按应用 ID `io.github.linglong_l.TwintailLauncherCn` 命名。
- `flatpak/io.github.linglong_l.TwintailLauncherCn.yml` 是供有 SDK 环境时从源码构建的 manifest；源码 URL 固定为 `https://github.com/linglong-l/TwintailLauncherCn.git` 的 `cn-linglongl` 分支。
- 国服清单已打包进 Flatpak 的 `/app/lib/twintaillauncher-cn/resources/game-manifests-cn/`，不再挂载或依赖宿主 `~/.local/twintaillauncher-cn/game-manifests-cn`。Tauri `bundle.resources` 使用 Map 将 `../game-manifests-cn` 映射到 `resources/game-manifests-cn`，避免 `../` 被改写为 `_up_`；`scripts/build_flatpak_bundle.sh` 与 Flatpak YAML 同步复制该目录，并在构建脚本中校验 `game-manifests-cn/repository.json` 存在。
- 沙箱权限包含 `--device=all`、网络、音频、`/media`、`/mnt`、Steam 目录、MangoHud、Gamescope 等；不是面向 Flathub 的强沙箱配置，也不提交 Flathub。
- 已验证 bundle 构建、导入、文件布局（`/app/bin/twintaillauncher-cn`、`/app/lib/twintaillauncher-cn/resources/`、`command=twintaillauncher-cn`）、运行时动态库解析，以及 `org.gnome.Platform//50` 内 12 秒启动冒烟通过；完整 GUI 交互与游戏启动回归仍待补做。

### Arch Linux / AUR

- `scripts/build_arch_pkg.sh [deb-file] [out-dir]`：从构建好的 `.deb` 提取 payload，通过 `makepkg`（本机或 `archlinux:base-devel` 容器）生成 `twintaillauncher-cn-<arch_version>-1-x86_64.pkg.tar.zst`，随云端 Release 一起分发；
- Arch `pkgver` 不允许连字符，因此 `2.5.5-cn.3` 在 Arch 包与 PKGBUILD 中规范化为 `2.5.5.cn.3`，GitHub 标签与 deb 文件名仍使用 `ttl-v2.5.5-cn.3` / `2.5.5-cn.3`；
- `scripts/generate_linux_pkgs.sh [version] [aur]`：
  - 默认版本从 `package.json` 读取，生成 `ttl-bin/`、`ttl-stable-src/`、`ttl-git/` 的 `PKGBUILD`，对应包名为 `twintaillauncher-cn-bin`、`twintaillauncher-cn`、`twintaillauncher-cn-git`；
  - 默认仓库 `https://github.com/linglong-l/TwintailLauncherCn`，默认分支 `cn-linglongl`，可用 `REPO_URL` / `GIT_BRANCH` 覆盖；
  - `ttl-bin` 默认从 GitHub Releases 下载 `ttl-v<version>` 标签下的 `.deb` 计算校验和；未提供 arm64 附件时 `sha256sums_aarch64` 为 `SKIP`，x86_64 不受影响；也可用 `LOCAL_DEB_DIR=<deb目录>` 指向本地 deb，并可用 `SKIP_GIT_FETCH=1` 跳过网络 fetch；
  - 生成目录已被 `.gitignore` 忽略；当前没有启用自动发布 AUR 的工作流，AUR 提交仍需人工完成。

### GitHub Release（云端构建）

- 标签格式：`ttl-v<version>`（如 `ttl-v2.5.5-cn.3`），标签指向 `cn-linglongl` 上要发布的提交；推送该标签或手动触发 `build-cn.yml` 后，GitHub Actions 在 Ubuntu 22.04 上构建并发布 Release；
- 附件：`twintaillauncher-cn_<version>_amd64.deb`、`twintaillauncher-cn-<version>-1.x86_64.rpm`、`twintaillauncher-cn_<version>_x86_64.flatpak`、`twintaillauncher-cn-<arch_version>-1-x86_64.pkg.tar.zst`（`<arch_version>` 为 `<version>` 中 `-` 替换为 `.`）以及用于下载后校验的 `SHA256SUMS`；
- `SHA256SUMS` 由同目录下的全部构建附件生成（`sha256sum twintaillauncher-cn* > SHA256SUMS`），随 Release 一起上传；Release 说明由 `scripts/generate_release_notes.sh` 生成，包含自上一个 `ttl-v*` 标签起的提交变动（按新增 / 修复 / 文档 / 构建与维护 / 其他分类）、各附件 SHA-256 与 `sha256sum -c SHA256SUMS` 校验命令；手动触发 `build-cn.yml` 时可通过 `release_notes` 输入补充面向用户的发布说明；
- 发布包须在 Ubuntu 22.04 LTS（glibc 2.35）环境中构建，并确认包内所有 ELF 的最高 `GLIBC_*` 符号要求不高于 `GLIBC_2.35`；Flatpak bundle 的 `scripts/build_flatpak_bundle.sh` 会自动执行该基线检查（默认 `GLIBC_MAX=2.35`）；
- 当前仅构建 amd64；`stable-src` AUR 包依赖 GitHub 自动生成的标签源码压缩包，`ttl-bin` 依赖上述 Release 附件；
- 上游自动发版工作流保持禁用，本 fork 的发版由 `.github/workflows/build-cn.yml` 完成。
- 仓库启用了 Immutable Releases：发布后资产与标签不可修改/删除，因此工作流先创建草稿 Release、附加全部资产后再发布；已发布 Release 不可再覆盖上传，需发新版本。例外：`ttl-v2.5.5-cn.3` 发布时 `SHA256SUMS` 仅覆盖 deb 与 Flatpak，四个资产的完整 SHA-256 已写在该 Release 说明中。

### 不提供

- AppImage 打包目标与应用内自动更新。
- Flatpak 仓库 / Flathub 发布。
- 上游自动发布流程（`build.yml`、`update-aur.yml`、`update-copr.yml`、`update-winget.yml` 在 fork 中禁用）。

## 分支与工作流

- `cn-linglongl`：默认分支，人工维护本 fork 改动。
- `stable`、`master`、`cef-experimental`：上游镜像分支，由 `.github/workflows/sync-upstream.yml` 自动快进同步；不要直接在上面提交 fork 改动，否则同步会因分叉而跳过。
- `sync-upstream.yml`：
  - 触发：每天 UTC `19:23`（北京时间 `03:23`）及 `workflow_dispatch`（带 `dry_run` 输入）；
  - 仅允许在 `linglong-l/TwintailLauncherCn` 运行；
  - 使用白名单 `stable master cef-experimental`，显式排除 `cn-linglongl`；
  - 同步前校验 `git merge-base --is-ancestor`；分叉时写 step summary 并失败，不 force push；
  - 使用 `GITHUB_TOKEN` + `contents: write` 推送。
- 定时工作流只读取默认分支上的工作流文件，因此 `cn-linglongl` 已设为默认分支。
- 上游原有五个工作流均保留仓库名守卫：
  ```yaml
  if: ${{ github.repository == 'TwintailTeam/TwintailLauncher' }}
  ```
  且在 fork 的 GitHub Actions 页面处于 `disabled_manually` 状态。不要删除这些守卫或重新启用它们，除非明确要维护对应上游流程。
- `build-cn.yml`：本 fork 专用的云端构建与发版工作流，仓库守卫为 `linglong-l/TwintailLauncherCn`，在推送 `ttl-v<version>` 标签或 `workflow_dispatch` 时构建 deb / rpm / Flatpak / Arch 包并创建 Release。

## 测试与验证现状

### 自动门禁（最近一次）

| 检查                                              | 结果                                                                                                                             |
| ------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `cargo test --manifest-path src-tauri/Cargo.toml` | 31 passed / 0 failed                                                                                                             |
| `pnpm test:frontend`                              | 6 passed / 0 failed                                                                                                              |
| `pnpm run build`                                  | 通过（仍有既有 chunk 体积与动态导入提示）                                                                                        |
| `pnpm run build:linux`                            | Ubuntu 22.04 LTS 容器（glibc 2.35）中已通过，产出 `twintaillauncher-cn_2.5.5-cn.3_amd64.deb` / `twintaillauncher-cn-2.5.5-cn.3-1.x86_64.rpm`；包内全部 ELF 最高要求 `GLIBC_2.34`（≤ Ubuntu 22.04 的 2.35） |
| `pnpm run build:flatpak`                          | 已通过，产出 `dist-packages/twintaillauncher-cn_2.5.5-cn.3_x86_64.flatpak`（复用 Ubuntu 22.04 容器产物并打包 Debian bookworm indicator/dbusmenu 库；脚本基线检查通过，全部 ELF 最高要求 `GLIBC_2.34`；导入、动态库解析与 12 秒启动冒烟通过） |
| AUR PKGBUILD 本地生成                             | 已通过（`LOCAL_DEB_DIR` + `SKIP_GIT_FETCH`，包名 `twintaillauncher-cn-bin` / `twintaillauncher-cn` / `twintaillauncher-cn-git`） |
| 工作流 YAML 语法                                  | 新增 `sync-upstream.yml` 已在 GitHub 实测同步成功                                                                                |

### 已人工 / 真机验证

- 国服原神 7.3.0：校验优先更新约 110 秒完成，DB 版本更新，随后启动成功；日志命中 `CNRELWin7.3.0` 与 Direct3D 11 初始化。
- 国服星铁 4.7.0：以 Proton 启动成功，`Player.log` 记录 Unity 2019.4.34f1、Direct3D 11 与 `Set Game Version: 4.7.0`。
- 镜像配置下的 Runner 下载成功；镜像 HEAD/Range 行为与完整文件下载已验证。
- 左下角 Global/China 双向切换经用户实测正常。
- 独立数据目录 `--data-dir` / `TWINTAIL_DATA_DIR` 可创建库、日志并可并行运行两个实例。
- GitHub Actions `sync-upstream` 手动触发同步成功。

### 尚未验证 / 需后续回归

- 旧版本数据库迁移到最新 schema 后的设置读取与安装记录。
- Runner 下载全部交互分支：关闭即取消、超时自动回退直连、直连按钮路径。
- 手动添加仓库走镜像时的目录名（代码固定使用仓库 ID，仍需手工回归）。
- 跨服清单替换后的运行时拒绝弹窗。
- XXMI、FPS 解锁在国服安装上的运行时实测（当前测试环境缺少对应包/未启用）。
- Flatpak 安装后的完整 GUI 交互与游戏启动回归（沙箱启动冒烟已通过，完整交互待补做）。
- deb / rpm 安装到系统后的完整回归。
- Windows 构建与运行路径。
- 遥测域名及部分引擎日志路径的完整核验。

## 排障笔记

- **界面空白 / 加载本地构建产物**：确认使用 `pnpm tauri build` 而不是裸 `cargo build --release`；前者会启用 `custom-protocol`。
- **界面显示 i18n key 或语言列表为空**：检查 `resources/locales` / `build/resources/locales` 是否随二进制存在，`settings.rs` 会按两处回退查找。
- **游戏列表为空或游戏信息加载失败**：确认官方仓库已同步，且国服内置资源 `resources/game-manifests-cn/repository.json` 存在，或 `TTL_CN_MANIFESTS_PATH` 指向有效目录。
- **国服条目缺失**：查看日志中 `CN manifests source not found; skipping China manifests`；确认安装包/构建产物包含 `resources/game-manifests-cn`，或在开发环境重新运行 `scripts/generate_cn_manifests.py` 并重新构建。
- **镜像卡住无进度**：下载策略会日志记录镜像失败原因并回退直连；在设置中清空前缀可完全禁用镜像。
- **启动失败退出码 127**：确认 release 产物旁存在 `resources/reaper` 或 `build/resources/reaper`；本 fork 已统一通过 `utils::resources_dir()` 查找并会在缺失时弹窗。
- **日志位置**：默认 `~/.local/share/twintaillauncher/logs/twintaillauncher.log`；使用 `--data-dir` 时位于 `<data-dir>/logs/twintaillauncher.log`。
- **队列任务失败**：在下载页失败项点击“查看原因”，可看到包含阶段、目标与每个镜像/直连尝试原因的错误详情。
