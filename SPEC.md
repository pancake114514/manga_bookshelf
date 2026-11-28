# SPEC —— 当前工作项规格

| 项 | 内容 |
| --- | --- |
| 项目 | MangaShelf（Tauri 2 + Rust + Vue 3） |
| 规格对象 | 当前活跃工作项：**前后端系统性缺陷修复与协议一致性治理（Phase 0–4 全部完成）** |
| 任务类型 | **代码修复与工程治理（Phase 0–4 自动化门禁全绿，待真机冒烟）。** |
| 规格版本 | 2026-11 第 6 版 |
| 状态 | **Phase 0 – Phase 4 已全部落地（待真机冒烟验收）** |
| 可执行规格 | [specs/2026-11-remediation-plan.md](specs/2026-11-remediation-plan.md)（上一轮文档回填规格已归档：[specs/2026-11-doc-backfill.md](specs/2026-11-doc-backfill.md)） |
| 产品事实源 | [wiki/M1-Requirements.md](wiki/M1-Requirements.md)、[wiki/产品定义与边界.md](wiki/产品定义与边界.md)、[wiki/产品术语表.md](wiki/产品术语表.md) |
| 代码基线 | 分支 `master`（基于 `f65df0a` 完成 Phase 4） |

## 1. 背景与目标

基于 `master @ 0247e3a` 的前后端全量代码审查，发现后端存在安全边界、跨盘迁移/路径持久化、静默数据损坏、持锁 I/O 与扩展性缺陷，前端存在 IPC 错误契约断层、Vue 3 `v-for` ref 运行时崩溃、热区遮挡、状态分裂与异步竞态等问题。

本工作项旨在按阶段系统性消除上述缺陷，并通过统一错误契约、单一事实源 DTO 与自动化检查门禁保证前后端协议持续一致：

1. **已完成（Phase 0 + Phase 1 + Phase 2 + Phase 3 + Phase 4）**：
   - Phase 0：`AppError`/`ApiError` 统一错误契约、`supported_extensions` 单源下发、ESLint + `eslint-plugin-vue` + JSDoc `checkJs` + `api.test.mjs`、顺带修复 `Bookshelf.silentReload` `seq` 漏判与 `DirectoryView.rate` prop 变更；
   - Phase 1：`set_cover_from_file` 拷贝封面进对象目录（`.cover_<8位uuid>.<ext>`）、协议层 `storage_root` 强边界（403）/非图禁回退（415）/`nosniff`、启用 CSP、`delete_object` Fail-Closed、`open_in_explorer` 边界校验、`checkpoint` 校验与 `add_image` 外键显式报错、RAII 事务与信号量许可与活动任务关闭拦截；前端修复 `EditDialog` `v-for` ref 崩溃与补全过滤与孤儿卷号、`EdgeResize` 避让滚动条/关闭按钮与全屏/最大化隐藏、`Bookshelf` 批量 R-18 三态打标。
   - Phase 2：**并发 I/O 解耦与前后端竞态消除**——`ProtocolPool` 8 worker 有界线程池 + 迁移期 503 排空 + `128 MB` 单文件读取上限（413）、封面协议改用轻量 `CoverInfo` 查询、`PRAGMA busy_timeout = 5000`、全量 24 个 I/O 命令 async 化、慢盘删除/补登记/写探测锁外化、导入 Phase 3 事务内重算 `next_sort_order` 与 best-effort 回滚、写路径统一迁移期拦截、缩略图 singleflight 去重 + 编码上限、`copy_image_keep_name` 改 `create_new`、系列与分卷默认隐藏 R-18 + `ObjectVerify.effectively_empty`；前端分离 `store.catalog`、统一 `store.directoryBookmarks` 与 `nextNavGen()`/`refreshActiveView()`、`Bookshelf` 错误/空态/IntersectionObserver/分组截断、`Reader` 模式互斥与 40 图防抖预载及 5 项 UX 修复、`ImportDialog`/`EditDialog`/`LibraryDialog` 防并发关闭与请求代际保护。
   - Phase 3：**相对路径演进（Schema v5）、跨盘迁移、查询扩展性与网格重排平滑动画**——升级前自动 WAL checkpoint + `.bak-v{current}` 备份与前向版本拒绝、`objects`/`images` 路径相对化与剥离 `\\?\`、`map_path` 组件级保留大小写与跨设备递归复制校验、500 分块 `IN (?)`、统一 SQL 下推 `db::query_objects`、消除详情/标签/校验/迁移 N+1、`storage_path_taken` 索引+词法无锁化、Windows 校验大小写不敏感与词法缓存键、`collect_images` `is_file()`、`find_thumb_cover` 确定性排序、`get_objects.filters` 取消二次 JSON 序列化；前端新增 `reflow.js` + `useGridReflow.js`，为书架卡片/分组（含 R-18 显隐切换）与详情缩略图网格在缩放/密度/折叠列数变化时提供流畅 FLIP 位移动画。
   - Phase 4：**架构解耦、组件模块化、CI 收口与无障碍收尾**——`ci.yml` 补全前端测试/lint/typecheck、`tauri-plugin-single-instance` 升稳定版 `2`、开发模式放开 F12；后端抽离 `path_utils.rs`（解除 `service` ↔ `library_manager` 循环依赖）与 `protocol.rs`、私有化 `Database::conn` 并清理 10 处 `.filter_map` 吞错、收紧 `set_config_value` 与 `config::db_path()`；前端抽离 `useHotkeys.js`、`useShelfBatch.js`、`useReaderBookmarks.js`、`useReaderViewport.js`、`useBatchImport.js`，右键菜单上提为 `Bookshelf` 单实例，`DirectoryView` 增 120/批渐进渲染与键盘打开，`TagFields` 改单向受控，补齐无障碍按钮/ARIA/焦点操作显露与 `.done-badge` 右下防重叠，统一定制按钮主题至 `themeOverrides`。

## 2. 已锁定的设计决策

1. **换封面（Phase 1）**：新增 `set_cover_from_file(oid, source_path)` 校验并复制到对象目录为 `.cover_<8位uuid>.<ext>`，封堵库外 `cover_image` 任意本地文件读取。
2. **DB 路径存储（Phase 3）**：通过 Schema v5（含迁移前自动备份与前向版本拒绝）将路径改为相对 `storage_root` 的相对路径，并支持跨盘迁移。
3. **关闭 R-18 时系列侧栏（Phase 2）**：隐藏 R-18 分卷（`get_series_volumes` 接收 `include_r18`，默认 `false`）。
4. **前后端协议强校验（Phase 0）**：采用轻量方案（Rust IPC serde 契约单测 + 前端 ESLint + `eslint-plugin-vue` + JSDoc `checkJs` + `npm test`）。

## 3. 范围与排除项

- **当前已执行**：仅文档更新与计划书落盘，未修改任何源码、配置或数据库。
- **下一批待批准执行**：严格按 [specs/2026-11-remediation-plan.md](specs/2026-11-remediation-plan.md) §4 的 Phase 0 + Phase 1 文件级清单推进。
- **不直接操作用户真实数据库**：所有 Schema/数据变更均通过 Rust 迁移逻辑与单元测试验证，遵循既有约束。

## 4. 验收门禁（DoD）

1. 后端：`cd src-tauri && cargo test --lib` 全绿 + `cargo clippy --all-targets -- -D warnings` 零警告（不跑 `cargo fmt`）。
2. 前端：`cd frontend && npm test && npm run lint && npm run typecheck && npx vite build` 全绿。
3. 文档与真机冒烟：同步更新 [docs/technical/接口清单.md](docs/technical/接口清单.md) 等技术文档，并按 [specs/2026-11-remediation-plan.md](specs/2026-11-remediation-plan.md) §6 完成 Tauri 真机冒烟检查。
