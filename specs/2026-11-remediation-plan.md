# 2026-11 前后端系统性缺陷修复与协议一致性治理计划

| 项 | 内容 |
| --- | --- |
| 规格版本 | 2026-11 第 5 版 |
| 上游规格 | [SPEC.md](../SPEC.md) |
| 任务状态 | **Phase 0 + Phase 1 + Phase 2 + Phase 3（含网格重排平滑动画与 R-18 FLIP）已提交推送（待真机冒烟）；Phase 4 待排期** |
| 代码基线 | 分支 `master` @ `d5fd36a`（已完成 Phase 0–3 + FLIP 网格重排含 R-18 切换；Schema v5；Rust 102 项单测；前端 ESLint + `checkJs` + 3 个测试套件） |
| 已完成范围 | **Phase 0 + Phase 1 + Phase 2 + Phase 3（相对路径演进、跨盘迁移、SQL 下推、网格重排动画与 R-18 FLIP）—— ✅ 已合入 `master`** |

---

## 1. 已锁定的设计决策（用户确认）

以下 4 项关键决策已在规划阶段锁定，执行期不得自行更改方向：

| # | 决策项 | 已确认方案 | 适用阶段 |
| --- | --- | --- | --- |
| D-1 | **换封面机制** | 新增 `set_cover_from_file(oid, source_path)`，校验扩展名 + 12 字节魔数 + 大小上限后复制到对象目录为托管封面 `.cover_<8位uuid>.<ext>`（既跳过正文又能走 `COVER_THUMB_SIZE` 缩略图管线并自动刷新 `?v=`，同时清理旧 `.cover_*`）并更新 DB；`update_object` 拒绝库外 `cover_image`；`mangashelf://` 强制 `storage_root` 包含断言，缩略图失败对非图片返回 `415` 禁止原样吐出。前端 `Bookshelf.changeCover` 改用单选 `dialog.pickFile()` 调用新命令。 | Phase 1 ✅ |
| D-2 | **DB 路径存储模型** | 通过 Schema v5（执行前自动 `checkpoint` + `.bak-v4` 备份，且拒绝 `user_version > LATEST`）将 `objects.storage_path`、`images.filepath`、`objects.cover_image` 改造为**相对 `storage_root` 的相对路径**；同步实现跨盘迁移（`fs::rename` 遇跨设备错误回退「递归复制 + 校验 → DB 提交 → 删源目录」）。 | Phase 3 |
| D-3 | **关闭 R-18 时系列侧栏表现** | 与书架口径一致，**隐藏 R-18 分卷**：`get_series_volumes` 接收 `include_r18: Option<bool>`（默认 `false`），前端 `DirectorySidebar` 传入 `store.r18`。 | Phase 2 |
| D-4 | **前后端协议强校验工具** | 采用**轻量方案**：Rust IPC serde 契约单测 + 前端 `eslint` / `eslint-plugin-vue` + JSDoc `checkJs` + `npm test`。 | Phase 0 |

---

## 2. 跨端协议一致性治理机制（5 条硬规则）

历史缺陷（如 `e.message === undefined`、`emptyIds` 口径分裂、R-18 展示不一致、`filters` 二次 JSON 序列化、`cover_image` 越权）的共因是**双端各自手写规则、缺乏单一事实源与自动化门禁**。全阶段改造强制遵守：

| 规则 | 规范内容 | 落地位置 |
| --- | --- | --- |
| **1. 单一事实源（Rust DTO 为准）** | 集中定义 IPC DTO（逐步取消直接暴露 `SeriesRow`/`BookmarkRow` 等 DB 结构体）；支持的图片扩展名、名称校验、空对象判定、R-18 过滤等业务规则**只在后端实现**，前端仅消费结果。 | `src-tauri/src/commands.rs`、`config.rs`、`service.rs` |
| **2. 统一错误契约（`AppError` ↔ `ApiError`）** | 后端业务/系统失败统一返回 `AppError { code, message }`（仅 `validate_name`/`setup` 等显式状态接口按契约返回状态结构体）；前端 `api.js` 收口 `call(cmd, args)` 包装器，将所有 reject 标准化为 `ApiError extends Error`（含 `.code` / `.message`）。 | `src-tauri/src/error.rs`（新建）、`frontend/src/api.js` |
| **3. 协议变更同提交原子交付** | 任何命令签名、参数大小写、响应字段增删，必须在**同一提交**内同步完成：`Rust command/DTO` → `api.js` → `Vue 调用方` → `契约单测` → [接口清单](../docs/technical/接口清单.md)。 | Git 单提交门禁 |
| **4. 双向自动化契约门禁** | ① Rust 侧补 IPC serde 契约单测（锁定 JSON 字段名、三态 `opt_opt`、`AppError` 结构）；<br>② 前端引入 `eslint` + `eslint-plugin-vue` + JSDoc `checkJs` + `npm test`，在构建前拦住未用变量（如 `seq`）、`v-for` ref 数组、未捕获 Promise 与非法参数。 | `commands.rs`、`frontend/package.json` |
| **5. `mangashelf://` 响应状态码规范** | `200`（带 `Content-Type` + `X-Content-Type-Options: nosniff` + `Cache-Control`）、`403`（路径越出库根）、`404`（对象/图片/文件不存在）、`413`（超体积上限）、`415`（非图片格式拒绝输出）。 | `src-tauri/src/lib.rs` |

---

## 3. 全景修复路线图（Phase 0 → Phase 4）

本计划覆盖最新全量代码审查发现的全部缺陷：**后端 4 Critical / 9 High / 10 Medium / 5 Low** 与 **前端 4 Critical / 12 High / 15 Medium / 7 Low**。

```mermaid
flowchart LR
    P0["Phase 0\n协议契约基线\n与静态防线"] --> P1["Phase 1\nP0 安全边界\n与阻断缺陷"]
    P1 --> P2["Phase 2\n并发 I/O 解耦\n与前后端竞态"]
    P2 --> P3["Phase 3\n相对路径演进\n跨盘迁移与查询扩展"]
    P3 --> P4["Phase 4\n架构解耦/组件拆分\n与无障碍收尾"]
```

| 阶段 | 核心目标 | 覆盖缺陷摘要 | 依赖关系 |
| --- | --- | --- | --- |
| **Phase 0** | 搭起统一错误契约与前后端静态/单测防线 | 前端 C-1（`e.message` 断层）、M-11 边界（`EdgeResize` 走 `api.js`）、L-7（缺 ESLint/test 脚本）；后端错误结构底座与扩展名下发 | 无前置依赖，优先落地 |
| **Phase 1** | 清零安全漏洞、静默数据损坏与阻断级 UI Bug | 后端 C-1（任意读）、C-4（checkpoint/OR IGNORE/幽灵追加）、H-1（僵尸事务）、H-2（信号量死锁）、H-6（删目录 Fail-Open）、H-7（`csp: null`）、M-4（非 RAII 计数/关窗缺口）、M-10（资源管理器边界）；前端 C-2（`v-for` ref 崩溃）、C-3（`EdgeResize` 挡滚动条与关闭按钮）、C-4（批量 R-18 丢弃）、M-7 部分、M-11 部分 | 依赖 Phase 0 的 `AppError`/`ApiError` 与静态检查 |
| **Phase 2** | 消除慢盘持锁卡顿、前后端并发竞态与规则漂移 | 后端 H-3（无限开线程+多次锁 DB）、H-4（锁内慢 IO+16 同步命令）、H-5（迁移期写/读竞态）、H-9（读写 OOM 上限）、M-1（导入三段竞态）、M-5（`.tmp`/TOCTOU）、L-4（`get_series_volumes` 固定 `true`）；前端 H-1~H-12、M-2、M-8、M-10 部分 | 依赖 Phase 1 安全边界就位 |
| **Phase 3** | 解决跨盘迁移、相对路径存储、32k 崩溃与查询扩展性 | 后端 C-2（跨盘迁移）、C-3（绝对路径/`\\?\`/`map_path`）、H-8（`IN` 32k 限制/缺联合索引/无分页）、M-2（`storage_path_taken` 锁内 `canonicalize`）、M-3（N+1）、M-6（Windows 大小写校验与缓存键）、M-9（前向版本拦截/迁移前备份/DB 约束）、L-1/L-2；前端 M-14（去掉 `filters` JSON 字符串化） | 依赖 Phase 2 锁边界清晰 |
| **Phase 4** | 模块分层解耦、组件拆分、快捷键协调与无障碍 | 后端 M-7（打破 `service`↔`library_manager` 循环依赖、私有化 `db.conn`、抽离协议模块）、M-8（清 12 处 `.filter_map(ok)`）、L-3/L-4(部分)/L-5；前端 M-1、M-3~M-6、M-9、M-12、M-13、M-15、L-1~L-7 | 架构收尾阶段 |

---

## 4. Phase 0 + Phase 1 文件级可执行变更清单（待批准）

### 4.1 Phase 0：协议契约基线与工程防线

#### 后端清单

| 文件 | 改动内容 | 协议/契约影响 |
| --- | --- | --- |
| `src-tauri/src/error.rs`（新建） | 定义 `ErrorCode` 枚举（`Validation`、`NotFound`、`Conflict`、`PermissionDenied`、`Migrating`、`Io`、`Database`、`Internal`）与 `AppError { pub code: ErrorCode, pub message: String }`（实现 `Serialize`、`Display`、`From<String>` 兼容平滑迁移）。 | 确立结构化错误序列化格式 `{ "code": "...", "message": "..." }` |
| `src-tauri/src/config.rs` | 导出 `pub fn supported_extensions() -> Vec<&'static str>`（从 `SUPPORTED_FORMATS` 派生，去掉前导点供文件选择器与前端共用）。 | 为 `get_state` 提供单一格式事实源 |
| `src-tauri/src/commands.rs` | ① `StateResponse` 增加 `pub supported_extensions: Vec<String>`；<br>② 引入 `AppError` 供 Phase 1 起新改/修复的命令使用（Phase 0 保持已有签名兼容，Phase 1/4 逐步全量切换）；<br>③ 新增 `#[cfg(test)]` IPC 契约测试：验证 `StateResponse`、`AppError`、`ObjectPatch` 三态、snake_case 请求体序列化。 | `get_state` 响应向后兼容新增 `supported_extensions` 字段 |
| `src-tauri/src/lib.rs` | 注册 `mod error;`。 | 无 |

#### 前端清单

| 文件 | 改动内容 | 协议/契约影响 |
| --- | --- | --- |
| [frontend/src/api.js](file:///h:/VsCode/manga_bookshelf/frontend/src/api.js) | ① 定义 `export class ApiError extends Error { constructor(message, code = 'INTERNAL') ... }` 与统一 `call(cmd, args)` 包装器：兼容 Tauri 抛出的 `string` 与结构化 `{ code, message }` 对象，全部转为 `ApiError`；<br>② 所有 `api.*` 改经 `call()`；`dialog.pickFiles(title, extensions)` 支持传入 `store.supportedExtensions`（带内置兜底）；新增 `dialog.pickFile(title, extensions)`（`multiple: false`）与 `win.startResize(dir)`；<br>③ 为 `win.*` 非致命窗口操作补充 `.catch` 或显式返回错误日志策略，避免未捕获 Promise 拒绝。 | 彻底解决前端 8 处 `e.message === undefined` 问题 |
| [frontend/src/store.js](file:///h:/VsCode/manga_bookshelf/frontend/src/store.js) | `store` 增加 `supportedExtensions: ['jpg', 'jpeg', 'png', 'bmp', 'webp', 'gif', 'tiff', 'tif']`，`boot()` 时若 `st.supported_extensions?.length` 则同步覆盖。 | 消费后端统一下发格式表 |
| [frontend/src/components/EdgeResize.vue](file:///h:/VsCode/manga_bookshelf/frontend/src/components/EdgeResize.vue) | 移除直接导入 `@tauri-apps/api/window`，改调 `api.js` 的 `win.startResize(DIRECTIONS[dir])`。 | 收口 Tauri API 访问边界 |
| `frontend/package.json`、`eslint.config.*`、`jsconfig.json`、`frontend/test/api.test.mjs` | 新增 `test`（跑 `naming.test.mjs` + `api.test.mjs`）与 `lint`/`typecheck` 脚本；启用 `eslint` + `eslint-plugin-vue`（拦截 `no-unused-vars`、`vue/no-ref-as-operand` 等）与 JSDoc `checkJs`；单测覆盖 `ApiError` 对字符串/`{code,message}`/Error 三态转换。 | 建立前端自动化防线 |

---

### 4.2 Phase 1：P0 安全边界、数据完整性与阻断级 UI 修复

#### 后端清单

| 文件 | 改动内容 | 对应缺陷 |
| --- | --- | --- |
| [src-tauri/src/file_ops.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/file_ops.rs) | 提升 `sniff_image_format`（支持判断 jpeg/png/gif/bmp/webp/tiff，仅读前 12 字节）为 `pub(crate)`，供封面导入与 `.thumb` 嗅探共用；补充超文件大小阈值检查辅助函数。 | C-1（封面校验）、L-2 部分 |
| [src-tauri/src/service.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/service.rs) | ① 新增 `set_cover_from_file(&self, obj_id: &str, source_path: &str) -> Result<(), AppError>`：`ensure_not_migrating()` → 校验源文件存在、大小 ≤ 阈值（如 64MB）、扩展名受支持且前 12 字节魔数匹配 → 删旧 `.thumb*` 封面（如为本次替代）并复制到对象目录为 `.thumb.<ext>` → 更新 `objects.cover_image`；失败不留半成品；<br>② `update_object` 若传入 `cover_image`：校验其必须位于对象 `storage_path`（且在 `storage_root`）内且为受支持图片文件，否则拒绝；<br>③ `apply_series`：当 `series_name` 解析为空/`None` 时强制将 `volume` 置 `None`，杜绝孤儿卷号；<br>④ `delete_object`：改为**严格 Fail-Closed**——在服务层自 DB 读取权威 `storage_root`（不再接受/回退 `sp.parent()`），仅当 `is_relative_to(sp, root)` 为 `true` 且 `!storage_path_taken(...)` 时才允许 `fs::remove_dir_all`；<br>⑤ `resolve_append_target_dir`：当 `db.get_object_opt(obj_id)?` 为 `None` 时立刻返回 `Err("对象不存在")`，禁止建 `"unnamed"` 目录；<br>⑥ 统一 `ActiveJobGuard` 计数（替换 `commands::DELETING_COUNT`）。 | 后端 C-1、C-4、H-6、M-4、前端 M-7 |
| [src-tauri/src/commands.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/commands.rs) | ① 新增 `#[tauri::command(async)] pub fn set_cover_from_file(svc: State<'_, LibraryService>, oid: String, path: String) -> Result<SimpleResult, AppError>`；<br>② `open_in_explorer` 增加 `storage_root` 包含断言（`is_relative_to`），并在 Windows 剥离 `\\?\` 前缀后传入 `reveal_item_in_dir`；<br>③ 协议解析 `resolve_image_url` 增加 `storage_root` 与结果路径比对前置信息（或交由 `lib.rs` 统验）。 | 后端 C-1、M-10 |
| [src-tauri/src/lib.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/lib.rs) | ① 注册 `commands::set_cover_from_file`；<br>② `mangashelf://` handler：读取文件前再次校验 `is_relative_to(&path, &root)`（不满足返 **403**）；对非支持图片扩展名或校验失败的缩略图请求返回 **415**，**严禁回退 `read_file_response(&path)` 吐出任意原文件**；<br>③ `read_file_response` 添加 `X-Content-Type-Options: nosniff`；<br>④ `Semaphore` 改为返回 RAII `SemaphorePermit<'_>`（`Drop` 自动归还，锁使用毒锁恢复）；<br>⑤ `CloseRequested` 使用服务层统一活动任务计数（纳入删除、迁移、导入、校验修复）并加 `AtomicBool` 防重复叠弹确认框。 | 后端 C-1、H-2、H-7、M-4 |
| [src-tauri/tauri.conf.json](file:///h:/VsCode/manga_bookshelf/src-tauri/tauri.conf.json) | 配置收紧后的 CSP：`default-src 'self'; img-src 'self' http://mangashelf.localhost mangashelf: asset: data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; object-src 'none'; base-uri 'self'`（实机验证 Vite 开发模式与 Naive UI 内联样式兼容性）。 | 后端 H-7 |
| [src-tauri/src/db.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/db.rs) | ① `Database::checkpoint` 读取 `(busy, log, checkpointed): (i64, i64, i64)`，任一异常（`busy != 0 || log != checkpointed`）返回 `Err`；<br>② `Database::add_image` 将 `INSERT OR IGNORE` 改为 `INSERT ... ON CONFLICT(id) DO NOTHING`，使 `FOREIGN KEY` 违例必抛错触发回滚。 | 后端 C-4 |
| [src-tauri/src/library_manager.rs](file:///h:/VsCode/manga_bookshelf/src-tauri/src/library_manager.rs) | `migrate_library` 阶段 ③ 改用 `db.conn.unchecked_transaction()`（RAII 自动回滚）；并在服务层毒锁恢复辅助函数中检测 `!conn.is_autocommit()` 时先执行 `ROLLBACK`。 | 后端 H-1 |

#### 前端清单

| 文件 | 改动内容 | 对应缺陷 |
| --- | --- | --- |
| [frontend/src/api.js](file:///h:/VsCode/manga_bookshelf/frontend/src/api.js) | 新增 `api.setCoverFromFile: (id, path) => call('set_cover_from_file', { oid: id, path })`；保留 `dialog.pickFile` 单选接口。 | D-1 协议协同 |
| [frontend/src/components/EditDialog.vue](file:///h:/VsCode/manga_bookshelf/frontend/src/components/EditDialog.vue) | ① 修复 `v-for` 内 `ref="editInput"` / `ref="addInput"` 返回数组崩溃：改用函数式 `:ref`（或拆单类目组件）确保聚焦单实例；<br>② `suggestions(cat)` 根据当前输入文本（新增 `inputVals[cat]` / 编辑 `editing.value`）实时过滤；<br>③ 无系列（`!seriesName?.trim()`）时禁用并清空 `volume` 输入框；<br>④ `saving` 为真期间禁止关闭模态框（`:mask-closable="!saving" :closable="!saving" :close-on-esc="!saving"`）；<br>⑤ 检查 `save()` 错误提示使用 `e.message`（现由 `ApiError` 保证非空）。 | 前端 C-2、H-9 部分、M-7 |
| [frontend/src/components/EdgeResize.vue](file:///h:/VsCode/manga_bookshelf/frontend/src/components/EdgeResize.vue) | 引入 `maximized` 状态（以及传入/读取全屏状态），在最大化或全屏时 `v-if` 隐藏热区；缩小东/西/南/北热区宽度到 `4px` 并为右侧滚动条让位、角区尺寸收窄至 `6×6px` 且置于窗口控制按钮层级之下，不再吞掉关闭按钮右上角与滚动条。 | 前端 C-3 |
| [frontend/src/components/TagFields.vue](file:///h:/VsCode/manga_bookshelf/frontend/src/components/TagFields.vue)、[frontend/src/components/Bookshelf.vue](file:///h:/VsCode/manga_bookshelf/frontend/src/components/Bookshelf.vue) | ① `TagFields` 支持 `r18Mode: 'bool' | 'tri' | 'hidden'`；批量打标弹窗传 `tri`（不修改 / 设为 R-18 / 取消 R-18）或显式三态选择器，`runBatchTag` 按所选值同步写入 `tags.r18`；<br>② `Bookshelf.changeCover` 改用单选 `fileDialog.pickFile('选择封面图片')` 并调用 `api.setCoverFromFile(obj.id, path)`；<br>③ 确认 `Bookshelf`、`ImportDialog`、`LibraryDialog`、`SetupGate` 共 8 处 `catch` 全部正确展示 `e.message`。 | 前端 C-1、C-4、M-11 |

---

## 5. Phase 2 – Phase 4 概要规划

### Phase 2：并发 I/O 解耦、状态流统一与竞态消除 —— ✅ 已完成
- **后端**：
  - 将 `delete_object`、`apply_verify_fixes` 补登记循环、`migrate_library` 阶段 ① 备份复制等全部慢盘 I/O 移出 `svc.db.lock()`；
  - 将 16 个同步命令改为 `#[tauri::command(async)]` 并设置 `PRAGMA busy_timeout = 5000`；
  - 协议层以有界线程池替换无上限 `std::thread::spawn`，`LibraryService` 内用 `RwLock` 缓存 `storage_root`，新增轻量 `get_cover_info(oid)`，对相同缓存键加 singleflight；
  - `read_file_response` 加大小上限（超限返 `413`），`ImageReader` 配置 `image::Limits` 与零宽高防除零；
  - 缩略图唯一 `.tmp` 后缀、`copy_image_keep_name` 用 `OpenOptions::create_new`、迁移期 `check_writable` 用唯一探针名；
  - `import_directory` / `import_single_files` 阶段 ③ 合并为单事务并事务内重算 `next_sort_order`，`rollback_import` best-effort 不吞原错；
  - `update_object`/`setup` 补 `ensure_not_migrating()`，迁移阶段 ② 排空/拒绝在途协议读；
  - 按决策 D-3：`get_series_volumes(sid, include_r18)` 默认 `false`；按后端单一事实源：`VerifyReport.abnormal[]` 新增 `effectively_empty: bool`。
- **前端**：
  - `store.js` 拆分书架查询集与全库目录，提供显式视图导航与 `refreshActiveView()`；详情页响应 `reloadTick`，退出阅读器前 `await api.lastRead()` 并同步 `directory.obj`；
  - 补齐 `Bookshelf.silentReload`、`openDir`/`openReader`/`openVol`、`DirectoryView.loadBookmarks`（并与侧栏合并请求）、`EditDialog.onSeriesChange`、`ImportDialog` 扫描与批量运行代际/取消守卫，关闭重置 `LibraryDialog` 且互斥维护操作；
  - 区分书架「加载失败（可重试）/ 筛选 0 匹配 / 空库」三态，清理 `tagValues`/`series` 失败覆盖；
  - 修复 `Reader` 单双页双加载器同跑、预加载无去重、书签双击重复项、裂图兜底、封面页码 `1-2 / N`、双页副页书签高亮、自由缩放双击误翻页、`@pointercancel` 与工具栏自动隐藏；
  - 修复书架离场等待上限（补 `420ms` 封顶）与高分屏渐进渲染死角（改 `IntersectionObserver` 并分离分组排序与渲染切片）。

### Phase 3：相对路径演进（Schema v5）、跨盘迁移与查询扩展性（+ 自适应网格 FLIP 平滑重排）—— ✅ 已完成
- **Schema v5 迁移安全**：`Database::migrate` 拒绝 `current > LATEST_SCHEMA_VERSION`；任何增量迁移前自动执行 `checkpoint()` + 复制 `library.db.bak-v{current}`。
- **相对路径存储（决策 D-2）**：
  - Schema v5 将 `objects.storage_path`（存相对库根目录名）、`images.filepath`（相对 `storage_root`）、`objects.cover_image`（相对 `storage_root`）批量重写为相对路径；服务层读写路径统一通过 `storage_root` 解析为物理路径；剥离历史遗留 `\\?\` 前缀，库外路径留存兼容/警告语义。
  - 迁移器支持跨盘：`fs::rename` 遇跨设备错误改走「目标盘递归复制 + 数量/字节校验 → DB 提交 → 删除源目录」，并重写 `map_path` 为组件级（不再小写化破坏文件名）。
- **扩展性与查询下推**：
  - 新增 `idx_images_object_order(object_id, sort_order, filename)`、`idx_objects_series_vol(series_id, volume, created_at)`、`UNIQUE(series_id, volume) WHERE series_id IS NOT NULL AND volume IS NOT NULL`、`UNIQUE(object_id, filename)`、`CHECK(last_read_idx >= 0)`；
  - `include_r18`/标签/系列筛选下推 SQL `EXISTS`；`assemble_objects` 对 `IN (?)` 按 500 分块；消除 `verify_library` / `prepare_library_migration` / `get_object_detail` / `get_tag_values` N+1；`storage_path_taken` 改用 DB 索引+词法查找；
  - Windows `verify_library`/`apply_verify_fixes` 文件名按大小写不敏感比对，`thumbnail::thumb_prefix` 对词法规范化路径哈希；补 `collect_images` 的 `is_file()` 与 `find_thumb_cover` 的排序确定性；
  - 协议清理：`get_objects` 的 `filters` 去掉 JSON 字符串二次序列化，直接接收 `Option<HashMap<String, Vec<String>>>`。
- **前端网格重排平滑动画（需求追加）**：新增纯计算模块 `reflow.js`（及 `reflow.test.mjs`）与 `useGridReflow.js`（`ResizeObserver` + WAAPI 合成层 FLIP 动画），接入 `Bookshelf.vue`（书架卡片/分组头随窗口或侧栏缩放、密度切换、分组折叠与 **R-18 显隐切换** 丝滑移动；R-18 切换保留当前 `renderCount` 预算并对新显现卡片叠加同曲线纯 `opacity` 淡入，不再触发整批右出左入）及 `DirectoryView.vue`（缩略图网格重排）。

### Phase 4：架构解耦、组件模块化、CI 收口与无障碍收尾（待排期）

剩余待做项按风险与依赖拆为 4 个可执行批次（建议按 `4A → 4B → 4C → 4D` 顺序推进）：

#### Batch 4A：CI 门禁与依赖收口（低风险、优先）
| 目标文件 | 规划改动 |
| --- | --- |
| `.github/workflows/ci.yml` | 在 `build-test` 中补入前端 `npm test`、`npm run lint`、`npm run typecheck`，闭合当前 CI 只跑 `vite build` 的静态与单测缺口。 |
| `src-tauri/Cargo.toml` | 将 `tauri-plugin-single-instance` 从 `2.0.0-rc.5` 升级至稳定版 `2`（同步更新 `Cargo.lock`）。 |
| `frontend/src/main.js` | 全局屏蔽右键与调试快捷键改为按 `import.meta.env.DEV` 放开 F12 / DevTools，方便本地排障同时保留发布态安全边界。 |

#### Batch 4B：后端分层解耦与错误/协议收口
| 目标文件 | 规划改动 |
| --- | --- |
| `src-tauri/src/path_utils.rs`（新建）、`service.rs`（2,641 行）、`library_manager.rs`（895 行） | 抽离纯路径规整/相对路径转换工具函数（`strip_win_verbatim`、`normalize_path`、`normalize_lexical_key`、`is_relative_to`、`to_stored_rel_path`、`resolve_stored_path` 等），彻底打破 `service` ↔ `library_manager` 的循环依赖。 |
| `src-tauri/src/db.rs`（1,694 行） | 私有化 `Database::conn`（移除 `pub`）并统一暴露 `Database::transaction(...)`；清理 `db.rs` 剩余 10 处 `.filter_map(Result::ok)` 与隐式 `.unwrap_or`，避免静默吞错。 |
| `src-tauri/src/protocol.rs`（新建）、`commands.rs`（1,046 行）、`lib.rs` | 将 `mangashelf://` URL 解析、缩略图参数解码与单飞分发迁出 `commands.rs`（直接传递 `(u32, u32)` 尺寸元组），保持 `commands.rs` 纯做 IPC 适配；修复 `set_config_value` 对配置值的 trim 与长度上限校验及 `config::db_path()` 约束。 |
| `src-tauri/src/commands.rs`、`error.rs` | 剩余仅返回 `Result<_, String>` 的写/查询命令逐步收敛为结构化 `AppError`，集中定义 IPC DTO，不再直接暴露内部 DB 行结构体。 |

#### Batch 4C：前端大组件模块化与交互细修
| 目标文件 | 规划改动 |
| --- | --- |
| `frontend/src/components/Reader.vue`（771 行） | 按职责拆出自由缩放/平移、双页对齐、进度条拖拽与预载/书签 composable，降低单文件状态耦合。 |
| `frontend/src/components/Bookshelf.vue`（713 行）、`ObjectCard.vue`（192 行） | 拆出筛选/分组、多选批处理与卡片操作 composable；将 `ObjectCard.vue` 的 `n-dropdown` 右键菜单上提为 `Bookshelf.vue` 单实例共享，减少每卡独立浮层开销。 |
| `frontend/src/components/ImportDialog.vue`（431 行） | 拆出批量队列扫描/执行逻辑，收窄弹窗组件体积。 |
| `frontend/src/components/DirectoryView.vue`（186 行）、`TagFields.vue`（71 行） | 为 `DirectoryView.vue` 补齐大目录渐进渲染与缩略图键盘打开（Enter/Space）；简化 `TagFields.vue` 外层 + 5 类目双向 `watch` 回流逻辑。 |
| `frontend/src/composables/useHotkeys.js`（新建）、`sidebar.js`、`TopBar.vue`、`windowState.js` | 引入集中式快捷键与弹窗栈协调器（避免阅读器/书架/弹窗 Esc 冲突）；修复 `sidebar.js` 监听器清理、`TopBar.vue` 在详情页发起搜索自动切回书架、`windowState.js` 拖拽 vs 双击距离判定。 |

#### Batch 4D：无障碍、样式收口与组件测试
| 目标文件 | 规划改动 |
| --- | --- |
| `DirectorySidebar.vue`、`TopBar.vue`、`DirectoryView.vue`、`ObjectCard.vue` | 书签行、搜索建议项、详情缩略图改用语义 `<button>`/`aria-label`/`:focus-within` 并补全 ARIA 角色；修正 `ObjectCard.vue` 徽标重叠与单页阅读进度展示细节。 |
| `frontend/src/theme.js`、`styles.css`、`App.vue` | 将 `.app-shell .n-button` 等覆写规则迁入 Naive UI `themeOverrides`；视口容器从 `100vh` 收口为 `flex: 1`。 |
| `frontend/test/*` | 补充关键交互/组件层单元测试，配合 `4A` 接入 CI。 |

---

## 6. 验收门禁（DoD）与真机冒烟清单

每阶段合入前均须满足：
1. **后端门禁**：`cd src-tauri && cargo test --lib` 全绿（含每阶段新增的回归测试与 IPC 契约测试）+ `cargo clippy --all-targets -- -D warnings` 零警告（不跑 `cargo fmt`）。
2. **前端门禁**：`cd frontend && npm test && npm run lint && npm run typecheck && npx vite build` 全绿。
3. **文档门禁**：同步更新 [接口清单](../docs/technical/接口清单.md)、[数据模型](../docs/technical/数据模型.md)、[架构与模块](../docs/technical/架构与模块.md)、[前端结构](../docs/technical/前端结构.md)、[质量与构建](../docs/technical/质量与构建.md) 与 [handoff.md](../handoff.md)。
4. **真机冒烟（`node dev.mjs` / Tauri 实机）**：
   - **Phase 1**：换外部封面（验证拷入对象目录为 `.cover_<8位uuid>.<ext>` 且即时刷新）、CSP 下界面样式与图片协议正常、导入/迁移/setup 报错弹窗可见文案、编辑弹窗 `+` 与双击标签不报错、窗口右侧滚动条与最大化右上角关闭按钮可用、批量 R-18 生效。
   - **Phase 2**：快速翻页/切卷/筛选无错图与卡死、导入/删除/迁移/修复途中关窗拦截生效、详情页内追加导入/修复即时刷新、关闭 R-18 时系列侧栏隐藏 R-18 分卷。
   - **Phase 3**：跨盘（如 `C:` → `D:`）迁移及模拟失败回滚、老库升级 v5 自动 `.bak-v4` 备份与相对路径验证、盘符变更场景容错、Windows 大小写差异文件校验不重复登记。
   - **网格重排与 R-18 FLIP**：拖动窗口边框/切换侧栏折叠或拖宽/切换卡片密度/折叠系列分组时，卡片与分组头平滑移动；在平铺和系列分组视图下开关 R-18（含快速连点与向下滚动后切换），保留卡片平滑重排、新增 R-18 卡片纯淡入、`renderCount` 不跳回顶部，且开启系统 `prefers-reduced-motion` 后动画正常跳过。
