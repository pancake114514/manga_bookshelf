<template>
  <!-- 书架筛选侧栏：可收起为细条（收起钮 / 拖动分隔条 / Ctrl+B），宽度 180–400 拖动可调 -->
  <aside class="sidebar" :class="{ collapsed }" :style="{ width: width + 'px' }">
    <div class="side-inner">
      <div class="side-head">
        <button class="side-toggle" title="收起侧栏（Ctrl+B）" @click="toggleSidebar('shelf')">
          <IconChevronLeft :size="13" />
        </button>
      </div>
      <div class="r18-row">
        <span class="r18-label">显示 R-18</span>
        <n-switch size="small" :value="store.r18" @update:value="setR18" />
      </div>

      <div class="group">
        <div class="group-title">评分</div>
        <div class="stars">
          <span v-for="n in 5" :key="n" class="star" :class="{ on: n <= minRating }"
                role="button" tabindex="0" :aria-pressed="n <= minRating" :aria-label="`${n} 星及以上`"
                :title="`${n} 星及以上`"
                @click="setRatingFilter(n)"
                @keydown.enter.prevent="setRatingFilter(n)"
                @keydown.space.prevent="setRatingFilter(n)">
            <IconStarFill :size="17" />
          </span>
          <span v-if="minRating" class="star-clear" role="button" tabindex="0"
                @click="clearRatingFilter"
                @keydown.enter.prevent="clearRatingFilter"
                @keydown.space.prevent="clearRatingFilter">清除</span>
        </div>
      </div>

      <!-- 系列筛选（非标签类别，走 filters.series 由后端按系列名查询） -->
      <div v-if="seriesNames.length" class="group">
        <div class="group-title">系列</div>
        <div class="chips">
          <span v-for="v in seriesNames" :key="v" class="chip"
                :class="{ active: (store.filters.series || []).includes(v) }"
                role="button" tabindex="0" :aria-pressed="(store.filters.series || []).includes(v)"
                @click="toggle('series', v)"
                @keydown.enter.prevent="toggle('series', v)"
                @keydown.space.prevent="toggle('series', v)">{{ v }}</span>
        </div>
      </div>

      <div v-for="(values, cat) in store.tagValues" :key="cat" class="group">
        <div class="group-title">{{ catLabel(cat) }}</div>
        <div class="chips">
          <span v-for="v in values" :key="v" class="chip"
                :class="{ active: (store.filters[cat] || []).includes(v) }"
                role="button" tabindex="0" :aria-pressed="(store.filters[cat] || []).includes(v)"
                @click="toggle(cat, v)"
                @keydown.enter.prevent="toggle(cat, v)"
                @keydown.space.prevent="toggle(cat, v)">{{ v }}</span>
        </div>
      </div>

      <n-button v-if="selectedCount" quaternary size="small" class="clear" @click="clearAll">
        清除全部筛选
      </n-button>
    </div>

    <!-- 收起态细条：点击任意处展开 -->
    <div class="side-rail" role="button" tabindex="0" title="展开侧栏（Ctrl+B）"
         aria-label="展开筛选侧栏"
         @click="toggleSidebar('shelf')"
         @keydown.enter.prevent="toggleSidebar('shelf')"
         @keydown.space.prevent="toggleSidebar('shelf')">
      <button class="side-toggle" tabindex="-1"><IconChevronRight :size="13" /></button>
      <span class="rail-label">筛选</span>
    </div>
    <div class="side-divider" title="拖动调整宽度，双击收起/展开"
         @pointerdown="e => startSidebarDrag('shelf', e)"
         @dblclick="toggleSidebar('shelf')" />
  </aside>
</template>

<script setup>
import { computed } from 'vue'
import { NSwitch, NButton } from 'naive-ui'
import { store, setR18 } from '../store'
import { catLabel, RATING_CAT } from '../constants'
import { sidebarWidth, toggleSidebar, startSidebarDrag } from '../sidebar'
import { IconStarFill, IconChevronLeft, IconChevronRight } from './icons'

const collapsed = computed(() => store.ui.sidebar.shelf)
const width = computed(() => sidebarWidth('shelf'))

const selectedCount = computed(() =>
  Object.values(store.filters).reduce((n, v) => n + v.length, 0))

// 系列名列表（按中文排序展示）
const seriesNames = computed(() =>
  (store.series || []).map(s => s.name).filter(Boolean)
    .sort((a, b) => a.localeCompare(b, 'zh')))

// 评分筛选：filters.rating 取连续值 [n..5]，语义为「n 星及以上」
const minRating = computed(() => {
  const vals = store.filters[RATING_CAT]
  return vals && vals.length ? 6 - vals.length : 0
})
function setRatingFilter(n) {
  if (minRating.value === n) { clearRatingFilter(); return }
  store.filters = {
    ...store.filters,
    [RATING_CAT]: Array.from({ length: 5 - n + 1 }, (_, i) => String(n + i)),
  }
}
function clearRatingFilter() {
  const { [RATING_CAT]: _drop, ...rest } = store.filters
  store.filters = rest
}

function toggle(cat, val) {
  const arr = store.filters[cat] || []
  const next = arr.includes(val) ? arr.filter(x => x !== val) : [...arr, val]
  if (next.length) store.filters = { ...store.filters, [cat]: next }
  else {
    const { [cat]: _drop, ...rest } = store.filters
    store.filters = rest
  }
}
function clearAll() { store.filters = {} }
</script>

<style scoped>
.sidebar {
  position: relative; flex: none;   /* 宽度由行内 style 绑定（收起/拖动联动 --sidebar-w） */
  padding: 12px 16px 18px;
  border-right: 1px solid var(--border);
  overflow-y: auto;
}
.sidebar.collapsed { overflow: hidden; padding: 0; }
.r18-row { display: flex; align-items: center; justify-content: space-between; margin-bottom: 18px; }
.r18-label { color: var(--ms-accent-text); font-size: 13px; font-weight: 600; }
.group { margin-bottom: 16px; }
.group-title {
  font-size: 11px; font-weight: 700; letter-spacing: 1.5px;
  opacity: .55; margin-bottom: 8px; text-transform: uppercase;
}
.chips { display: flex; flex-wrap: wrap; gap: 6px; }
.chip {
  padding: 3px 10px;
  border: 1px solid transparent;
  font-size: 12px; cursor: pointer; user-select: none;
  background: var(--chip-bg);
  transition: all .15s;
}
.chip:hover { border-color: var(--border-strong); }
.chip.active {
  background: var(--chip-bg);
  border-color: var(--ms-primary);
  color: var(--ms-primary);
}
.clear { margin-top: 8px; width: 100%; }
.stars { display: flex; align-items: center; gap: 2px; }
.star { cursor: pointer; color: var(--text3); opacity: .45; transition: color .15s, opacity .15s; }
.star:hover { opacity: .8; }
.star.on { color: var(--ms-star); opacity: 1; }
.star-clear { margin-left: 8px; font-size: 11px; opacity: .55; cursor: pointer; }
.star-clear:hover { opacity: 1; color: var(--ms-primary); }
</style>
