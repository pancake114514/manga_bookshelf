# MangaShelf 交接说明（handoff）

更新时间：2026-11-01（快照）· 增量补记 2026-11-10 / 11-11 / 11-28 / 12-03 · 分支 `master` · 版本 v0.2.0（三处版本号同步递增并打 tag `v0.2.0`）

> **历史快照**：§1–§6 记录 2026-11-01 的交接状态，不是当前需求；§0 为 2026-11-10/11 的增量补记。
> 产品与技术事实源见 `wiki/`、`docs/technical/`、`SPEC.md`（路由见 `AGENTS.MD` §7）。文中与代码不一致处以代码为准。

## 0. 2026-11-10 / 11-11 增量补记

### 0.1 文档体系补齐（`2944c5b`、`db7cf97`）

`AGENTS.MD` 路由表指向的 `wiki/`、`docs/technical/`、`docs/milestones.md`、`SPEC.md`、`specs/` 此前**全部不存在**，本次按代码反推补齐 12 份（2,570 行）：

- `wiki/`：产品定义与边界、产品术语表、M1-Requirements（8 模块 88 条，每条带可验证验收口径）
- `docs/technical/`：README 总入口 + 架构与模块、数据模型、接口清单、前端结构、质量与构建
- `docs/milestones.md`、`SPEC.md`、`specs/2026-11-doc-backfill.md`
- README/handoff 与代码对齐：搜索优先于筛选、单页对象即判「读完」、R-18 标签不可点、双页以奇数页为基页、
  导入无中途取消入口、孤儿目录仅报告、老库不重跑基线 DDL。8 条差异（D1–D8）留档在 `wiki/M1-Requirements.md` §10.4。

### 0.2 P1 修复（`f783a18`）

| 问题 | 处理 |
|---|---|
| 搜索建议不弹出 | ①建议只读 `tagValues`/`series`，而这两个值仅 `boot()` 加载——走 SetupGate 重设目录后恒为空且无报错；抽出 `loadLibraryMeta()` 并在设置目录成功后调用 ②建议增加对象名匹配（输入框已承诺「搜索对象名或标签」）并按值去重 |
| 点建议误触发窗口拖动 | 建议项 `mousedown` 只 `prevent` 未 `stop`，冒泡到顶栏 `barMouseDown` → `startDrag`；改为 `@mousedown.stop.prevent` |
| 评分删不掉 | naive-ui `NRate` 的 `clearable` 默认 false；5 处 `n-rate` 全部补上，卡片 tooltip 的「再次点击清除」才成立 |

### 0.3 P2 修复（`c0883e1`）

| 问题 | 处理 |
|---|---|
| 详情侧栏竞态 | 加 `loadGen` 代际守卫，快速切换同系列卷时旧请求不再覆盖新卷书签/分卷 |
| 双页自由缩放副页变形 | 左右两图各用自己的 `naturalWidth`；进入自由模式改读 `img.naturalWidth`（原用主位基准，RTL 下会算错） |
| 多选态 R-18 遮罩吞点击 | 多选时不渲染遮罩（R-18 徽标保留），点击回到卡片选中逻辑 |
| `created_at` 时区偏移 | SQLite `CURRENT_TIMESTAMP` 为 UTC 且无后缀，解析补 `Z` 后按本地显示 |
| 可关闭列表下标 key | `:key="i"` → `:key="file"`，删除中间项不再复用错位 |

### 0.4 P3 修复（`4b5dadf`，2026-11-11）

| 问题 | 处理 |
|---|---|
| 进度口径不一致 | 书架「阅读进度」排序改复用 `utils.readProgressPct`（原 `idx/image_count`），与卡片进度条同源；此前"读完"的书永远排不到 100% |
| 静默失败 | 阅读器 4 处书签操作（增/删/备注）与详情页评分改用 `message.error`，失败不再只进控制台 |
| 焦点不可见 | 全局 `:focus-visible` 焦点环（瑞士红 2px 描边 + 2px 偏移） |
| 键盘可达（部分） | 卡片 Enter 打开、Space 在多选态切换选中；系列/标签 chip 与评分星支持 Enter/Space |
| 死代码 | 删除零引用的 `IconPlus` / `IconStar` / `IconPanelLeft` |
| 最大化图标失真 | 监听 DOM `resize` 重同步（覆盖 Win+↑、贴靠、双击标题栏），150ms 防抖并在卸载时清理 |
| 迁移后书架不刷新 | 迁移成功 `store.reloadTick++`，书架按新库根重取 |

### 0.5 P0 安全修复（`874eb45`，2026-11-11）

| 问题 | 处理 |
|---|---|
| 名称/路径校验只在前端命令里生效（§5 2.3） | `import_directory`（新建分支）、`resolve_append_target_dir`（按对象名重建）、`update_object_name` 三处补 `validate_windows_path_name`；未改名时跳过校验，避免历史名导致「只改标签也整单失败」 |
| 删除可越出库根（§5 2.3） | `remove_dir_all` 前用 `is_relative_to` 断言在库根内（该函数提升为 `pub(crate)`）；库外路径只删记录并回一条 warning |
| 配置写入无限制（§5 4.1） | `set_config_value` 只放行 `ui_` 前缀且 ≤64 字符，拒绝 `storage_root`/`schema_version` 等内部键 |
| 校验器遗漏控制字符 | `validate_windows_path_name` 增加控制字符拒绝 |

测试 66 → 71（越界名称导入、越界改名、历史名未改放行、库外存储目录跳过删除、配置键白名单）。

### 0.6 P1 修复（`ce9cc4c`，2026-11-11）

| 问题 | 处理 |
|---|---|
| 搜索时筛选被丢弃（2.1） | 新增 `service::search_objects_filtered`：在搜索结果上继续套用系列/标签筛选，`get_objects` 的 `q` 非空分支改走它 |
| `update_object` 四次独立提交（2.2） | 新增 `service::update_object` + `ObjectUpdate`，四项同一事务；`db::set_tags` 拆出 `write_tags_rows`（不自开事务），否则外层事务里嵌套会报错 |
| `collect_images` 吞错（2.4） | 改为 `Result`：导入与补登记上抛（触发回滚）；计数上抛给前端；库校验记 `warn` 后跳过该项 |
| DB 初始化失败 panic（3.4） | 服务改在 `Builder::build()` 之后、`App::run()` 之前建立——单实例判重在 build 阶段的 `initialize_all` 内完成（已核对 tauri `app.rs:2440`）；失败弹原生对话框后 `exit(1)` |
| 名称按字节计长（4.4） | 改按字符数；保留名先 `trim()` 空格/点，堵住 `CON .txt` |
| 老库缺唯一索引（2.5） | 新增 **v4 迁移**：补齐 4 个基线索引、先去重再建 `idx_tags_unique`、清孤儿标签/图片、补 `schema_version`；幂等，新库为空操作 |

> ⚠ **v4 迁移会改动真实库**（删重复标签行、建索引、清孤儿行）。应用只在图库迁移时做 `.bak` 备份，
> schema 迁移不备份，升级前建议手动 `Copy-Item library.db library.db.bak-v3`，或用 `MANGASHELF_DB` 指向副本先验证。

测试 71 → 74（v4 迁移、搜索∩筛选、冲突整单回滚）。

### 0.7 仓库状态

- 分支仅 `master`；已完全合并的 `minimalism` 于本次删除（本地 + 远程），远程现存 `v0.1.0`/`v0.1.1` 两个 tag。
- 提交序列：`2944c5b`（文档）→ `db7cf97`（文档对齐）→ `f783a18`（P1）→ `c0883e1`（P2）→ `4b5dadf`（P3）
  → `c01e7af` / `d2fc1ed`（handoff 补记与订正）→ `874eb45`（P0 安全）→ `ce9cc4c`（P1）。
- 前端构建 `vite build` 通过；后端 `cargo test --lib` **74 项**通过、`cargo clippy --all-targets -D warnings` 零警告（P0 新增 5 例、P1 新增 3 例）。
- 真机冒烟（2026-11-11）：用户在 `node dev.mjs` 下实际启动查看，**未发现问题**；
  覆盖范围为启动与日常渲染，未逐项回归 P1/P2/P3 的具体交互（见 §0.8）。

### 0.8 仍未处理

- §5 批次 2–4 剩余未修：删除持锁做物理 IO（3.1）、整文件读入无上限（3.2）、
  三条查询命令非 async（3.3）、缩略图 `.tmp` 竞争（4.2）、复制 TOCTOU（4.3）、
  `collect_images` 不判 `is_file`（4.5）、`filter_map` 吞错（4.6）、`find_thumb_cover` 顺序（4.7）。
  **已完成 2.1–2.5、3.4、4.1、4.4**，见 §0.5 / §0.6。
- **完整 ARIA/键盘体系未做**：书签行、搜索建议项、详情页缩略图仍是 `div`/`span + click`；
  卡片内嵌套可聚焦按钮，`role` 语义不完整。属独立重构，建议单独立项。
- **前端无组件级自动化测试**：仅 `naming.js` 有单测，CI 也不执行前端测试。
- **逐项真机回归未做**：P1/P2/P3 的交互项（建议面板、评分清除、侧栏切换、双页自由缩放、R-18 多选）
  只有构建级验证 + §0.7 的启动冒烟，未逐条走查。
- 历史遗留未验证：R-18 遮罩解除、阅读器偏好恢复、迁移/删除的关闭拦截。

### 0.9 2026-11-28 全量代码审查、文档对齐与修复计划落盘

1. **全量只读审查**：对 `master @ 0247e3a` 开展前后端全面设计缺陷审计（后端 4 Critical / 9 High / 10 Medium / 5 Low；前端 4 Critical / 12 High / 15 Medium / 7 Low）。
2. **已锁定 4 项设计决策**：
   - 换封面（Phase 1）：新增 `set_cover_from_file` 校验并复制到对象目录为 `.thumb.<ext>`，封堵库外 `cover_image` 任意文件读取；
   - 路径模型（Phase 3）：通过 Schema v5（含自动备份与前向版本拒绝）将 DB 存储路径改造为相对 `storage_root` 的相对路径，并支持跨盘迁移；
   - 系列侧栏 R-18（Phase 2）：关闭 R-18 时隐藏 R-18 分卷；
   - 协议门禁（Phase 0）：轻量方案（Rust IPC serde 契约单测 + 前端 ESLint + `eslint-plugin-vue` + JSDoc `checkJs` + `npm test`）。
3. **文档与计划**：已将 `README.md`、`docs/technical/*`、`docs/milestones.md`、`wiki/M1-Requirements.md`、`SPEC.md` 同步更新至 `0247e3a`（后端 5,786 行 / 74 项单测 / Schema v4），并将《前后端系统性缺陷修复与协议一致性治理计划》落盘至 [specs/2026-11-remediation-plan.md](specs/2026-11-remediation-plan.md)（首批范围为 Phase 0 + Phase 1，待用户批准后执行）。

### 0.10 2026-11-28 Phase 0 + Phase 1 实施完成

- **Phase 0**：新增后端 `error.rs`（`AppError`/`ErrorCode`）与 `StateResponse.supported_extensions`；前端收口 `errors.js` + `api.js`（统一 `ApiError`、`pickFile`、`win.startResize`）、安装并配置 ESLint（`eslint-plugin-vue`）+ JSDoc `checkJs` + `api.test.mjs`；同步修复 ESLint 检出的 `Bookshelf.silentReload` `seq` 漏判、`DirectoryView.rate` prop 变更与 `ImportDialog` 未使用索引。
- **Phase 1**：
  - 后端：新增 `set_cover_from_file`（拷贝至对象目录 `.cover_<8位uuid>.<ext>`）、`update_object` 校验封面在对象/库根内、`mangashelf://` 强制库根边界（403）/非图禁回退（415）/`nosniff`、启用 CSP；`delete_object` 改为严格 Fail-Closed、`open_in_explorer` 补库根边界与剥 `\\?\`；`checkpoint` 校验 `(busy, log, checkpointed)`、`add_image` 改 `ON CONFLICT(id) DO NOTHING`、`resolve_append_target_dir` 拒绝不存在对象；`migrate_library` 阶段 ③ 改 RAII `unchecked_transaction()` 与 `lock_db()` 毒锁回滚；`THUMB_SEMAPHORE` 改 RAII `SemaphorePermit`；统一 `LibraryService` 活动写任务计数并覆盖删除/迁移/导入/修复关闭拦截且防弹窗叠弹；`apply_series` 清除孤儿卷号；`sniff_image_file` 改 12 字节头读取并支持 TIFF。
  - 前端：`EditDialog` 修复 `v-for` ref 数组崩溃、过滤建议、无系列禁填并清空卷号、保存中禁关；`EdgeResize` 在最大化/全屏隐藏并缩小热区避让滚动条与关闭按钮；`TagFields` + `Bookshelf` 批量打标支持三态 R-18，`changeCover` 改用单选 `pickFile` + `setCoverFromFile`。
- **验证门禁（全绿）**：后端 `cargo test --lib` **84 passed** + `cargo clippy --all-targets -- -D warnings` 零警告；前端 `npm test`（2/2 套件）、`npm run lint`、`npm run typecheck`、`npm run build` 全部通过。
- **待真机冒烟（`node dev.mjs`）**：外图换封面、CSP 下加载/样式与协议拦截、导入/迁移报错弹窗、编辑标签 `+`/双击、最大化右上角关闭与右侧滚动条、批量 R-18。

### 0.11 2026-11-28 Phase 2 实施完成

- **后端（并发 I/O 解耦、规则对齐与事务收口）**：
  - 协议服务：`lib.rs` 将无界 `std::thread::spawn` 收敛为 8 worker 有界 `ProtocolPool`，迁移窗口通过 `try_begin_protocol_read` 返 503，`read_file_response` 限 **128 MB** 上限（超限 413）；`commands.rs` 封面解析改走轻量 `CoverInfo` 查询。
  - 异步与锁治理：`db.rs` 设置 `PRAGMA busy_timeout = 5000`；其余查询/配置/文件打开命令全部标 `#[tauri::command(async)]`；`service.rs` 内存缓存 `storage_root` 供高频读取，`delete_object` 将缩略图清理与 `remove_dir_all` 移出 DB 锁，`apply_verify_fixes` 将盘探移出 DB 锁并在事务内完成补登记，`import_directory`/`import_single_files` 在 Phase 3 `unchecked_transaction` 内重算 `next_sort_order` 并改 `rollback_import` 为 best-effort；`update_object`、`update_last_read`、`set_series_for_object`、`add_bookmark`、`remove_bookmark` 补齐迁移守卫。
  - 文件/缩略图并发：`thumbnail.rs` 新增 `20000×20000` / `256 MB` 解码限制、唯一 `.tmp.<uuid>` 与 `IN_FLIGHT_THUMBS` singleflight 去重；`file_ops.rs` 的 `copy_image_keep_name` 改 `create_new`；`library_manager.rs` 使用唯一探测文件并等待在途协议读排空；`commands.rs` 的 `get_series_volumes` 改为 `include_r18: Option<bool>`（默认 `false`）；`ObjectVerify` 新增 `effectively_empty`。
- **前端（状态流统一、竞态消除与 UX 收口）**：
  - `store.js` 分离 `catalog`、统一 `directoryBookmarks`（+ `loadDirectoryBookmarks`）、提供 `nextNavGen()`/`isCurrentNavGen()` 与 `refreshActiveView()`，并在瞬时失败时保留已有元数据；`TopBar` 读 `store.catalog`，`App.vue` 改接 `refreshActiveView()`。
  - `Bookshelf.vue` 区分加载失败/加载中/真为空库/无匹配结果，修正 `store.objects` 写入时机、交错退出 420ms 上限、`groupedAll`/`groups` 拆层、`IntersectionObserver` 触发及 `openDir`/`openReader` 导航守卫；`DirectoryView`/`DirectorySidebar` 共享书签并随 `store.r18` 更新分卷列表。
  - `Reader.vue` 互斥单/双页加载器、改 40 URL 有界防抖预载、增失败重试 UI、双页书签高亮与锁防抖、保护异步偏好恢复、`async back()` 等候落库并同步目录进度、修封面页码与自由缩放点击误翻及悬停/弹窗自动隐藏保护；`ImportDialog`/`EditDialog`/`LibraryDialog` 补齐关窗锁定、模式切换重置、`scanGen`/`batchRunId`/`seriesReqGen` 与 `effectively_empty` 对齐。
- **验证门禁（全绿）**：后端 `cargo test --lib` **89 passed** + `cargo clippy --all-targets -- -D warnings` 零警告；前端 `npm test`（13 passed + naming ALL PASS）、`npm run lint`、`npm run typecheck`、`npm run build` 全部通过。

### 0.12 2026-11-28 Phase 3 + 自适应网格平滑重排实施完成（`d5fd36a`）

- **前端自适应网格 FLIP 平滑重排**：新增纯几何增量计算模块 `frontend/src/reflow.js`（及 `frontend/test/reflow.test.mjs` 单元测试）与 `frontend/src/composables/useGridReflow.js`（`ResizeObserver` + 单批读/单批 WAAPI 合成层 `translate3d` 补间动画 + 视口缓冲裁剪 + 在途动画连续接力 + `prefers-reduced-motion` 尊重），已接入 `Bookshelf.vue`（响应窗口/侧栏宽度变化、密度切换、系列组折叠与 R-18 显隐切换；R-18 切换保留 `renderCount` 预算并对新显现卡片执行同曲线 `opacity` 淡入，平滑滑移与快速连点中途折返一致）与 `DirectoryView.vue`（缩略图网格列数重排）。
- **后端（Schema v5、相对路径、跨盘迁移与查询扩展性）**：
  - Schema v5 与路径模型：`db.rs` 新增升级前自动 `checkpoint + .bak-v{current}` 备份、前向版本拒绝、`CHECK(last_read_idx >= 0)` 与 5 条性能/唯一索引，并在同事务内将 `objects`/`images` 路径转为相对 `storage_root` 的 `/` 路径（剥离 `\\?\`）；`library_manager.rs` 新增 `strip_win_verbatim`/`normalize_lexical_key`/`to_stored_rel_path`/`resolve_stored_path` 并修正 `map_path` 保留文件名原始大小写；`service.rs` 在全部读路径按权威 `storage_root` 解析物理路径，全部写路径保存相对路径。
  - 跨盘迁移：`library_manager::move_dir_with_cross_device_fallback` 在同盘优先 `fs::rename`，跨设备错误自动降级「递归复制 + 文件数/字节校验 → DB 提交 → 删除源目录」，回滚按 `MoveKind` 精准清理拷贝产物。
  - 扩展性与文件健壮性：`assemble_objects` 按 500 分块执行 `IN (?)`；`query_objects` 将 R-18/搜索/系列/多类别标签筛选下推 SQL；消除 `verify_library`/`prepare_library_migration`/`get_object_detail`/`get_tag_values` N+1；`storage_path_taken` 改索引+词法查找不触盘；Windows `verify_library`/`apply_verify_fixes` 文件名大小写不敏感；`thumbnail::thumb_prefix` 使用 `normalize_lexical_key`；`file_ops` `collect_images` 强制 `is_file()` 且 `find_thumb_cover` 按自然序确定性选择；`get_objects.filters` 去掉 JSON 二次序列化改传结构化对象。
  - 验证门禁（全绿）：Rust `cargo test --lib` 102/102 通过、`cargo clippy --all-targets -- -D warnings` 零告警；前端 `npm test`（`api.test.mjs` 14、`naming.test.mjs` 12、`reflow.test.mjs` 13 全 PASS）、`npm run lint`、`npm run typecheck` 与 `npm run build` 全部通过。

### 0.13 2026-11-28 远端同步与剩余计划（Phase 4）梳理

- **远端基线**：Phase 0–3 全部代码与配套文档已提交并推送至 `origin/master`（`0247e3a..d5fd36a`）。
- **剩余待实施计划（Phase 4，详见 [specs/2026-11-remediation-plan.md](specs/2026-11-remediation-plan.md) §5）**：
  - **Batch 4A（CI 与依赖收口）**：`ci.yml` 补全前端 `npm test` / `lint` / `typecheck`；升级 `tauri-plugin-single-instance` 至稳定版 `2`；`main.js` 开发模式放开 F12 / DevTools。
  - **Batch 4B（后端分层解耦）**：抽离 `path_utils.rs` 打破 `service` ↔ `library_manager` 循环依赖；私有化 `db.conn` 并收口事务；清理 `db.rs` 剩余 10 处 `.filter_map` 吞错；抽离 `protocol.rs`（缩略图直接传 `(u32, u32)`）；修复 `set_config_value` 校验与 `config::db_path()`；剩余命令错误逐步统一为 `AppError`。
  - **Batch 4C（前端大组件拆分与交互）**：拆分 `Reader.vue`（771 行）、`Bookshelf.vue`（713 行）、`ImportDialog.vue`（431 行）；集中式快捷键/弹窗栈协调器；`ObjectCard` 右键菜单上提单实例；`DirectoryView` 补渐进渲染与键盘打开；简化 `TagFields` 双向 `watch`；修复 `sidebar.js` 泄漏、`TopBar` 详情页搜索切回、`windowState.js` 双击距离。
  - **Batch 4D（无障碍与样式收口）**：书签/搜索建议/缩略图语义按钮与 ARIA；`.app-shell .n-button` 迁入 `themeOverrides`、`100vh` 改 `flex: 1`；修正 `ObjectCard` 徽标重叠与单页进度细节；补充组件级测试。
- **待真机冒烟（`node dev.mjs`）**：Phase 1–3 核心功能回归 + 窗口缩放/侧栏拖动/密度/分组折叠/R-18 显隐切换 FLIP 重排动画手测（清单见 `specs/2026-11-remediation-plan.md` §6）。

### 0.14 2026-11-28 / 12-03 Phase 4 架构解耦、滚动修复与 `v0.2.0` 发布（`382c328`）

- **Batch 4A（CI 与依赖）**：`.github/workflows/ci.yml` 补入前端 `npm test`、`npm run lint`、`npm run typecheck`；`src-tauri/Cargo.toml` 将 `tauri-plugin-single-instance` 升为稳定版 `2`；`frontend/src/main.js` 仅非 `DEV` 构建拦截 F12 / DevTools。
- **Batch 4B（后端分层解耦）**：新建 `path_utils.rs` 收敛纯路径工具，彻底打破 `service` ↔ `library_manager` 循环依赖（`LibraryService::migrate_library` 协调迁移阶段）；私有化 `Database::conn` 并新增 `transaction`/`db_path`/`rollback_if_in_tx`/`storage_path_ids_ci`/`list_object_storage_paths`，清理 `db.rs` 全部 10 处 `.filter_map` 吞错；新建 `protocol.rs` 承接 URL 解析（直接传 `(u32, u32)` 尺寸）与 `ProtocolPool`/`Semaphore`；收紧 `set_config_value`（trim + 4096B 上限）与 `config::db_path()`（`PathBuf` + trim `MANGASHELF_DB`）。
- **Batch 4C（前端组件拆分与交互）**：新增集中式快捷键协调器 `composables/useHotkeys.js`（替换 `App`/`TopBar`/`Bookshelf`/`Reader` 各自 `window` 监听）；拆分出 `useShelfBatch.js`、`useReaderBookmarks.js`、`useReaderViewport.js`、`useBatchImport.js`；将 `ObjectCard` 右键 `<n-dropdown>` 上提至 `Bookshelf` 单实例；`DirectoryView` 补 120/批渐进渲染与 Enter/Space 键盘打开；`TagFields` 改单向受控；修复 `sidebar.js` 监听器清理、`TopBar` 详情页搜索切回与外清同步、`windowState.js` 6px 双击防抖。
- **Batch 4D（无障碍、主题与单测）**：`DirectorySidebar`/`TagSidebar`/`TopBar` 补语义 `<button>`/`aria-pressed`/`aria-current`；`ObjectCard` `.done-badge` 移至右下角并支持 `:focus-within` 显现操作栏；`utils.readProgressPct` 对单页返回 `100`；`theme.js` `themeOverrides.Button` 收口按钮样式覆写、视口容器改 `height: 100%`/`flex: 1`；新增 `frontend/test/utils.test.mjs`。
- **布局滚动条修复与发版**：在 `frontend/src/styles.css` 将 `#app > .n-config-provider` 纳入 `height: 100%` 传递链路，修复 `.n-config-provider` 包裹层截断高度导致的右侧滚动条消失与鼠标滚轮失效（`382c328`）；随后收口文档并同步升级三处版本号发布 `v0.2.0`。
- **验证门禁（全绿）**：Rust `cargo test --lib` **103/103** 通过、`cargo clippy --all-targets -- -D warnings` 零告警；前端 `npm test`（`api.test.mjs` 16、`naming.test.mjs` 12、`reflow.test.mjs` 13、`utils.test.mjs` 9 全 PASS）、`npm run lint`、`npm run typecheck` 与 `npm run build` 全部通过。

## 1. 当前状态

两路子代理审查（前端 Vue / 后端 Rust）共报出 **27 项缺陷 + 24 项死代码冗余**。本轮已处理：死代码全部（可安全删除的部分）、前端 5 项缺陷、后端批次 1（迁移数据安全）、页序修正。**后端批次 2–4 待做**，清单见 §5。

本轮提交（均已推送）：

| 提交 | 内容 |
|---|---|
| `455f665` refactor(ui) | 前端死代码清理 + 5 项界面缺陷修复 |
| `b67a256` fix(library) | 后端死代码/依赖/权限精简 + 批次 1 迁移数据安全 |
| `bf6347f` fix(library) | 页序自然排序 + 追加序号起点改 `MAX(sort_order)+1` |

审查起点提交是 `027760a`。

## 2. 已完成的工作

### 2.1 前端缺陷（5 项，全部逐行复核确认过）

| 严重度 | 位置 | 原问题 | 现在的处理 |
|---|---|---|---|
| P1 | `SetupGate.vue` confirm() | 后端对不可写目录返回 `Ok({ok:false})`（`commands.rs:333`），前端不判 `ok` → 只读目录被当成设置成功，重启又回到本页 | 检查 `res.ok`，失败显示 `res.error` 并中止 |
| P1 | `App.vue` + `store.js` boot() | `finally` 无条件 `ready=true`，此时 `storageRoot` 为 null → 渲染 SetupGate，`.boot-error` 永不可达，启动失败被伪装成"请先设置目录" | `bootError` 优先于 `ready` 渲染；`boot()` 开始处复位 `ready`，重试会回加载态 |
| P1 | `Bookshelf.vue` revealedSet | R-18 遮罩的解除集合只有定义和读取、从无写入，`ObjectCard` 也没有 reveal 事件 → 遮罩**永远点不开**（模糊由 `is-r18` 类控制，与 revealed 无关） | 补齐链路：遮罩 `@click.stop` emit `reveal`，书架记录会话内解除集合，模糊类改为 `isR18 && !revealed` |
| P2 | `Reader.vue` 偏好恢复 | `api.getConfig` 已解包 `ConfigResponse.value` 返回字符串，Reader 三处又取 `r.value` → 恒 undefined，双页/缩放/阅读方向永远回默认 | 直接使用返回字符串 |
| P2 | `ImportDialog.vue` addEntries | `countImages` 异常被 `catch {}` 归 0 → 与后端 `collect_images` 吞错叠加，静默产出"空对象 + 导入成功" | 记录 `count_error` 并在清单显示"读取失败：原因（已默认不勾选）" |

### 2.2 死代码清理

前端：`api.js` 零消费者导出（`TAG_CATEGORIES`/`TAG_CATEGORY_ORDER`，与 `constants.js` 双份分类定义）与 3 个空挂 wrapper；`constants.js` 的 `R18_CAT`；`EdgeResize`/`SetupGate` 恒真不可达分支（含 `bridgeOk` 与其提示块、`.hint` 样式）；`Reader` 卸载时无效的 `bookmarks=[]`；`styles.css` 中被组件 scoped 完全覆盖的重复 `.reader-stage`。

归一：`TAG_MERGE_CATS` → 复用 `CATS`；阅读进度公式抽到 `utils.js:readProgressPct`（卡片与详情侧栏共用）；侧栏 4 个几何常量收敛进 `constants.js`（原 `sidebar.js` 与 `store.js` 各写一份 180/400）；`TitleBar` 去掉与子 `WindowControls` 重复的 `syncMaximized`；`Reader.back()` 不再与 `onUnmounted` 各存一次进度、各退一次全屏。

后端：`image-webp`、`windows 0.58`（全仓无引用且与 Tauri 传递依赖重复）；`tauri-plugin-fs`/`shell` 只有 `.init()` 从未调用，连同 `capabilities/default.json` 的 `fs:*`、`shell:allow-execute`、`dialog:allow-save/message/ask/confirm` 一并移除（JS 只用 `dialog.open`，Rust 侧调用不过 ACL）；两份逐字相同的 `normalize_path` 合并为 `library_manager::normalize_path`；`.thumbcache` 常量收敛到 `config::THUMB_CACHE_DIR`；`check_writable`/`rename_series`/`delete_series` 三条前端零调用的命令链路（命令 + 注册 + service/db 层 + 相应测试断言，经确认删除）；`ObjectDetail.storage_path`、`ImageSummary.sort_order` 两个前端不读的响应字段；`get_image_count`（被 `next_sort_order` 取代）。

### 2.3 后端批次 1：迁移数据安全

1. **关闭拦截纳入迁移**：`LibraryService.migrating: AtomicBool` + RAII 守卫 `begin_migration()`（Drop 复位，panic 展开也不漏）；`lib.rs` 的 CloseRequested 读 `deletions_in_progress()==0 && !migrating` 才放行，按操作类型给不同提示文案。原实现只挡删除，迁移大库时关窗口会留下"目录已在新根、DB 仍指旧根"。
2. **COMMIT 失败也回滚**：DB 阶段改为 `inner → COMMIT → 失败则 ROLLBACK`，事务内失败/COMMIT 失败/移目录失败三条错误路径统一走新加的 `migration_failed()`（先逆序送回目录，回滚受阻才附"请手动恢复"清单）。
3. **移目录阶段不再长时间持 DB 锁**：拆成 ①短锁出计划 + checkpoint 备份（备份留锁内，否则可能缺 WAL 数据）→ ②**无锁**建根 + `fs::rename` → ③短锁单事务更新 DB → ④无锁清旧根缓存与 `.bak`。并发窗口由 `migrating` 独占位堵住：`import_directory`/`import_single_files`/`delete_object`/`apply_verify_fixes` 入口 `ensure_not_migrating()`。
   副作用：迁移期间的纯 DB 写（改名/标签/书签）不再被阻塞，但发生在 `.bak` 之后——若真要手工恢复 `.bak` 会丢这部分。原实现是全程持锁互斥。
4. **路径包含判定按组件**：`is_relative_to` 用 `strip_prefix` + 非空相对路径，`D:\Manga2` 不再被误判为在 `D:\Manga` 内（原字符串 `starts_with` 会错误拒绝合法迁移）。
5. **顺带修掉静默缺陷**：`rollback_moved_dirs` 原先在"原位被占/新位已消失"时跳过却返回空清单，等于对上层谎报回滚成功；现在两种情况都计入失败清单。

### 2.4 页序修正

1. `collect_images` 改自然排序键（数字段按数值、字符段按字符、整串兜底）：未补零命名不再排成 `1/10/2`；补零库结果与字典序等价。单文件导入的排序共用同一键。
2. 追加起点由 `COUNT(*)` 改 `MAX(sort_order)+1`（`db.next_sort_order`）：删过中间页或补登记后 `count < MAX`，新页会与已有页同号，被 `ORDER BY sort_order, filename` 的文件名兜底插到已有页**前面**。补登记的序号计数改为本对象内连续（原为跨对象累计，第二个对象起出现空洞）。
   存量库的 `sort_order` 一个都没改。

## 3. 如何验证

```bash
# 后端（当前 66 项单测全通过，clippy --all-targets 零警告）
cd src-tauri && cargo test --lib && cargo clippy --all-targets

# 前端（vite build 通过；naming 测试 ALL PASS）
cd frontend && npx vite build && node --test test/naming.test.mjs
```

注意事项：

- **不要跑 `cargo fmt`**：仓库本身不是 rustfmt-clean（`commands.rs` 等处有既有风格差异），跑了会产生大量无关 diff。
- `src-tauri/gen/schemas/*.json` 是 `tauri-build` 每次构建再生的产物，删插件/改 capabilities 后必然巨幅变动，属正常，随配置一起提交。
- 浏览器里跑 `npx vite` 只能验证渲染路径：Tauri IPC 在浏览器不可用，`boot()` 必然失败——现在（正确修复后）会显示"启动失败/重试"面板，这就是预期。R-18 遮罩解除、阅读器偏好恢复、迁移/删除的关闭拦截**都要真机 `npm run dev`（Tauri）才能验证，目前尚未在真机验证过**。
- 反向验证过新测试有效：临时把 `next_sort_order` 改回 `COUNT(*)` → `append_after_removal_continues_from_max_sort_order` 失败（实测得到 `["0.png","b.png"]`）；把补登记计数器改回跨对象累计 → `apply_verify_fixes_registers_pages_contiguously_per_object` 失败（`[0,2]`）。之后已还原。

## 4. 明确不做 / 需要产品先定

- **不重排存量 `sort_order`**。`objects.last_read_idx` 与 `bookmarks.page_idx` 都是位置索引，重排会让阅读进度和书签集体跳错页；`bookmarks` 有 `UNIQUE(object_id, page_idx)`，重映射要两阶段偏移或 DELETE+重插才不撞约束。另外追加导入是"续到末尾"语义，全局按名重排会把后补的页插回中间。实测你的库（1 对象 25 页，`IMG_*`/哈希名/中文名混合，`sort_order` 0..24 无重复，0 书签）重排是倒退。留口子方案：校验/修复向导加**单对象显式**动作"按文件名重排本书"，同事务 remap 索引。
- **不改行为**：详情页与侧栏两次 `list_bookmarks`、导入完成后两侧都刷 tags/series、`get_series` 的 `count/first_cover` 相关子查询、恒传 `None` 的进度/取消参数（仅测试在用）。前两条要去重必须提共享状态，属改行为。
- **待你判断**：`commands.rs:746 get_series_volumes` 固定传 `include_r18=true`，全局关闭 R-18 时系列侧栏仍显示 R-18 分卷——是设计还是缺陷；`tauri.conf.json:32 "csp": null` 是否需要设 CSP。
- 你原本未跟踪的 `package.json`（仓库根）与 `frontend/public/` 不属于本轮工作，我没有纳入任何提交。

## 5. 接下来的改动计划

行号以本轮提交后的代码为准。建议按批次做，每条一个提交。

### 批次 2｜一致性与数据正确性（P2，用户可直接观察到的优先）

| # | 位置 | 现状与影响 | 建议改法 |
|---|---|---|---|
| 2.1 | `commands.rs:383` `get_objects` | `q` 非空时只走 `search_objects`，`series_filter`/`tag_filters` 被整体丢弃 → 搜索框与标签/系列筛选可共存，但结果忽略筛选 | db 层新增 `search_objects_filtered(q, series, tags, include_r18)`，LIKE 与标签/系列 EXISTS 子句进同一条参数化查询（复用 `db.rs` 既有 filters 构造器）；`get_objects` 收成一个入口。<br>**✅ 已修（`ce9cc4c`）** |
| 2.2 | `commands.rs:446` `update_object` | 系列/名称/标签/封面分 4 次独立提交 → 中途失败留下"部分保存成功"，与代码注释承诺的"整单不落库"矛盾 | service 加单事务 `update_object(oid, patch)`；把 `set_series_for_object` 拆出 `fn set_series(db: &Database, ...)` 内部版本（模式同 `resolve_append_target_dir`）。<br>**✅ 已修（`ce9cc4c`）** |
| 2.3 | 导入与改名 | 服务层不校验名称（前端有校验但 IPC 可绕过），`Path::join(name)` 可含 `..`/绝对路径 → 能把图片写到库外，再配合 `delete_object(delete_files)` 删库外目录 | `import_directory`/`import_single_files`/`update_object_name` 入口统一 `validate_windows_path_name`；join 后用 `normalize_path` 组件比较断言仍在 `storage_root` 内；删除前做同一断言。<br>**部分已修（`874eb45`）**：三个入口补名称校验 + 删除前库根断言；未加 join 后的 normalize 断言（避免 8.3 短名误判） |
| 2.4 | `file_ops.rs:42` `collect_images` | `read_dir` 出错返回空 Vec（无 `Result`）→ 无权限/网络盘断开时导入继续、创建空对象、返回成功 | 改返回 `Result<Vec<String>, String>` 并上抛；`count_images` 命令同步；前端已能显示读取失败原因。<br>**✅ 已修（`ce9cc4c`）** |
| 2.5 | `db.rs:167 MIGRATE_STEPS` / `154 idx_tags_unique` | 老库（`user_version=0` 且已有 `objects`）只置版本 1 跑增量，不执行基线 DDL → 唯一索引 `idx_tags_unique` 与部分索引在历史库上缺失，重复标签留着 | 新增幂等增量步骤：先按 `(object_id,category,value)` 去重，再 `CREATE UNIQUE INDEX IF NOT EXISTS`，与版本号同事务；老库/新库两条路径都要有用例。<br>**✅ 已修（v4 迁移，`ce9cc4c`）** |

### 批次 3｜响应性与健壮性（P2）

| # | 位置 | 现状 | 建议改法 |
|---|---|---|---|
| 3.1 | `service.rs:558` `delete_object`（`601` 处删目录） | 持 DB 锁跑 `clear_cached_thumbs` + `remove_dir_all` → 大目录/机械盘时所有 DB 命令被堵住数秒 | 锁内取快照并完成行删除，`drop(db)` 后再删缓存与目录（warnings 语义不变） |
| 3.2 | `lib.rs:212` `read_file_response`；`file_ops.rs` `.thumb` 嗅探 | `std::fs::read` 整文件入内存且无大小上限；嗅探也整读 → 超大 TIFF/PNG 并发有 OOM 风险 | 先 `metadata()` 取 `Content-Length`，超阈值（如 64MB）返 413 或改分块；嗅探只读前 12 字节 |
| 3.3 | `commands.rs:350` 等查询命令 | `get_objects`/`get_object_detail`/`get_series_volumes` 仍非 `#[tauri::command(async)]`，在 IPC 主线程执行 → 与 3.1/批次 1 的持锁阶段叠加会冻结窗口（`verify_library` 已是 async） | 上述三个命令改 async |
| 3.4 | `lib.rs:67/71` | DB 初始化失败直接 `panic!`，release 是 `windows_subsystem="windows"` 无控制台 → 用户只见进程消失；且 `LibraryService::new` 在 single-instance 注册之前执行，二次启动的进程会短暂并发打开 SQLite | 改记日志 + 原生 dialog 报错（db 路径与 `.bak` 提示）后退出；把建服务挪到单实例插件之后。<br>**✅ 已修（`ce9cc4c`）** |

### 批次 4｜P3 收尾（每条局部小改）

`commands.rs:623 set_config_value` 加 key 白名单并拒绝 `storage_root`（否则 IPC 可绕过 setup/迁移直接改库根）**✅ 已修（`874eb45`）**；`thumbnail.rs:136` 缩略图 `*.tmp` 加唯一后缀，避免同缓存键并发 `rename` 竞争失败回退发原图；`file_ops.rs:87` `copy_image_keep_name` 用 `OpenOptions::create_new` 占位，消除 `exists()+copy` 的 TOCTOU 与半文件；`file_ops.rs:163` 名称长度按 `chars().count()`、过滤控制字符、覆盖 `CON .txt` 这类带空格保留名**✅ 已修（`ce9cc4c`）**；`collect_images` 增 `file_type().is_file()`（名为 `cover.jpg` 的子目录现在会被收）；`db.rs` 多处 `filter_map(\|r\| r.ok())` 改为收集错误并 `log::warn`；`find_thumb_cover` 多个 `.thumb*` 候选时排序后取首个（当前依赖 `read_dir` 顺序，封面不确定）。

## 6. 已知未覆盖

- COMMIT 真失败的回滚分支没有注入测试，只有结构上与事务内失败共用出口。
- 前端 5 项修复里，R-18 遮罩解除与阅读器偏好恢复未在真机验证（浏览器无 IPC）。
- capabilities 收紧后没跑过真机 `tauri build` 冒烟；`fs`/`shell` 已确认全仓无引用，构建与 clippy 通过。
- 自然排序只影响新导入/新追加，不影响存量。
