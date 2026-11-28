<template>
  <main class="reader" :class="{ idle: !chromeVisible }" @wheel="onWheel" @mousemove="pokeChrome">
    <!-- 顶栏与主界面等高，整条均可拖动（系统原生拖动），交互控件以 mousedown.stop 排除 -->
    <div class="top" @mousedown="barMouseDown" @mouseenter="onChromeEnter" @mouseleave="onChromeLeave">
      <!-- 左区：返回 + 对象名 + 书签 -->
      <div class="left">
        <n-button size="small" @mousedown.stop @click="back"><IconBack :size="14" /> 返回</n-button>
        <span class="obj-title">{{ reader.obj.name }}</span>
        <n-button size="small" @mousedown.stop
                  :type="currentBookmark ? 'primary' : 'default'" :secondary="!currentBookmark"
                  :title="currentBookmark ? '移除书签（B）' : '添加书签（B）'"
                  @click="toggleBookmark"><IconBookmark :size="14" /></n-button>
        <n-popover trigger="click" placement="bottom-start" :width="340" :show-arrow="false"
                   @update:show="onBmPopoverChange">
          <template #trigger>
            <n-button size="small" @mousedown.stop title="书签列表">书签</n-button>
          </template>
          <div class="bm-panel">
            <div v-if="!bookmarks.length" class="bm-empty">暂无书签</div>
            <div v-for="b in bookmarks" :key="b.id" class="bm-row" @click="goTo(b.page_idx)">
              <span class="bm-page">第 {{ b.page_idx + 1 }} 页</span>
              <span class="bm-fname">{{ reader.images[b.page_idx]?.filename || '' }}</span>
              <template v-if="editingId === b.id">
                <n-input v-model:value="editNote" size="tiny" :maxlength="200" placeholder="输入备注（回车保存）"
                         @click.stop @keydown.enter.prevent="saveEdit(b)"
                         @keydown.esc="cancelEdit" autofocus />
                <n-button size="tiny" quaternary type="primary" @click.stop="saveEdit(b)" title="保存">确定</n-button>
              </template>
              <template v-else>
                <span class="bm-note" :class="{ placeholder: !b.note }">{{ b.note || '无备注' }}</span>
                <n-button size="tiny" quaternary @click.stop="startEdit(b)" title="编辑备注"><IconEdit :size="12" /></n-button>
              </template>
              <n-button size="tiny" quaternary @click.stop="removeBm(b)" title="删除书签"><IconTrash :size="12" /></n-button>
            </div>
          </div>
        </n-popover>
      </div>
      <!-- 中区：缩放/方向/双页/全屏，随左右等宽区天然居中 -->
      <div class="center">
        <n-button-group size="small" @mousedown.stop>
          <n-button :type="zoom === 'fit' ? 'primary' : 'default'" :secondary="zoom !== 'fit'" @click="setZoom('fit')">适应页面</n-button>
          <n-button :type="zoom === 'width' ? 'primary' : 'default'" :secondary="zoom !== 'width'" @click="setZoom('width')">适应宽度</n-button>
          <n-button :type="zoom === 'original' ? 'primary' : 'default'" :secondary="zoom !== 'original'" @click="setZoom('original')">原始</n-button>
        </n-button-group>
        <!-- 自由缩放（Ctrl+滚轮）时的当前倍率，点击恢复「适应页面」 -->
        <n-button v-if="zoom === 'free'" size="small" @mousedown.stop title="点击恢复「适应页面」（或双击页面）"
                  @click="setZoom('fit')">{{ zoomPct }}%</n-button>
        <n-button size="small" @mousedown.stop :type="rtl ? 'primary' : 'default'" :secondary="!rtl"
                  :title="rtl ? '阅读方向：右→左（日漫）' : '阅读方向：左→右'"
                  @click="toggleDir">{{ rtl ? '右→左' : '左→右' }}</n-button>
        <n-button size="small" @mousedown.stop :type="double ? 'primary' : 'default'" :secondary="!double"
                  :title="double ? '退出双页对开' : '双页对开（快捷键 D）'" @click="toggleDouble">
          <IconDoublePage :size="14" /> 双页
        </n-button>
        <n-button size="small" @mousedown.stop :type="fullscreen ? 'primary' : 'default'" @click="toggleFullscreen">
          <IconMaximize :size="13" /> {{ fullscreen ? '退出全屏' : '全屏' }}
        </n-button>
      </div>
      <!-- 右区：窗口按钮贴最右缘，与主界面顶栏一致 -->
      <div class="right">
        <WindowControls />
      </div>
    </div>

    <div ref="stageEl" class="reader-stage" :class="[`zoom-${zoom}`, { panning: isPanning }]"
         @pointerdown="onStagePointerDown" @pointermove="onStagePointerMove"
         @pointerup="onStagePointerUp" @pointercancel="onStagePointerCancel" @dblclick="onStageDblClick">
      <!-- 空对象兜底：0 图时给出明确空态而非无限转圈（正常入口已拦截，此处防御外部删图等异常数据） -->
      <div v-if="!total" class="empty-page">该对象没有内容</div>
      <div v-else-if="loadError" class="empty-page">
        图片加载失败
        <n-button size="small" style="margin-left: 8px;" @click.stop="retryPage">重试</n-button>
      </div>
      <template v-else-if="double">
        <div class="spread">
          <img v-if="shownLeft" :src="shownLeft" alt="" :style="freeStyleLeft">
          <img v-if="shownRight" :src="shownRight" alt="" :style="freeStyleRight">
        </div>
        <n-spin v-if="!(rtl ? shownRight : shownLeft)" size="large" class="spread-spin" />
      </template>
      <template v-else>
        <img v-if="shownSingle" :src="shownSingle" alt="" :style="freeStyle">
        <n-spin v-else size="large" class="stage-spin" />
      </template>
    </div>

    <div v-if="total" class="bottom" @mouseenter="onChromeEnter" @mouseleave="onChromeLeave">
      <div ref="barEl" class="progress" @pointerdown="onBarDown" @pointermove="onBarMove"
           @pointerup="onBarUp" @pointercancel="onBarUp">
        <div class="track" />
        <!-- 填充与滑块统一按「轨道有效长度」计算（两侧各内缩 20px），滑块圆心与填充边缘重合；
             RTL 自右端起（index=0 在最右），LTR 自左端起 -->
        <div class="filled" :style="fillStyle" />
        <div v-for="b in bookmarks" :key="b.id" class="bm-tick"
             :style="tickStyle(b.page_idx)"
             :title="`第 ${b.page_idx + 1} 页${b.note ? '：' + b.note : ''}`"
             @pointerdown.stop @click.stop="goTo(b.page_idx)" />
        <div class="knob" :class="{ ltr: !rtl }" :style="knobStyle" />
        <div class="page-label">{{ label }}</div>
      </div>
    </div>
  </main>
</template>

<script setup>
import { ref, computed, watch, nextTick, onMounted, onUnmounted } from 'vue'
import { NButton, NButtonGroup, NSpin, NPopover, NInput, useMessage } from 'naive-ui'
import { api, win } from '../api'
import { store } from '../store'
import { barMouseDown, fullscreen as winFullscreen } from '../windowState'
import { IconBack, IconMaximize, IconDoublePage, IconBookmark, IconEdit, IconTrash } from './icons'
import WindowControls from './WindowControls.vue'

const ZOOMS = ['fit', 'width', 'original']
const CFG_DOUBLE = 'ui_reader_double'
const CFG_ZOOM = 'ui_reader_zoom'
const CFG_DIR = 'ui_reader_direction'

const message = useMessage()
const reader = store.reader
const index = ref(Math.max(0, Math.min(reader.index, reader.images.length - 1)))
const dragging = ref(false)
const barEl = ref(null)
const double = ref(false)
const zoom = ref('fit')
// 自由缩放（Ctrl+滚轮进入）：zoom === 'free' 时生效，基于原图自然宽的百分比
const zoomPct = ref(100)
const naturalW = ref(0)   // 单页模式的原图自然宽
const naturalLW = ref(0)  // 双页左图自然宽
const naturalRW = ref(0)  // 双页右图自然宽
const stageEl = ref(null)
const isPanning = ref(false)
const rtl = ref(true)
const chromeVisible = ref(true)
const fullscreen = winFullscreen
let saveTimer = null
let hideTimer = null
let chromeHovered = false
let bmPopoverOpen = false
let unmounted = false
let touchedDouble = false
let touchedZoom = false
let touchedDir = false
let leaving = false

// 图片显示层：新图完整解码后才切换 src，旧图保持显示（消除翻页闪白）。
// 代际计数丢弃过期加载：快速连翻时，旧请求晚到不回写。
const shownSingle = ref('')
const shownLeft = ref('')
const shownRight = ref('')
const loadError = ref(false)
let singleGen = 0
let spreadGen = 0

// 进度条拖动状态：
//   scrubIndex   拖动中的页码（数字/滑块即时跟随）
//   scrubPreview 节流后的预览页码（驱动图片加载，快速扫动只在停顿处加载）
// 拖动中不触发相邻页预载排队与进度落库，松手才真正 goTo
const scrubIndex = ref(null)
const scrubPreview = ref(null)
let scrubTimer = null

const total = reader.images.length
// 展示层页码：拖动预览期间跟随 scrubPreview
const displayIndex = computed(() => (scrubPreview.value ?? index.value))
const current = computed(() => reader.images[displayIndex.value])
// 展示页码：拖动中跟随 scrubIndex
const viewIndex = computed(() => (scrubIndex.value ?? index.value))
// 进度条：RTL 时 index=0 在最右端
const fillPct = computed(() => (total > 1 ? (viewIndex.value / (total - 1)) * 100 : 0))
const label = computed(() => {
  const i = viewIndex.value
  return double.value && i > 0 && i + 1 < total
    ? `${i + 1}-${i + 2} / ${total}`
    : `${i + 1} / ${total}`
})
const fillStyle = computed(() => ({
  [rtl.value ? 'right' : 'left']: '20px',
  width: `calc((100% - 40px) * ${fillPct.value / 100})`,
}))
const knobStyle = computed(() => ({
  [rtl.value ? 'right' : 'left']: `calc(20px + (100% - 40px) * ${fillPct.value / 100})`,
}))

// 双页对开：当前页为「主位」、下一页为「副位」；RTL 主位在右（日漫右开本），
// LTR 主位在左。封面（第 1 页）单独成屏，从第 2 页起对开。
const primarySrc = computed(() => current.value?.image_url || '')
const secondarySrc = computed(() =>
  double.value && displayIndex.value > 0 && displayIndex.value + 1 < total
    ? (reader.images[displayIndex.value + 1]?.image_url || '')
    : '')
const spreadLeft = computed(() => (rtl.value ? secondarySrc.value : primarySrc.value))
const spreadRight = computed(() => (rtl.value ? primarySrc.value : secondarySrc.value))

function align(i) {
  const n = Math.max(0, Math.min(i, total - 1))
  if (!double.value) return n
  if (n === 0) return 0            // 封面单显
  return n % 2 === 0 ? n - 1 : n   // 对开基页取奇数（1,3,5…）
}

function saveProgress() {
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    api.lastRead(reader.obj.id, index.value).catch(() => {})
  }, 400)
}

function goTo(i) {
  const n = align(i)
  if (n === index.value) return
  index.value = n
  saveProgress()
  preload(n)
}

function next() { goTo(index.value + (double.value ? 2 : 1)) }
function prev() { goTo(index.value - (double.value ? 2 : 1)) }

// 预加载相邻图片（前后各 3 张）：防抖 120ms + 40 URL 有界 LRU，避免快速连翻打爆协议池
const MAX_PRELOAD_CACHE = 40
const preloadCache = new Set()
let preloadTimer = null
function preload(i) {
  clearTimeout(preloadTimer)
  preloadTimer = setTimeout(() => {
    for (const off of [1, -1, 2, -2, 3, -3]) {
      const n = i + off
      if (n < 0 || n >= total) continue
      const url = reader.images[n]?.image_url
      if (!url) continue
      if (preloadCache.has(url)) {
        preloadCache.delete(url)
        preloadCache.add(url)
        continue
      }
      if (preloadCache.size >= MAX_PRELOAD_CACHE) {
        const oldest = preloadCache.values().next().value
        preloadCache.delete(oldest)
      }
      preloadCache.add(url)
      const im = new Image()
      im.src = url
    }
  }, 120)
}

// ── 书签 ──
// 进入阅读器加载当前对象书签（page_idx 升序），离开时清理
const bookmarks = ref([])
const editingId = ref(null)
const editNote = ref('')
let bmBusy = false

function syncDirectoryBookmarks() {
  if (store.directory?.obj?.id === reader.obj.id) {
    store.directoryBookmarks = [...bookmarks.value]
  }
}

async function loadBookmarks() {
  try {
    const list = await api.bookmarks(reader.obj.id)
    if (unmounted) return
    bookmarks.value = list
    syncDirectoryBookmarks()
  } catch {
    if (!unmounted) bookmarks.value = []
  }
}

function visibleBookmarkPages() {
  const i = index.value
  return double.value && i > 0 && i + 1 < total ? [i, i + 1] : [i]
}

// 当前屏（含双页对开两页）是否已藏书签
const currentBookmark = computed(() => {
  const pages = visibleBookmarkPages()
  return bookmarks.value.find(b => pages.includes(b.page_idx))
})

async function toggleBookmark() {
  if (bmBusy) return
  bmBusy = true
  try {
    const existing = currentBookmark.value
    if (existing) {
      await api.removeBookmark(existing.id)
      bookmarks.value = bookmarks.value.filter(b => b.id !== existing.id)
      syncDirectoryBookmarks()
    } else {
      const row = await api.addBookmark({
        obj_id: reader.obj.id, page_idx: index.value, note: null,
      })
      const nextList = bookmarks.value.filter(b => b.page_idx !== row.page_idx)
      nextList.push(row)
      bookmarks.value = nextList.sort((a, b) => a.page_idx - b.page_idx)
      syncDirectoryBookmarks()
    }
  } catch (e) {
    message.error(`操作书签失败：${e?.message || e}`)
  } finally {
    bmBusy = false
  }
}

// 进度条书签刻度：定位公式与 knob 一致（两侧内缩 20px）
function tickStyle(p) {
  const pos = total > 1 ? (p / (total - 1)) * 100 : 0
  return {
    [rtl.value ? 'right' : 'left']: `calc(20px + (100% - 40px) * ${pos / 100})`,
    transform: rtl.value ? 'translateX(50%)' : 'translateX(-50%)',
  }
}

// 书签备注行内编辑（利用 add_bookmark 幂等覆盖同页备注）
function startEdit(b) {
  editingId.value = b.id
  editNote.value = b.note || ''
}
function cancelEdit() {
  editingId.value = null
  editNote.value = ''
}
async function saveEdit(b) {
  try {
    const row = await api.addBookmark({
      obj_id: reader.obj.id, page_idx: b.page_idx,
      note: editNote.value.trim() || null,
    })
    bookmarks.value = bookmarks.value.map(x => x.page_idx === row.page_idx ? row : x)
    syncDirectoryBookmarks()
  } catch (e) { message.error(`保存备注失败：${e?.message || e}`) }
  editingId.value = null
  editNote.value = ''
}
async function removeBm(b) {
  try {
    await api.removeBookmark(b.id)
    bookmarks.value = bookmarks.value.filter(x => x.id !== b.id)
    syncDirectoryBookmarks()
  } catch (e) { message.error(`删除书签失败：${e?.message || e}`) }
}

function loadSingle(v) {
  const g = ++singleGen
  loadError.value = false
  if (!v) { shownSingle.value = ''; return }
  const im = new Image()
  im.onload = () => {
    if (g !== singleGen || double.value) return
    shownSingle.value = v
    naturalW.value = im.naturalWidth || 0
    loadError.value = false
  }
  im.onerror = () => {
    if (g !== singleGen || double.value) return
    shownSingle.value = ''
    naturalW.value = 0
    loadError.value = true
  }
  im.src = v
}

function loadSpread(l, r) {
  const g = ++spreadGen
  loadError.value = false
  if (!l && !r) { shownLeft.value = ''; shownRight.value = ''; return }
  const load = src => new Promise(res => {
    const im = new Image()
    im.onload = () => res({ ok: true, w: im.naturalWidth || 0 })
    im.onerror = () => res({ ok: false, w: 0 })
    im.src = src
  })
  Promise.all([
    l ? load(l) : Promise.resolve({ ok: true, w: 0 }),
    r ? load(r) : Promise.resolve({ ok: true, w: 0 }),
  ]).then(([lr, rr]) => {
    if (g !== spreadGen || !double.value) return
    const failed = (l && !lr.ok) || (r && !rr.ok)
    shownLeft.value = lr.ok ? l : ''
    shownRight.value = rr.ok ? r : ''
    naturalLW.value = lr.w
    naturalRW.value = rr.w
    // 主位（随阅读方向）图片的自然宽作为单页切换时的回退基准
    naturalW.value = (rtl.value ? rr.w : lr.w) || lr.w || rr.w || 0
    loadError.value = Boolean(failed)
  })
}

function retryPage() {
  if (double.value) loadSpread(spreadLeft.value, spreadRight.value)
  else loadSingle(current.value?.image_url)
}

// 单页：仅在单页模式触发异步解码切换，旧图保持显示
watch(() => current.value?.image_url, v => {
  if (double.value) return
  loadSingle(v)
}, { immediate: true })

// 双页：仅在双页模式触发，两页都就绪才整屏切换，避免半屏先跳
watch([spreadLeft, spreadRight], ([l, r]) => {
  if (!double.value) return
  loadSpread(l, r)
}, { immediate: true })

// 切换双页时按对开基页对齐，并主动加载新模式画面（第 0 页对开 URL 未变时也需触发）
watch(double, v => {
  index.value = align(index.value)
  if (v) loadSpread(spreadLeft.value, spreadRight.value)
  else loadSingle(current.value?.image_url)
})

function toggleDouble() { setDouble(!double.value) }
function setDouble(v) {
  touchedDouble = true
  double.value = v
  api.setConfig(CFG_DOUBLE, v ? '1' : '0').catch(() => {})
}
function toggleDir() { setDir(!rtl.value) }
function setDir(v) {
  touchedDir = true
  rtl.value = v
  api.setConfig(CFG_DIR, v ? 'rtl' : 'ltr').catch(() => {})
}
function setZoom(z) {
  if (!ZOOMS.includes(z)) return
  touchedZoom = true
  zoom.value = z
  api.setConfig(CFG_ZOOM, z).catch(() => {})
}

// ── 自由缩放（Ctrl+滚轮）与拖拽平移 ──
// 自由模式的图片宽度 = 原图自然宽 × zoomPct%，stage 溢出滚动 + 指针拖拽平移
function freeWidth(natural, pct) {
  return natural ? { width: `${Math.round((natural * pct) / 100)}px` } : undefined
}
// 双页时左、右两图各有自己的自然宽：共用同一个基准会把副页拉伸变形
const freeStyle = computed(() => (zoom.value === 'free' ? freeWidth(naturalW.value, zoomPct.value) : undefined))
const freeStyleLeft = computed(() => (zoom.value === 'free' ? freeWidth(naturalLW.value, zoomPct.value) : undefined))
const freeStyleRight = computed(() => (zoom.value === 'free' ? freeWidth(naturalRW.value, zoomPct.value) : undefined))

function clampPct(p) { return Math.max(20, Math.min(800, p)) }

async function ctrlZoom(e) {
  e.preventDefault()
  const stage = stageEl.value
  if (!stage) return
  const rect = stage.getBoundingClientRect()
  const cx = e.clientX - rect.left
  const cy = e.clientY - rect.top
  // 光标锚点：保持光标处的内容点缩放前后位置不变
  const anchor = {
    x: (stage.scrollLeft + cx) / Math.max(1, stage.scrollWidth),
    y: (stage.scrollTop + cy) / Math.max(1, stage.scrollHeight),
  }
  if (zoom.value !== 'free') {
    // 以当前显示尺寸为基准进入自由模式，画面无跳变
    const img = stage.querySelector('img')
    // 直接问 DOM 要自然宽：双页时第一张图可能是副页，用主位基准会算错进入倍率
    const base = img && img.naturalWidth ? (img.clientWidth / img.naturalWidth) * 100 : 100
    touchedZoom = true
    zoom.value = 'free'
    zoomPct.value = clampPct(Math.round(base))
  }
  zoomPct.value = clampPct(zoomPct.value + (e.deltaY < 0 ? 10 : -10))
  await nextTick()
  stage.scrollLeft = anchor.x * stage.scrollWidth - cx
  stage.scrollTop = anchor.y * stage.scrollHeight - cy
}

// ── 舞台指针交互：拖拽平移（自由模式）与点击翻页共存 ──
// 位移超过 4px 视为拖拽（不翻页）；自由模式下按住拖动滚动条实现平移
let panState = null   // { x, y, sl, st, moved }
function onStagePointerDown(e) {
  if (e.button !== 0) return
  const stage = stageEl.value
  if (!stage) return
  panState = { x: e.clientX, y: e.clientY, sl: stage.scrollLeft, st: stage.scrollTop, moved: false }
  if (zoom.value === 'free') {
    stage.setPointerCapture(e.pointerId)
    isPanning.value = true
  }
}
function onStagePointerMove(e) {
  if (!panState) return
  const dx = e.clientX - panState.x
  const dy = e.clientY - panState.y
  if (!panState.moved && Math.hypot(dx, dy) > 4) panState.moved = true
  if (zoom.value === 'free' && panState.moved) {
    const stage = stageEl.value
    stage.scrollLeft = panState.sl - dx
    stage.scrollTop = panState.st - dy
  }
}
function onStagePointerUp(e) {
  if (!panState) return
  const clicked = !panState.moved
  panState = null
  isPanning.value = false
  if (!clicked || zoom.value === 'free') return
  // 原点击翻页逻辑：阅读前进侧（RTL 左 1/3，LTR 右 1/3）
  const r = e.currentTarget.getBoundingClientRect()
  const x = e.clientX - r.left
  if (x < r.width / 3) (rtl.value ? next() : prev())
  else if (x > (2 * r.width) / 3) (rtl.value ? prev() : next())
}
function onStagePointerCancel() {
  panState = null
  isPanning.value = false
}
function onStageDblClick() {
  if (zoom.value === 'free') setZoom('fit')
}

// 工具栏自动隐藏：鼠标静止 2.2s 后淡出（悬停栏位或展开书签弹层时暂停）
function onChromeEnter() {
  chromeHovered = true
  clearTimeout(hideTimer)
  chromeVisible.value = true
}
function onChromeLeave() {
  chromeHovered = false
  pokeChrome()
}
function onBmPopoverChange(v) {
  bmPopoverOpen = v
  pokeChrome()
}
function pokeChrome() {
  chromeVisible.value = true
  clearTimeout(hideTimer)
  if (chromeHovered || bmPopoverOpen) return
  hideTimer = setTimeout(() => { chromeVisible.value = false }, 2200)
}

// 滚轮翻页冷却：高分辨率滚轮/触摸板一格会连发多个 wheel 事件，防止一次滚动翻多页
let lastWheelNav = 0
function onWheel(e) {
  if (e.ctrlKey) return ctrlZoom(e)   // Ctrl+滚轮：自由缩放（各模式通用）
  if (zoom.value !== 'fit') return       // 滚动模式下滚轮用于滚动页面
  const now = performance.now()
  if (now - lastWheelNav < 75) return
  if (e.deltaY !== 0) { lastWheelNav = now; e.deltaY > 0 ? next() : prev(); return }
  if (e.deltaX === 0) return
  lastWheelNav = now
  // 横向滚轮沿阅读前进方向为下一页（RTL 向左，LTR 向右）
  ;(e.deltaX > 0) !== rtl.value ? next() : prev()
}

function onKey(e) {
  // 编辑书签备注时按键不触发阅读器快捷键
  const tag = e.target?.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA') return
  const k = e.key
  if (k === 'ArrowDown') next()
  else if (k === 'ArrowUp') prev()
  else if (k === 'ArrowLeft') (rtl.value ? next() : prev())
  else if (k === 'ArrowRight') (rtl.value ? prev() : next())
  else if (k === 'Escape') back()
  else if (k === 'F11' || k.toLowerCase() === 'f') toggleFullscreen()
  else if (k.toLowerCase() === 'd') toggleDouble()
  else if (k.toLowerCase() === 'b') toggleBookmark()
}
onMounted(() => {
  window.addEventListener('keydown', onKey)
  pokeChrome()
  // 恢复阅读器偏好：若用户已在异步加载前手动切换过偏好，则忽略迟到的配置回填
  api.getConfig(CFG_DOUBLE).then(v => { if (!unmounted && !touchedDouble && v === '1') double.value = true }).catch(() => {})
  api.getConfig(CFG_ZOOM).then(v => { if (!unmounted && !touchedZoom && ZOOMS.includes(v)) zoom.value = v }).catch(() => {})
  api.getConfig(CFG_DIR).then(v => { if (!unmounted && !touchedDir && v === 'ltr') rtl.value = false }).catch(() => {})
  preload(index.value)   // 进入时预热相邻页
  loadBookmarks()        // 加载当前对象书签
})
onUnmounted(() => {
  unmounted = true
  window.removeEventListener('keydown', onKey)
  clearTimeout(saveTimer)
  clearTimeout(hideTimer)
  clearTimeout(scrubTimer)
  clearTimeout(preloadTimer)
  winFullscreen.value = false
  win.exitFullscreen()                                         // 兜底还原全屏
  if (store.directory?.obj?.id === reader.obj.id) {
    store.directory.obj.last_read_idx = index.value
  }
  api.lastRead(reader.obj.id, index.value).catch(() => {})   // 退出前兜底落库
})

async function back() {
  if (leaving) return
  leaving = true
  clearTimeout(saveTimer)
  await api.lastRead(reader.obj.id, index.value).catch(() => {})
  if (store.directory?.obj?.id === reader.obj.id) {
    store.directory.obj.last_read_idx = index.value
  }
  const to = reader.from === 'directory' && store.directory ? 'directory' : 'shelf'
  store.view = { name: to }
}

// 真全屏走 Win32 窗口层（WebView2 不响应 HTML requestFullscreen）
async function toggleFullscreen() {
  fullscreen.value = await win.toggleFullscreen()
}

// ── 进度条拖动（拖动中即时预览、节流加载，松手才落库+预载） ──
function barToIndex(clientX) {
  const r = barEl.value.getBoundingClientRect()
  const pad = 20
  const w = r.width - pad * 2
  if (w <= 0) return 0
  const pos = rtl.value
    ? r.width - pad - (clientX - r.left)   // RTL：自右端起
    : clientX - r.left - pad               // LTR：自左端起
  const ratio = Math.max(0, Math.min(1, pos / w))
  return Math.round(ratio * (total - 1))
}
function setScrub(i) {
  if (i === scrubIndex.value) return
  scrubIndex.value = i
  // 图片预览按 200ms 节流：快速扫动只在停顿处加载（就绪才切换保证画面稳定）
  clearTimeout(scrubTimer)
  scrubTimer = setTimeout(() => { scrubPreview.value = i }, 200)
}
function onBarDown(e) {
  dragging.value = true
  pokeChrome()
  barEl.value?.setPointerCapture(e.pointerId)
  const i = align(barToIndex(e.clientX))
  scrubIndex.value = i
  scrubPreview.value = i   // 按下立即预览
}
function onBarMove(e) {
  if (dragging.value) setScrub(align(barToIndex(e.clientX)))
}
function onBarUp() {
  if (!dragging.value) return
  dragging.value = false
  clearTimeout(scrubTimer)
  const t = scrubIndex.value
  scrubIndex.value = null
  scrubPreview.value = null
  if (t != null && t !== index.value) goTo(t)
}
</script>

<style scoped>
.reader { flex: 1; display: flex; flex-direction: column; min-height: 0; min-width: 0; }
/* 顶栏高度与主界面 TopBar 保持一致（58px）；左右等宽令中区控件天然居中 */
.top {
  height: 58px; flex: none;
  display: flex; align-items: stretch; gap: 10px;
  border-bottom: 1px solid var(--border);
  transition: opacity .3s;
  user-select: none;
}
.left {
  flex: 1; min-width: 0;
  display: flex; align-items: center; gap: 10px;
  padding-left: 12px;
}
.center { flex: none; display: flex; align-items: center; gap: 10px; }
.right { flex: 1; display: flex; align-items: stretch; justify-content: flex-end; }
.obj-title { font-size: 13px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

/* 工具栏自动隐藏 */
.reader.idle .top,
.reader.idle .bottom { opacity: 0; pointer-events: none; }

.reader-stage {
  flex: 1; min-height: 0;
  display: flex; align-items: center; justify-content: center;
  cursor: pointer; position: relative;
  overflow: hidden;
}
.reader-stage img {
  max-width: 100%; max-height: 100%;
  object-fit: contain;
  user-select: none; -webkit-user-drag: none;
}
.stage-spin, .spread-spin { position: absolute; }
.empty-page {
  color: var(--text2); font-size: 14px;
  user-select: none; cursor: default;
}

/* 适应宽度：纵向滚动 */
.reader-stage.zoom-width { flex-direction: column; align-items: center; overflow-y: auto; }
.reader-stage.zoom-width img { width: 100%; height: auto; max-height: none; }
/* 原始尺寸：自由滚动。flex-start + margin:auto 组合居中：
   内容小于容器时居中，超出时两侧均可滚动到达（flex 居中的溢出是对称的，
   会导致起始侧不可达）；flex:none 防止超大图被 flex 收缩钳回容器宽 */
.reader-stage.zoom-original { overflow: auto; justify-content: flex-start; align-items: flex-start; }
.reader-stage.zoom-original img { flex: none; max-width: none; max-height: none; margin: auto; }
/* 自由缩放（Ctrl+滚轮）：溢出滚动 + 拖拽平移，居中与防收缩策略同上 */
.reader-stage.zoom-free { overflow: auto; cursor: grab; justify-content: flex-start; align-items: flex-start; }
.reader-stage.zoom-free.panning { cursor: grabbing; }
.reader-stage.zoom-free img {
  flex: none;
  max-width: none; max-height: none; height: auto; margin: auto;
}
.zoom-free .spread { flex: none; width: max-content; margin: auto; }
.zoom-free .spread img { flex: none; max-width: none; max-height: none; height: auto; }

/* 双页对开 */
.spread {
  display: flex; align-items: center; justify-content: center;
  width: 100%; height: 100%; gap: 2px;
}
.spread img { max-width: calc(50% - 1px); max-height: 100%; object-fit: contain; }
.zoom-width .spread { flex: none; width: 100%; }
.zoom-width .spread img { width: calc(50% - 1px); height: auto; max-height: none; }
.zoom-original .spread { width: max-content; }
.zoom-original .spread img { max-width: none; max-height: none; }

.bottom { height: 56px; flex: none; padding: 4px 24px 8px; transition: opacity .3s; }
.progress { position: relative; height: 40px; cursor: pointer; }
.track, .filled, .knob { position: absolute; pointer-events: none; }
.track {
  top: 18px; left: 20px; right: 20px; height: 4px;
  background: rgba(128,128,128,.35);
}
/* 锚定侧（right/left）由内联样式按阅读方向提供 */
.filled { top: 18px; height: 4px; background: var(--ms-primary); }
.knob {
  top: 12px; width: 16px; height: 16px;
  border-radius: 50%;
  transform: translateX(50%);
  background: var(--card); border: 2px solid var(--ms-primary);
}
.knob.ltr { transform: translateX(-50%); }
.page-label {
  position: absolute; top: 26px; left: 0; right: 0; bottom: 0;
  display: flex; align-items: center; justify-content: center;
  font-size: 11px; line-height: 14px; color: var(--text2); opacity: .8;
}

/* 书签刻度：通高细线，定位公式同 knob */
.bm-tick {
  position: absolute; top: 2px; bottom: 2px; width: 3px;
  cursor: pointer;
  background: var(--ms-primary);
  z-index: 1;
}
.bm-tick:hover { filter: brightness(1.2); }

/* 书签列表面板 */
.bm-panel { max-height: 360px; overflow-y: auto; display: flex; flex-direction: column; gap: 4px; }
.bm-empty { font-size: 13px; opacity: .5; padding: 12px 4px; text-align: center; }
.bm-row {
  display: flex; align-items: center; gap: 6px;
  padding: 6px 8px; cursor: pointer;
  transition: background .15s;
}
.bm-row:hover { background: var(--chip-bg); }
.bm-page { font-size: 12px; font-weight: 700; flex: none; }
.bm-fname {
  font-size: 11px; opacity: .5; flex: 1; min-width: 0;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  font-family: Georgia, serif;
}
.bm-note {
  font-size: 12px; flex: 1; min-width: 0;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.bm-note.placeholder { opacity: .4; }
.bm-row :deep(.n-input) { width: 120px; }
</style>
