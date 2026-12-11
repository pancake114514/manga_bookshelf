// Tauri API 封装 — 替代原 fetch /api/* 调用
// 所有后端调用通过 Tauri IPC invoke，不再走 HTTP

import { invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { ApiError, normalizeIpcError } from './errors.js'

export { ApiError, normalizeIpcError }

/** 兜底支持的图像扩展名（无前导点）；启动后以后端 get_state 下发为准 */
export const DEFAULT_IMAGE_EXTENSIONS = [
  'jpg', 'jpeg', 'png', 'bmp', 'webp', 'gif', 'tiff', 'tif',
]

/**
 * @typedef {{ storage_root: string | null, valid: boolean, supported_extensions?: string[] }} StateResponse
 * @typedef {{ ok: boolean, error?: string | null }} SimpleResult
 * @typedef {{ ok: boolean, warnings: string[] }} DeleteResult
 * @typedef {{ ok: boolean, obj_id?: string | null, success: number, failed: number }} ImportResult
 * @typedef {{ ok: boolean, moved: number, warnings: string[] }} MigrateResult
 * @typedef {{ ok: boolean, removed: number, freed_bytes: number }} PruneResult
 * @typedef {{ key: string, value: string | null }} ConfigResponse
 */

/**
 * 统一 IPC 调用入口：任何拒绝（含裸字符串或结构化 AppError）均转为 ApiError。
 * @template T
 * @param {string} cmd
 * @param {Record<string, unknown>} [args]
 * @returns {Promise<T>}
 */
async function call(cmd, args) {
  try {
    return await invoke(cmd, args)
  } catch (err) {
    throw normalizeIpcError(err)
  }
}

/** @param {string[] | undefined} extensions */
function imageFilters(extensions) {
  const list = Array.isArray(extensions) && extensions.length
    ? extensions
    : DEFAULT_IMAGE_EXTENSIONS
  return [{ name: '图片文件', extensions: list }]
}

// ── 后端调用 ──────────────────────────────────────────────────────────────

export const api = {
  // 状态 / 初始化
  /** @returns {Promise<StateResponse>} */
  state: () => call('get_state'),
  /** @param {string} path @returns {Promise<SimpleResult>} */
  setup: (path) => call('setup', { body: { path } }),
  /** @param {string} name @returns {Promise<SimpleResult>} */
  validateName: (name) => call('validate_name', { body: { name } }),

  // 对象查询
  objects: (q = '', includeR18 = false, filters = {}) =>
    call('get_objects', { q, includeR18, filters }),
  object: (id) => call('get_object_detail', { oid: id }),
  /** @param {string} id @returns {Promise<string | null>} */
  objectStoragePath: (id) => call('get_object_storage_path', { oid: id }),
  tagValues: () => call('get_tag_values'),

  // 对象变更
  /** @param {string} id @param {Record<string, unknown>} patch @returns {Promise<SimpleResult>} */
  updateObject: (id, patch) => call('update_object', { oid: id, body: patch }),
  /** @param {string} id @param {string} path @returns {Promise<SimpleResult>} */
  setCoverFromFile: (id, path) => call('set_cover_from_file', { oid: id, path }),
  /** @param {string} id @param {boolean} [deleteFiles] @returns {Promise<DeleteResult>} */
  deleteObject: (id, deleteFiles = false) =>
    call('delete_object', { oid: id, deleteFiles }),
  /** @param {string} id @param {number} idx @returns {Promise<SimpleResult>} */
  lastRead: (id, idx) => call('set_last_read', { oid: id, body: { idx } }),

  // 导入
  /** @param {Record<string, unknown>} body @returns {Promise<ImportResult>} */
  importDirectory: (body) => call('import_directory', { body }),
  /** @param {Record<string, unknown>} body @returns {Promise<ImportResult>} */
  importFiles: (body) => call('import_files', { body }),
  /** @param {string} dir @returns {Promise<number>} */
  countImages: (dir) => call('count_images', { dir }),

  // 库管理
  // 注意：请求体字段须与后端 serde 结构体字段名一致（snake_case）
  /** @param {string} newRoot @returns {Promise<MigrateResult>} */
  migrate: (newRoot) => call('migrate', { body: { new_root: newRoot } }),
  /** @returns {Promise<PruneResult>} */
  pruneThumbCache: () => call('prune_thumb_cache'),
  verifyLibrary: () => call('verify_library'),
  applyVerifyFixes: (plan) => call('apply_verify_fixes', { plan }),

  // 系统集成
  openInExplorer: (id) => call('open_in_explorer', { oid: id }),

  // 系列 / 分卷
  series: (includeR18 = false) =>
    call('get_series', { includeR18 }),
  seriesVolumes: (sid, includeR18 = false) =>
    call('get_series_volumes', { sid, includeR18 }),

  // 书签
  bookmarks: (oid) => call('list_bookmarks', { oid }),
  addBookmark: (body) => call('add_bookmark', { body }),
  removeBookmark: (id) => call('remove_bookmark', { id }),

  // 配置
  /** @param {string} key @returns {Promise<string | null>} */
  getConfig: (key) => call('get_config_value', { key }).then(
    (/** @type {ConfigResponse} */ r) => r.value,
  ),
  /** @param {string} key @param {string} value @returns {Promise<SimpleResult>} */
  setConfig: (key, value) =>
    call('set_config_value', { body: { key, value } }),
}

// ── 窗口控制 ──────────────────────────────────────────────────────────────

async function safeWin(fn, fallback = undefined) {
  try {
    return await fn()
  } catch (err) {
    console.warn('[win]', err)
    return fallback
  }
}

export const win = {
  minimize() {
    return safeWin(() => getCurrentWindow().minimize())
  },
  toggleMaximize() {
    return safeWin(async () => {
      const w = getCurrentWindow()
      if (await w.isMaximized()) {
        await w.unmaximize()
        return false
      }
      await w.maximize()
      return true
    }, false)
  },
  isMaximized() {
    return safeWin(() => getCurrentWindow().isMaximized(), false)
  },
  isFullscreen() {
    return safeWin(() => getCurrentWindow().isFullscreen(), false)
  },
  toggleFullscreen() {
    return safeWin(async () => {
      const w = getCurrentWindow()
      const isFs = await w.isFullscreen()
      await w.setFullscreen(!isFs)
      return !isFs
    }, false)
  },
  exitFullscreen() {
    return safeWin(() => getCurrentWindow().setFullscreen(false))
  },
  close() {
    return safeWin(() => getCurrentWindow().close())
  },
  // 无边框窗口拖拽 — Tauri 原生支持，只需调用 startDragging
  startDrag() {
    return safeWin(() => getCurrentWindow().startDragging())
  },
  /** @param {'North' | 'South' | 'East' | 'West' | 'NorthEast' | 'NorthWest' | 'SouthEast' | 'SouthWest'} dir */
  startResize(dir) {
    return safeWin(() => getCurrentWindow().startResizeDragging(dir))
  },
}

// ── 文件/目录选择对话框 ───────────────────────────────────────────────────

export const dialog = {
  /** @param {string} [title] @returns {Promise<string | null>} */
  async pickDir(title = '选择目录') {
    const result = await openDialog({ directory: true, title })
    return typeof result === 'string' && result ? result : null
  },
  // 多选文件夹（每选中的一个即为一个漫画文件夹，下一级直接是内容图片）
  /** @param {string} [title] @returns {Promise<string[]>} */
  async pickDirs(title = '选择文件夹') {
    const result = await openDialog({ directory: true, multiple: true, title })
    if (!result) return []
    return Array.isArray(result) ? result : [result]
  },
  /**
   * 单选图片文件（如换封面）
   * @param {string} [title]
   * @param {string[]} [extensions]
   * @param {string | null} [defaultPath]
   * @returns {Promise<string | null>}
   */
  async pickFile(title = '选择文件', extensions = undefined, defaultPath = undefined) {
    /** @type {import('@tauri-apps/plugin-dialog').OpenDialogOptions} */
    const opts = {
      multiple: false,
      title,
      filters: imageFilters(extensions),
    }
    if (typeof defaultPath === 'string' && defaultPath.trim()) {
      opts.defaultPath = defaultPath
    }
    const result = await openDialog(opts)
    return typeof result === 'string' && result ? result : null
  },
  /**
   * 多选图片文件
   * @param {string} [title]
   * @param {string[]} [extensions]
   * @returns {Promise<string[]>}
   */
  async pickFiles(title = '选择文件', extensions = undefined) {
    const result = await openDialog({
      multiple: true,
      title,
      filters: imageFilters(extensions),
    })
    if (!result) return []
    return Array.isArray(result) ? result : [result]
  },
}
