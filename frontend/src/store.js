import { reactive } from 'vue'
import { api, DEFAULT_IMAGE_EXTENSIONS } from './api'
import { SIDEBAR_MIN, SIDEBAR_MAX } from './constants'

// UI 偏好的 config 键
const CFG = {
  theme: 'ui_theme',
  r18: 'ui_r18',
  sort: 'ui_sort',
  density: 'ui_density',
  grouped: 'ui_shelf_grouped',
  // 侧栏：分视图记忆收起态与宽度（书架看筛选常开、详情看内容常关的习惯不同）
  sidebarShelf: 'ui_sidebar_shelf',
  sidebarDir: 'ui_sidebar_directory',
  sidebarWShelf: 'ui_sidebar_w_shelf',
  sidebarWDir: 'ui_sidebar_w_directory',
}
const DENSITIES = ['compact', 'standard', 'large']
const DEFAULT_SORT = { key: 'created_at', desc: true }

function readConfig(key) {
  return Promise.resolve(api.getConfig(key)).catch(() => null)
}

// 全局状态
export const store = reactive({
  ready: false,
  bootError: null,
  storageRoot: null,
  supportedExtensions: [...DEFAULT_IMAGE_EXTENSIONS],

  theme: 'dark',
  r18: false,
  keyword: '',
  filters: {},
  tagValues: {},

  sort: { ...DEFAULT_SORT },
  density: 'standard',
  grouped: false,

  objects: [],
  catalog: [],
  series: [],
  directoryBookmarks: [],
  directoryBookmarksObjId: null,
  directoryBookmarksLoading: false,
  directoryBookmarksError: false,
  reloadTick: 0,
  view: { name: 'shelf' }, // shelf | directory | reader

  deleting: 0,   // 正在执行中的删除任务数（顶栏提示/退出确认依据）

  ui: { import: false, library: false, sidebar: { shelf: false, directory: false } },
  sidebarW: { shelf: 228, directory: 228 },
  sidebarDragging: null,   // 拖动分隔条中的视图名：用于全局禁用宽度过渡

  reader: null,
  directory: null,
})

export async function boot() {
  store.bootError = null
  store.ready = false          // 重试时回到加载态，避免沿用上一轮的 ready 直接渲染空书架
  try {
    const st = await api.state()
    store.storageRoot = st.valid ? st.storage_root : null
    if (Array.isArray(st.supported_extensions) && st.supported_extensions.length) {
      store.supportedExtensions = st.supported_extensions
    }
    const [theme, r18, sort, density, grouped, sbShelf, sbDir, sbWShelf, sbWDir] = await Promise.all([
      readConfig(CFG.theme), readConfig(CFG.r18),
      readConfig(CFG.sort), readConfig(CFG.density), readConfig(CFG.grouped),
      readConfig(CFG.sidebarShelf), readConfig(CFG.sidebarDir),
      readConfig(CFG.sidebarWShelf), readConfig(CFG.sidebarWDir),
    ])
    if (theme === 'light' || theme === 'dark') store.theme = theme
    store.r18 = r18 === '1'
    try {
      if (sort) {
        const s = JSON.parse(sort)
        if (s && typeof s.key === 'string') store.sort = { key: s.key, desc: !!s.desc }
      }
    } catch { /* 忽略损坏的偏好值 */ }
    if (DENSITIES.includes(density)) store.density = density
    store.grouped = grouped === '1'
    store.ui.sidebar.shelf = sbShelf === '1'
    store.ui.sidebar.directory = sbDir === '1'
    const wShelf = parseInt(sbWShelf, 10)
    if (wShelf >= SIDEBAR_MIN && wShelf <= SIDEBAR_MAX) store.sidebarW.shelf = wShelf
    const wDir = parseInt(sbWDir, 10)
    if (wDir >= SIDEBAR_MIN && wDir <= SIDEBAR_MAX) store.sidebarW.directory = wDir
    if (store.storageRoot) await loadLibraryMeta()
  } catch (e) {
    store.bootError = e.message || String(e)
  } finally {
    store.ready = true
  }
}

let navGen = 0
let bmLoadGen = 0
let seriesLoadGen = 0
let catalogLoadGen = 0

export function nextNavGen() {
  return ++navGen
}

export function isCurrentNavGen(g) {
  return g === navGen
}

export async function refreshTagValues() {
  try {
    const data = await api.tagValues()
    if (data && typeof data === 'object') store.tagValues = data
  } catch { /* 保留已有标签值，避免瞬时失败清空筛选栏 */ }
}

// 图库元数据（标签值 + 系列 + 全局建议目录）：boot() 与「设置图库目录成功后」都必须加载。
// 只放在 boot() 里是不够的——走 SetupGate 重新设置目录时 boot() 不会重跑，
// 结果是筛选侧栏全空、搜索建议永不弹出（且没有任何报错）。
export async function loadLibraryMeta() {
  await Promise.all([refreshTagValues(), loadSeries(), refreshCatalog()])
}

export async function loadSeries() {
  const gen = ++seriesLoadGen
  const r18Snapshot = store.r18
  try {
    const list = await api.series(r18Snapshot)
    if (gen !== seriesLoadGen) return
    if (Array.isArray(list)) {
      store.series = list
      // 关闭 R-18 后若仍有已隐藏纯 R-18 系列停留在筛选条件中，同步剔除以免卡死在空结果状态
      if (!r18Snapshot && Array.isArray(store.filters.series) && store.filters.series.length) {
        const visibleNames = new Set(list.map(s => s.name).filter(Boolean))
        const nextSeries = store.filters.series.filter(name => visibleNames.has(name))
        if (nextSeries.length !== store.filters.series.length) {
          if (nextSeries.length) {
            store.filters = { ...store.filters, series: nextSeries }
          } else {
            const { series: _drop, ...rest } = store.filters
            store.filters = rest
          }
        }
      }
    }
  } catch { /* 保留已有系列列表，避免瞬时失败清空建议 */ }
}

export async function refreshCatalog() {
  const gen = ++catalogLoadGen
  try {
    const list = await api.objects('', store.r18, {})
    if (gen !== catalogLoadGen) return
    if (Array.isArray(list)) store.catalog = list
  } catch { /* 保留已有全局目录，避免瞬时失败清空搜索建议 */ }
}

function resetDirectoryBookmarks() {
  store.directoryBookmarks = []
  store.directoryBookmarksObjId = null
  store.directoryBookmarksLoading = false
  store.directoryBookmarksError = false
}

export async function loadDirectoryBookmarks(objId) {
  const gen = ++bmLoadGen
  if (!objId) {
    resetDirectoryBookmarks()
    return
  }
  const switching = store.directoryBookmarksObjId !== objId
  if (switching) {
    store.directoryBookmarks = []
    store.directoryBookmarksObjId = objId
    store.directoryBookmarksLoading = true
  }
  store.directoryBookmarksError = false
  try {
    const list = await api.bookmarks(objId)
    if (gen === bmLoadGen && (!store.directory?.obj?.id || store.directory.obj.id === objId)) {
      store.directoryBookmarks = Array.isArray(list) ? list : []
      store.directoryBookmarksObjId = objId
      store.directoryBookmarksLoading = false
      store.directoryBookmarksError = false
    }
  } catch (e) {
    console.warn('[详情页] 书签加载失败:', e)
    if (gen === bmLoadGen && (!store.directory?.obj?.id || store.directory.obj.id === objId)) {
      store.directoryBookmarksLoading = false
      if (switching || store.directoryBookmarks.length === 0) {
        store.directoryBookmarksError = true
      }
    }
  }
}

export async function refreshActiveView() {
  store.reloadTick++
  await loadLibraryMeta()
  if (store.view.name === 'directory' && store.directory?.obj?.id) {
    const id = store.directory.obj.id
    try {
      const detail = await api.object(id)
      if (store.view.name === 'directory' && store.directory?.obj?.id === id) {
        if (detail) {
          store.directory.obj = detail
          await loadDirectoryBookmarks(id)
        } else {
          store.directory = null
          resetDirectoryBookmarks()
          store.view = { name: 'shelf' }
        }
      }
    } catch (e) {
      if (e?.message?.includes('不存在') || e?.code === 'NOT_FOUND') {
        if (store.view.name === 'directory' && store.directory?.obj?.id === id) {
          store.directory = null
          resetDirectoryBookmarks()
          store.view = { name: 'shelf' }
        }
      }
    }
  }
}

export function toggleTheme() {
  store.theme = store.theme === 'dark' ? 'light' : 'dark'
  api.setConfig(CFG.theme, store.theme).catch(() => {})
}

export function setR18(v) {
  store.r18 = v
  api.setConfig(CFG.r18, v ? '1' : '0').catch(() => {})
  refreshCatalog()
  loadSeries()
}

export function setSort(sort) {
  store.sort = { ...sort }
  api.setConfig(CFG.sort, JSON.stringify(store.sort)).catch(() => {})
}

export function setDensity(d) {
  if (!DENSITIES.includes(d)) return
  store.density = d
  api.setConfig(CFG.density, d).catch(() => {})
}

export function setGrouped(v) {
  store.grouped = !!v
  api.setConfig(CFG.grouped, v ? '1' : '0').catch(() => {})
}

// 侧栏收起态 / 宽度：view = 'shelf' | 'directory'
export function setSidebarCollapsed(view, v) {
  store.ui.sidebar[view] = !!v
  api.setConfig(view === 'shelf' ? CFG.sidebarShelf : CFG.sidebarDir, v ? '1' : '0').catch(() => {})
}
export function setSidebarWidth(view, w) {
  w = Math.round(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, w)))
  store.sidebarW[view] = w
  api.setConfig(view === 'shelf' ? CFG.sidebarWShelf : CFG.sidebarWDir, String(w)).catch(() => {})
}
