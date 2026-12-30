# MinIO for macOS

面向 macOS 的轻量级 MinIO Server 桌面管理应用：以图形界面管理多套 MinIO 配置，一键完成 Server 的获取、校验、安装、启动、停止、重启与日志排查。

技术栈：**Tauri 2 + Rust 后端 + React/TypeScript 前端 + SQLite + macOS Keychain**。

## 功能概览

- **应用内管理 MinIO Server**：内置受支持版本清单，从官方 GitHub Releases（`minio/minio`）获取社区版（GNU AGPLv3，无需许可证）与当前 CPU 架构匹配的二进制，SHA-256 校验 + Mach-O 架构检查后安装到应用专属目录（`~/Library/Application Support/MinIO/servers/`），不依赖 Homebrew、终端或 PATH。
- **多配置管理**：新建 / 编辑 / 复制 / 删除 / 切换配置；每套配置独立的数据目录、端口与凭证；提供本地开发、本地测试、局域网共享三套模板。
- **服务生命周期**：启动 / 停止 / 重启 / 强制结束（二次确认）；状态包含未安装、已停止、启动中、运行中、停止中、异常、配置错误；启动前检查二进制、架构、数据目录读写、端口占用、凭证、单实例冲突，并给出可执行建议。
- **日志管理**：实时 tail stdout/stderr（文件重定向，不阻塞子进程）；搜索、错误级别筛选、暂停自动滚动、清空视图、复制、导出（导出前提示检查敏感信息）；历史日志按大小轮转（5 MB × 3）与保留天数清理；所有日志自动脱敏。
- **安全**：Root 密码存入 macOS Keychain（SQLite 仅存引用）；默认监听 `127.0.0.1`，非回环地址给出局域网暴露风险提示；删除配置只删元数据与凭证，不删除数据目录。
- **系统集成**：关闭窗口可选择隐藏而不退出，或隐藏窗口并显示菜单栏图标（选择该模式后菜单栏图标始终显示，打开主界面时也不隐藏；关闭窗口时隐藏 Dock 图标，菜单栏提供「打开主窗体」「退出」）；在「隐藏窗口并显示菜单栏图标」且已设置默认配置时，应用打开将自动启动默认配置并仅显示菜单栏图标、不显示主界面；退出时若服务运行可按设置询问 / 停止 / 保持运行；重启应用可恢复识别仍在运行的受管进程；macOS 通知；登录时启动（LaunchAgent）；深色/浅色模式。
- **Server 版本管理**：查看已安装版本、架构、来源、SHA-256；校验已安装二进制；移除版本（被配置引用时拒绝）。

## 目录结构

```text
├── src/                     # 前端 React + TypeScript
│   ├── api/ipc.ts           # Tauri 命令/事件桥（含浏览器 mock 后端支持）
│   ├── components/          # ProfileForm / LogPanel / UI 基础组件
│   ├── pages/               # ProfileDetail / VersionsPage / SettingsPage / Onboarding
│   ├── lib/format.ts        # 格式化与日志筛选工具
│   └── types.ts             # 与 Rust serde 模型对应的类型
├── src-tauri/               # Rust 后端
│   ├── src/
│   │   ├── app.rs           # AppService：聚合各管理器的业务门面
│   │   ├── commands.rs      # Tauri 命令（invoke_handler 注册）
│   │   ├── credentials.rs   # macOS Keychain 凭证存储
│   │   ├── db.rs            # SQLite schema / 迁移 / 备份恢复 / CRUD
│   │   ├── logs.rs          # 环形缓冲、脱敏、tail、轮转、清理
│   │   ├── macos_exit.rs    # macOS 原生退出拦截（Cmd+Q / Dock / 脚本）
│   │   ├── paths.rs         # 应用数据目录与路径规范化
│   │   ├── process.rs       # 进程管理、健康检查、恢复、强制结束
│   │   ├── runtime.rs       # ServerRuntimeManager：清单/下载/校验/安装
│   │   ├── settings.rs      # 应用设置模型与持久化
│   │   ├── tray.rs          # 菜单栏图标（打开主窗体 / 退出）与 Dock 显隐
│   │   └── validation.rs    # 配置/目录/端口校验
│   ├── resources/versions.json  # 内置受支持 Server 版本清单
│   └── tests/real_minio.rs  # 真实 MinIO 二进制集成测试
├── tests/unit/              # Vitest 单元测试
└── tests/e2e/               # Playwright E2E（mock 后端驱动真实 UI）
```

## 数据目录布局

```text
~/Library/Application Support/MinIO/
├── app.db                   # SQLite 元数据（配置、版本、设置）
├── backups/                 # 数据库备份 / 损坏副本
├── servers/<version>-<arch>/minio
├── logs/<profile-id>/       # server.log（脱敏历史）+ stdout/stderr.raw.log
└── runtime/<profile-id>.json  # 进程恢复元数据
```

## 开发与测试

```bash
pnpm install                 # 安装前端依赖
pnpm tauri dev               # 启动开发模式（Tauri + Vite）

pnpm typecheck               # TypeScript 类型检查
pnpm lint                    # ESLint
pnpm test                    # Vitest 单元测试
pnpm test:e2e                # Playwright E2E（Chromium + mock 后端）

cd src-tauri
cargo test                   # Rust 单元测试 + 真实 MinIO 集成测试
cargo clippy --all-targets   # Clippy
cargo test --test real_minio # 仅真实 MinIO 集成测试（需 /tmp/minio-cache 下有二进制）
```

测试用环境变量（自动化/测试专用，不影响正式使用）：

| 变量 | 作用 |
| --- | --- |
| `MINIO_DESKTOP_DATA_DIR` | 覆盖应用数据目录 |
| `MINIO_DESKTOP_TEST_KEYCHAIN_FILE` | 用 0600 文件代替 Keychain 存储凭证 |
| `MINIO_DESKTOP_BUNDLED_BIN_DIR` | 指向前置预置二进制目录（`<version>-<arch>/minio`） |

## 构建

```bash
pnpm tauri build --bundles app   # 产出 src-tauri/target/release/bundle/macos/MinIO.app
```

最低系统要求 macOS 12 Monterey；支持 Intel x86_64 与 Apple Silicon arm64。

## 说明与约束

- MinIO 社区版仓库已归档，`dl.min.io/server/minio/release` 已下线（410）；MinIO 官方 AIStor 免费版（`dl.min.io/aistor/minio/release`）需要商业许可证，未安装许可证时 Console 登录会报 `invalid Login`，S3 操作也会被拒绝。应用内清单因此改用 MinIO 官方 GitHub Releases 提供的社区版二进制（`RELEASE.2025-09-07T16-13-09Z`，GNU AGPLv3，无需许可证），并固定了 SHA-256 校验值。
- 旧版 AIStor 的二进制与数据目录（`.minio.sys/format.bin`）与社区版不兼容：应用会在「Server 版本」页面标记已安装的 AIStor 版本，启动前检查与数据目录校验也会阻止复用旧数据目录并提示改用新目录。
- MVP 采用单实例模式：多套配置可保存、可快速切换，但同一时间只运行一套。
- 应用退出与登录启动是两个独立设置；配置级 `auto_start` 控制是否随应用自动启动 MinIO。
- 修改正在运行实例的数据目录会被拒绝；删除配置不会删除对象数据。
