<template>
  <main ref="shelfEl" class="shelf" @scroll="onShelfScroll">
    <div class="toolbar">
      <div class="result-hint">
        共 {{ shown.length }} 个对象{{ store.r18 ? '' : '（R-18 已隐藏）' }}{{ store.keyword ? ` · 搜索「${store.keyword}」` : '' }}
      </div>
      <div class="toolbar-actions">
        <n-select class="sort-select" size="small" :value="store.sort.key"
                  :options="sortOptions" @update:value="k => setSort({ ...store.sort, key: k })" />
        <n-button size="small" :title="store.sort.desc ? '降序' : '升序'"
                  @click="setSort({ ...store.sort, desc: !store.sort.desc })">
          <IconArrowDown v-if="store.sort.desc" :size="14" />
          <IconArrowUp v-else :size="14" />
        </n-button>
        <n-button-group size="small">
          <n-button v-for="(label, d) in DENSITY_LABELS" :key="d"
                    :type="store.density === d ? 'primary' : 'default'"
                    :secondary="store.density !== d"
                    @click="setDensity(d)">{{ label }}</n-button>
        </n-button-group>
        <n-button-group size="small" :title="'切换视图模式'">
          <n-button :type="!store.grouped ? 'primary' : 'default'" :secondary="store.grouped"
                    title="平铺视图" @click="setGrouped(false)">
            <IconGrid :size="14" /> 平铺
          </n-button>
          <n-button :type="store.grouped ? 'primary' : 'default'" :secondary="!store.grouped"
                    title="按系列分组" @click="setGrouped(true)">
            <IconList :size="14" /> 系列分组
          </n-button>
        </n-button-group>
        <n-button v-if="!selectMode" size="small" @click="enterSelect">
          <IconCheckSquare :size="14" /> 多选
        </n-button>
      </div>
    </div>

    <div v-if="loadError" class="empty">
      <n-result status="error" title="书架加载失败" :description="loadError">
        <template #footer>
          <n-button type="primary" @click="retryLoad">重试</n-button>
        </template>
      </n-result>
    </div>

    <template v-else>
      <!-- 平铺视图 -->
      <div v-if="!store.grouped" ref="gridEl" class="shelf-grid" :class="[phase, `density-${store.density}`]">
        <ObjectCard v-for="(o, i) in visible" :key="o.id" :obj="o"
          :anim-delay="phase ? Math.min(i * (phase === 'leaving' ? 12 : 26), 420) : 0"
          :revealed="revealedSet.has(o.id)"
          :select-mode="selectMode" :selected="selected.has(o.id)"
          @open="openDir" @read="openReader" @edit="editObj" @cover="changeCover" @del="delObj"
          @rate="rateObj" @toggle-select="toggleSelect" @reveal="revealObj" />
      </div>

      <!-- 系列分组视图 -->
      <template v-else>
        <section v-for="g in groups" :key="g.key" class="series-group">
          <div class="group-header" @click="toggleCollapse(g.key)">
            <IconChevronRight class="chev" :class="{ open: !collapsed.has(g.key) }" :size="14" />
            <span class="g-name">{{ g.name }}</span>
            <span class="g-count">共 {{ g.total }} 卷</span>
          </div>
          <div v-show="!collapsed.has(g.key)" class="shelf-grid" :class="[phase, `density-${store.density}`]">
            <ObjectCard v-for="(o, i) in g.members" :key="o.id" :obj="o"
              :anim-delay="phase ? Math.min(i * (phase === 'leaving' ? 12 : 26), 420) : 0"
              :revealed="revealedSet.has(o.id)"
              :select-mode="selectMode" :selected="selected.has(o.id)"
              @open="openDir" @read="openReader" @edit="editObj" @cover="changeCover" @del="delObj"
              @rate="rateObj" @toggle-select="toggleSelect" @reveal="revealObj" />
          </div>
        </section>
      </template>

      <div v-if="loading && !shown.length" class="empty-loading">
        <n-spin size="medium" />
      </div>
      <n-empty v-else-if="!shown.length && !phase && hasActiveFilter" class="empty" size="large"
               description="没有匹配当前筛选或搜索的作品">
        <template #extra>
          <n-button size="small" @click="clearFilters">清除筛选与搜索</n-button>
        </template>
      </n-empty>
      <n-empty v-else-if="!shown.length && !phase" class="empty" size="large"
               description="书架空空如也，点击右上角「导入」添加图片吧" />
      <div ref="sentinelEl" class="load-more-sentinel" aria-hidden="true" />
    </template>

    <EditDialog v-model:show="editShow" :obj="editTarget" @saved="silentReload" />

    <!-- 多选模式的底部操作条 -->
    <div v-if="selectMode" class="select-bar">
      <span class="sel-count">已选 {{ selected.size }} 项</span>
      <n-button size="small" @click="toggleAll">{{ selected.size === shown.length ? '取消全选' : '全选' }}</n-button>
      <n-button size="small" type="primary" :disabled="!selected.size" @click="openBatchTag">批量打标签</n-button>
      <n-button size="small" type="error" :disabled="!selected.size" @click="confirmBatchDelete">批量删除</n-button>
      <span class="spacer" />
      <n-button size="small" quaternary @click="exitSelect"><IconX :size="13" /> 退出多选</n-button>
    </div>

    <!-- 批量打标签对话框 -->
    <n-modal v-model:show="batchShow" preset="card" title="批量添加标签" style="width: 520px;"
             :mask-closable="!batchBusy" :closable="!batchBusy" :close-on-esc="!batchBusy">
      <p class="batch-hint">为选中的 {{ selected.size }} 个对象追加标签（保留已有标签，重复值自动去重）。</p>
      <TagFields v-model:tags="batchTags" r18-mode="tri" />
      <template #footer>
        <div class="footer">
          <n-button :disabled="batchBusy" @click="batchShow = false">取消</n-button>
          <n-button type="primary" :loading="batchBusy" @click="runBatchTag">
            {{ batchProgress || '应用到选中对象' }}
          </n-button>
        </div>
      </template>
    </n-modal>
  </main>
</template>

<script setup>
import { ref, computed, watch, nextTick, onMounted, onUnmounted, h } from 'vue'
import { useMessage, useDialog, NCheckbox, NSelect, NButton, NButtonGroup, NModal, NEmpty, NResult, NSpin } from 'naive-ui'
import { api, dialog as fileDialog } from '../api'
import { store, loadLibraryMeta, nextNavGen, isCurrentNavGen, setSort, setDensity, setGrouped } from '../store'
import { CATS } from '../constants'
import { readProgressPct } from '../utils'
import { IconArrowUp, IconArrowDown, IconCheckSquare, IconX, IconGrid, IconList, IconChevronRight } from './icons'
import ObjectCard from './ObjectCard.vue'
import EditDialog from './EditDialog.vue'
import TagFields from './TagFields.vue'
import { useGridReflow } from '../composables/useGridReflow'

const message = useMessage()
const dialog = useDialog()

const shown = ref([])
const shelfEl = ref(null)
const sentinelEl = ref(null)
const loading = ref(true)
const loadError = ref('')
const hasActiveFilter = computed(() => Boolean(
  (store.keyword || '').trim() ||
  Object.values(store.filters || {}).some(v => Array.isArray(v) && v.length),
))
function clearFilters() {
  store.keyword = ''
  store.filters = {}
}

// ── 渐进渲染：大库不全量挂载 DOM ──
// 首屏只渲染 INITIAL 张，滚动接近底部再按 BATCH 追加；DOM 数量随滚动增长
// 而非随库规模一次性全量挂载（几千张卡片的首屏挂载/筛选切换卡顿主因）。
// 数据操作（多选/批量删除等）仍基于 shown 全集，不受渲染截断影响。
const RENDER_INITIAL = 80
const RENDER_BATCH = 100
const renderCount = ref(RENDER_INITIAL)
const visible = computed(() => shown.value.slice(0, renderCount.value))

function fillViewportIfNeeded() {
  nextTick(() => {
    const el = shelfEl.value
    if (!el || renderCount.value >= shown.value.length) return
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 600) {
      renderCount.value += RENDER_BATCH
    }
  })
}

// 结果集变化（筛选/搜索/排序/刷新）时重置已渲染量；仅 R-18 显隐切换时保留当前滚动预算
watch(shown, () => {
  if (preserveRenderCount) {
    preserveRenderCount = false
  } else {
    renderCount.value = RENDER_INITIAL
  }
  fillViewportIfNeeded()
})
// 分组视图滚动会推高 renderCount，切回平铺时重置以恢复渐进渲染
watch(() => store.grouped, () => {
  renderCount.value = RENDER_INITIAL
  fillViewportIfNeeded()
})

function onShelfScroll(e) {
  if (renderCount.value >= shown.value.length) return
  const el = e.currentTarget
  if (el.scrollTop + el.clientHeight >= el.scrollHeight - 600) {
    renderCount.value += RENDER_BATCH
  }
}

// 超过此数量跳过整批右出左入过渡（几百张卡片的级联动画本身即卡顿源）
const ANIM_MAX = 300
const phase = ref('')            // '' | 'leaving' | 'entering'
let preserveRenderCount = false
let reflowOnNextShown = false
const { sync: syncGridLayout, syncNow: syncGridLayoutNow, animateReflow } = useGridReflow(
  shelfEl,
  '.obj-card, .group-header',
  { isPaused: () => Boolean(phase.value) },
)
watch([shown, () => store.grouped, phase], () => {
  if (phase.value) return
  if (reflowOnNextShown) {
    reflowOnNextShown = false
    animateReflow({ enterNew: true })
  } else {
    syncGridLayout()
  }
})
watch(renderCount, () => {
  if (!phase.value) syncGridLayout({ preserveActive: true })
})
watch(() => store.density, () => {
  if (!phase.value) animateReflow()
})
// 过渡动画定时器统一登记，卸载时清理（防止回调在组件销毁后仍写 phase）
const animTimers = new Set()
function later(fn, ms) {
  const t = setTimeout(() => { animTimers.delete(t); fn() }, ms)
  animTimers.add(t)
  return t
}
// R-18 封面遮罩解除集合：会话内按卡片记录，点击遮罩即解除该卡片模糊（不落库）
const revealedSet = ref(new Set())
const editShow = ref(false)
const editTarget = ref(null)

// 排序 / 密度
const DENSITY_LABELS = { compact: '紧凑', standard: '标准', large: '大图' }
const SORTERS = {
  created_at: o => o.created_at || '',
  name: o => o.name || '',
  images: o => o.image_count || 0,
  rating: o => Number(o.tags?.rating?.[0] || 0),
  // 与卡片进度条共用同一口径（utils.readProgressPct）：末页即 100%，
  // 否则按进度排序时「已读完」的书永远排不到最前
  progress: o => readProgressPct(o) / 100,
}
const sortOptions = [
  { label: '添加时间', value: 'created_at' },
  { label: '名称', value: 'name' },
  { label: '页数', value: 'images' },
  { label: '评分', value: 'rating' },
  { label: '阅读进度', value: 'progress' },
]

function applySort(list) {
  const fn = SORTERS[store.sort.key] || SORTERS.created_at
  return [...list].sort((a, b) => {
    const va = fn(a), vb = fn(b)
    const c = typeof va === 'string' ? va.localeCompare(String(vb), 'zh') : va - vb
    return store.sort.desc ? -c : c
  })
}

// ── 系列分组视图 ──
// 按 series_name 分组：组内排序为 volume 升序 NULLS LAST，再按现有全局排序键；
// 无系列对象归「未分组」组排在最后；组间按系列名排序（中文 localeCompare）。
const NONE_KEY = '__none__'
const collapsed = ref(new Set())
function toggleCollapse(key) {
  const next = new Set(collapsed.value)
  if (next.has(key)) next.delete(key)
  else next.add(key)
  collapsed.value = next
  fillViewportIfNeeded()
  animateReflow()
}
function sortInGroup(members) {
  const fn = SORTERS[store.sort.key] || SORTERS.created_at
  return [...members].sort((a, b) => {
    // volume 升序，null/undefined 排最后
    const va = a.volume == null ? Infinity : a.volume
    const vb = b.volume == null ? Infinity : b.volume
    if (va !== vb) return va - vb
    const sa = fn(a), sb = fn(b)
    const c = typeof sa === 'string' ? sa.localeCompare(String(sb), 'zh') : sa - sb
    return store.sort.desc ? -c : c
  })
}
const groupedAll = computed(() => {
  const map = new Map()       // seriesName -> members[]
  const ungrouped = []
  for (const o of shown.value) {
    const sn = o.series_name
    if (sn) {
      if (!map.has(sn)) map.set(sn, [])
      map.get(sn).push(o)
    } else {
      ungrouped.push(o)
    }
  }
  const full = []
  for (const [name, members] of [...map.entries()].sort((a, b) => a[0].localeCompare(b[0], 'zh'))) {
    full.push({ key: name, name, members: sortInGroup(members) })
  }
  if (ungrouped.length) {
    full.push({ key: NONE_KEY, name: '未分组', members: sortInGroup(ungrouped) })
  }
  return full
})
const groups = computed(() => {
  // 与平铺视图同源的渐进渲染预算：按组顺序分配 renderCount，折叠组不占预算；
  // 未折叠但预算耗尽的后续空组直接跳过，避免渲染成百上千个空头部。
  let budget = renderCount.value
  const out = []
  for (const g of groupedAll.value) {
    if (collapsed.value.has(g.key)) {
      out.push({ key: g.key, name: g.name, total: g.members.length, members: [] })
      continue
    }
    const take = Math.min(g.members.length, Math.max(0, budget))
    if (take === 0) break
    budget -= take
    out.push({ key: g.key, name: g.name, total: g.members.length, members: g.members.slice(0, take) })
  }
  return out
})

// 多选
const selectMode = ref(false)
const selected = ref(new Set())
const batchShow = ref(false)
const batchTags = ref({})
const batchBusy = ref(false)
const batchProgress = ref('')

const OUT_MS = 200
let seq = 0

function fetchObjects() {
  return api.objects(store.keyword, store.r18, store.filters)
}

// 筛选/搜索变化：整批卡片向右滑出 → 新结果从左滑入；仅 R-18 显隐切换走原地 FLIP 平滑重排
watch(() => [store.filters, store.keyword, store.r18], async ([newFilters, newKw, newR18], [oldFilters, oldKw, oldR18]) => {
  const r18Only = newR18 !== oldR18 && newFilters === oldFilters && newKw === oldKw
  const my = ++seq
  loading.value = true
  loadError.value = ''
  let next
  try {
    next = await fetchObjects()
  } catch (e) {
    if (my !== seq) return
    loading.value = false
    loadError.value = e?.message || String(e)
    return
  }
  if (my !== seq) return
  loading.value = false
  store.objects = next          // 通过代际守卫后再回写全局状态
  exitSelect()

  const sorted = applySort(next)
  if (r18Only) {
    if (phase.value) {
      phase.value = ''
      await nextTick()
      if (my !== seq) return
      syncGridLayoutNow()
    }
    preserveRenderCount = true
    reflowOnNextShown = true
    shown.value = sorted
    return
  }
  if (sorted.length > ANIM_MAX) {      // 大结果集跳过整批过渡动画
    shown.value = sorted
    phase.value = ''
    return
  }
  if (!shown.value.length) {           // 首次或从空态恢复：直接入场动画
    shown.value = sorted
    phase.value = 'entering'
    later(() => { if (my === seq) phase.value = '' }, 900)
    return
  }

  phase.value = 'leaving'
  const wait = OUT_MS + Math.min(Math.min(shown.value.length, renderCount.value) * 12, 420)
  later(() => {
    if (my !== seq) return
    shown.value = sorted
    phase.value = 'entering'
    later(() => { if (my === seq) phase.value = '' }, 900)
  }, wait)
})

// 排序变化：只重排当前结果，不重新请求、不做过渡动画
watch(() => [store.sort.key, store.sort.desc], () => {
  shown.value = applySort(shown.value)
})

// 静默刷新（编辑/删除/换封面/导入后）：不做过渡动画
async function silentReload() {
  const my = ++seq
  phase.value = ''
  loading.value = true
  loadError.value = ''
  try {
    const list = await fetchObjects()
    if (my !== seq) return
    store.objects = list
    shown.value = applySort(list)
    loadLibraryMeta()
  } catch (e) {
    if (my !== seq) return
    loadError.value = e?.message || String(e)
  } finally {
    if (my === seq) loading.value = false
  }
}

function retryLoad() {
  silentReload()
}

// 导入完成等外部数据变更（App 层转发 reloadTick）
watch(() => store.reloadTick, () => { silentReload() })

onMounted(async () => {
  const my = ++seq
  loading.value = true
  loadError.value = ''
  try {
    const list = await fetchObjects()
    if (my !== seq) return                      // 启动请求期间筛选已变化，丢弃旧结果
    loading.value = false
    store.objects = list
    shown.value = applySort(list)
    if (shown.value.length > ANIM_MAX) return   // 大库首屏不做入场动画
    phase.value = 'entering'
    later(() => { if (my === seq) phase.value = '' }, 900)
  } catch (e) {
    if (my !== seq) return
    loading.value = false
    loadError.value = e?.message || String(e)
  }
})

// ── 多选 ──
function enterSelect() { selectMode.value = true }
function exitSelect() {
  if (!selectMode.value && !selected.value.size) return
  selectMode.value = false
  selected.value = new Set()
}
function toggleSelect(id) {
  const next = new Set(selected.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  selected.value = next
}
function toggleAll() {
  selected.value = selected.value.size === shown.value.length
    ? new Set()
    : new Set(shown.value.map(o => o.id))
}

function openBatchTag() {
  batchTags.value = {}
  batchProgress.value = ''
  batchShow.value = true
}

async function runBatchTag() {
  const objs = shown.value.filter(o => selected.value.has(o.id))
  if (!objs.length) return
  const hasAnyTag = CATS.some(cat => (batchTags.value[cat] || []).length > 0)
  const hasR18 = typeof batchTags.value.r18 === 'boolean'
  if (!hasAnyTag && !hasR18) {
    message.warning('请至少填写一个标签或选择 R-18 状态')
    return
  }
  batchBusy.value = true
  try {
    let done = 0
    for (const o of objs) {
      const tags = { ...o.tags }
      for (const cat of CATS) {
        const add = batchTags.value[cat] || []
        if (!add.length) continue
        const cur = Array.isArray(tags[cat]) ? tags[cat] : []
        tags[cat] = [...new Set([...cur, ...add])]
      }
      if (hasR18) tags.r18 = batchTags.value.r18
      await api.updateObject(o.id, { tags })
      o.tags = tags           // 本地同步，卡片标签即时更新
      done++
      batchProgress.value = `${done} / ${objs.length}`
    }
    message.success(`已为 ${done} 个对象更新标签`)
    batchShow.value = false
    exitSelect()
    loadLibraryMeta()
  } catch (e) {
    message.error(e.message)
  } finally {
    batchBusy.value = false
  }
}

function confirmBatchDelete() {
  const n = selected.value.size
  // 必须用 ref：对话框内容是渲染函数，普通对象无响应式，勾选状态不会回显
  const checked = ref(false)
  dialog.warning({
    title: '批量删除',
    content: () => h('div', null, [
      h('p', { style: 'margin-bottom:8px' }, `确定要删除选中的 ${n} 个对象吗？删除后无法撤销！`),
      h(NCheckbox, {
        checked: checked.value,
        'onUpdate:checked': v => { checked.value = v },
      }, { default: () => '同时删除本地图片文件' }),
    ]),
    positiveText: '确认删除',
    negativeText: '取消',
    onPositiveClick: () => runBatchDelete(checked.value),
  })
}

async function runBatchDelete(deleteFiles) {
  const objs = shown.value.filter(o => selected.value.has(o.id))
  let ok = 0, fail = 0
  const warns = []
  store.deleting++
  try {
    for (const o of objs) {
      try {
        const res = await api.deleteObject(o.id, deleteFiles)
        if (res?.warnings?.length) warns.push(...res.warnings)
        ok++
      } catch { fail++ }
    }
  } finally {
    store.deleting--
  }
  if (fail) message.warning(`已删除 ${ok} 个，失败 ${fail} 个`)
  else message.success(`已删除 ${ok} 个`)
  if (warns.length) {
    const head = warns.slice(0, 3).join('；')
    message.warning(warns.length > 3 ? `${head} 等 ${warns.length} 条提示` : head)
  }
  exitSelect()
  silentReload()
}

// Esc 退出多选
function onKey(e) {
  if (e.key === 'Escape' && selectMode.value && !batchShow.value) exitSelect()
}
let shelfObserver = null
onMounted(() => {
  window.addEventListener('keydown', onKey)
  if (typeof IntersectionObserver !== 'undefined' && sentinelEl.value) {
    shelfObserver = new IntersectionObserver(entries => {
      if (entries.some(e => e.isIntersecting) && renderCount.value < shown.value.length) {
        renderCount.value += RENDER_BATCH
      }
    }, { root: shelfEl.value, rootMargin: '600px' })
    shelfObserver.observe(sentinelEl.value)
  }
})
onUnmounted(() => {
  window.removeEventListener('keydown', onKey)
  shelfObserver?.disconnect()
  shelfObserver = null
  for (const t of animTimers) clearTimeout(t)
  animTimers.clear()
})

// ── 卡片操作 ──
async function openDir(obj) {
  const g = nextNavGen()
  try {
    const detail = await api.object(obj.id)
    if (!isCurrentNavGen(g)) return
    store.directory = { obj: detail }
    store.view = { name: 'directory' }
  } catch (e) {
    if (isCurrentNavGen(g)) message.error(e.message || String(e))
  }
}

// 卡片「继续阅读」：取详情后直达阅读器，恢复上次进度（省去进详情页一跳）
async function openReader(obj) {
  const g = nextNavGen()
  try {
    const detail = await api.object(obj.id)
    if (!isCurrentNavGen(g)) return
    if (!detail.images?.length) {
      message.warning('该对象没有内容')
      return
    }
    const lastIdx = detail.last_read_idx ?? obj.last_read_idx ?? 0
    const idx = Math.min(Math.max(0, lastIdx), detail.images.length - 1)
    store.reader = { obj: detail, images: detail.images, index: idx, from: 'shelf' }
    store.view = { name: 'reader' }
  } catch (e) {
    if (isCurrentNavGen(g)) message.error(e.message || String(e))
  }
}

function editObj(obj) {
  editTarget.value = obj
  editShow.value = true
}

function revealObj(obj) {
  if (revealedSet.value.has(obj.id)) return
  revealedSet.value = new Set([...revealedSet.value, obj.id])
}

async function changeCover(obj) {
  const path = await fileDialog.pickFile('选择封面图片', store.supportedExtensions)
  if (!path) return
  try {
    await api.setCoverFromFile(obj.id, path)
    message.success('封面已更新')
    silentReload()
  } catch (e) { message.error(e.message) }
}

async function rateObj(obj, val) {
  const tags = { ...obj.tags }
  if (val) tags.rating = [String(val)]
  else delete tags.rating
  try {
    await api.updateObject(obj.id, { tags })
    obj.tags = tags           // 本地即时生效
  } catch (e) { message.error(e.message) }
}

function delObj(obj) {
  // 必须用 ref：对话框内容是渲染函数，普通对象无响应式，勾选状态不会回显
  const checked = ref(false)
  dialog.warning({
    title: '删除对象',
    content: () => h('div', null, [
      h('p', { style: 'margin-bottom:8px' }, `确定要从书架删除「${obj.name}」吗？删除后无法撤销！`),
      h(NCheckbox, {
        checked: checked.value,
        'onUpdate:checked': v => { checked.value = v },
      }, { default: () => '同时删除本地图片文件' }),
    ]),
    positiveText: '确认删除',
    negativeText: '取消',
    onPositiveClick: () => doDelete(obj, checked.value),
  })
}

async function doDelete(obj, deleteFiles) {
  store.deleting++
  try {
    const res = await api.deleteObject(obj.id, deleteFiles)
    if (res?.warnings?.length) message.warning(res.warnings.join('；'))
    else message.success('已删除')
    silentReload()
  } catch (e) { message.error(e.message) }
  finally { store.deleting-- }
}
</script>

<style scoped>
.shelf { flex: 1; overflow-y: auto; padding: 22px 26px 40px; position: relative; }
.toolbar { display: flex; align-items: center; gap: 12px; margin-bottom: 14px; }
.result-hint { font-size: 12px; opacity: .55; }
.toolbar-actions { margin-left: auto; display: flex; align-items: center; gap: 8px; }
.sort-select { width: 108px; }

.empty { margin-top: 80px; }
.empty-loading { margin-top: 96px; display: flex; justify-content: center; }
.load-more-sentinel { height: 1px; pointer-events: none; }

/* 多选操作条：瑞士扁平——实底 + 强对比 hairline，直角无阴影 */
.select-bar {
  position: fixed; left: 50%; transform: translateX(-50%);
  bottom: 28px; z-index: 10;
  display: flex; align-items: center; gap: 10px;
  padding: 10px 16px;
  background: var(--card);
  border: 1px solid var(--border-strong);
}
.sel-count { font-size: 13px; font-weight: 600; }
.spacer { flex: 1; }

.batch-hint { font-size: 12px; opacity: .6; margin-bottom: 4px; }
.footer { display: flex; justify-content: flex-end; gap: 10px; }

/* 两阶段过渡：整批右出（card-out）→ 左入（card-in），交错延迟由 anim-delay 内联提供 */
.shelf-grid.leaving :deep(.obj-card) {
  animation: card-out .2s ease-in forwards; pointer-events: none;
}
.shelf-grid.entering :deep(.obj-card) {
  animation: card-in .34s cubic-bezier(.22, .9, .36, 1) backwards;
}

/* 系列分组视图 */
.series-group { margin-bottom: 18px; }
.group-header {
  display: flex; align-items: center; gap: 8px;
  padding: 6px 10px; margin-bottom: 10px;
  cursor: pointer; user-select: none;
  border-radius: 0;
  background: var(--chip-bg);
  transition: background .15s;
}
.group-header:hover { background: var(--chip-bg); filter: brightness(1.08); }
.group-header .chev { opacity: .55; transition: transform .18s; flex: none; }
.group-header .chev.open { transform: rotate(90deg); }
.g-name { font-size: 14px; font-weight: 700; }
.g-count { font-size: 12px; opacity: .5; }
</style>
