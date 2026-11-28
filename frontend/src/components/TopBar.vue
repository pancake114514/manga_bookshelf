<template>
  <!-- 整条顶栏均可拖动：按下后移交系统原生拖动（还原最大化/贴靠由系统处理），
       交互控件以 mousedown.stop 排除 -->
  <div class="topbar" @mousedown="barMouseDown">
    <!-- 虚拟框一：固定与默认侧栏等宽（228px），logo 左对齐；
         与侧栏收起/拖动状态解耦，顶栏布局恒定 -->
    <div class="tb-logo-box">
      <span class="logo">MangaShelf</span>
      <!-- 删除进行中提示：字号与搜索框文字一致（14px） -->
      <span v-if="store.deleting" class="del-busy">
        <n-spin :size="13" /> 正在删除
      </span>
    </div>
    <!-- 虚拟框二：内容区，搜索框左缘对齐第一列卡片左缘 -->
    <div class="tb-search-box">
      <div class="search-wrap">
        <n-input ref="searchEl" v-model:value="kw" class="search" round
                 placeholder="搜索对象名或标签…  (Ctrl+F)" clearable
                 @mousedown.stop @focus="suggestOpen = true" @blur="suggestOpen = false">
          <template #prefix><IconSearch :size="15" /></template>
        </n-input>
        <!-- 搜索建议：匹配标签值/系列名，标注类别；点击以该词发起搜索 -->
        <div v-if="suggestOpen && suggestions.length" class="suggest-panel">
          <button v-for="s in suggestions" :key="s.key" type="button" class="suggest-item"
                  @mousedown.stop.prevent="pickSuggestion(s)">
            <span class="suggest-type">{{ s.type }}</span>
            <span class="suggest-value">{{ s.value }}</span>
          </button>
        </div>
      </div>
      <div class="spacer" />
      <n-switch class="theme-switch" :value="store.theme === 'dark'" size="small" @mousedown.stop @update:value="toggleTheme">
        <template #checked><IconMoon :size="12" /></template>
        <template #unchecked><IconSun :size="12" /></template>
      </n-switch>
      <n-button @mousedown.stop @click="store.ui.library = true">
        <template #icon><IconLibrary :size="15" /></template>
        库管理
      </n-button>
      <n-button type="primary" @mousedown.stop @click="store.ui.import = true">
        <template #icon><IconFolderPlus :size="15" /></template>
        导入
      </n-button>
    </div>
    <!-- 窗口按钮并入顶栏行尾并贴住窗口右缘，取消独立标题栏条 -->
    <WindowControls class="tb-win-controls" />
  </div>
</template>

<script setup>
import { ref, computed, watch } from 'vue'
import { NInput, NButton, NSwitch, NSpin } from 'naive-ui'
import { store, toggleTheme } from '../store'
import { catLabel } from '../constants'
import { debounce } from '../utils'
import { barMouseDown } from '../windowState'
import { useHotkey } from '../composables/useHotkeys'
import WindowControls from './WindowControls.vue'
import {
  IconSearch, IconMoon, IconSun, IconLibrary, IconFolderPlus,
} from './icons'

const kw = ref(store.keyword)
const searchEl = ref(null)
const suggestOpen = ref(false)

const applyKeyword = debounce(v => {
  store.keyword = v
  if ((v || '').trim() && store.view.name === 'directory') {
    store.view = { name: 'shelf' }
  }
}, 200)
watch(kw, applyKeyword)
watch(() => store.keyword, v => {
  if (v !== kw.value) kw.value = v
})

// ── 搜索建议：当前输入匹配标签值与系列名，标注类别（作者/系列优先） ──
const suggestions = computed(() => {
  const q = kw.value.trim().toLowerCase()
  if (!q) return []
  const out = []
  for (const [cat, vals] of Object.entries(store.tagValues)) {
    if (cat === 'r18') continue
    for (const v of vals || []) {
      if (v.toLowerCase().includes(q)) out.push({ key: `t-${cat}-${v}`, type: catLabel(cat), value: v })
    }
  }
  for (const s of store.series || []) {
    const v = s.name
    if (v && v.toLowerCase().includes(q)) out.push({ key: `s-${v}`, type: '系列', value: v })
  }
  // 对象名也参与匹配：占位符承诺"搜索对象名或标签"，只给标签建议会让人以为功能没生效
  for (const o of store.catalog || []) {
    const v = o.name
    if (v && v.toLowerCase().includes(q)) out.push({ key: `o-${o.id}`, type: '对象', value: v })
  }
  const pri = { '作者': 0, '系列': 1 }
  // 同名（如对象名与作品标签同值）只保留第一条，避免列表里重复两行
  const seen = new Set()
  return out
    .sort((a, b) => (pri[a.type] ?? 2) - (pri[b.type] ?? 2))
    .filter(s => !seen.has(s.value) && seen.add(s.value))
    .slice(0, 8)
})

function pickSuggestion(s) {
  kw.value = s.value            // 触发 watch → store.keyword → 书架搜索
  if (store.view.name === 'directory') store.view = { name: 'shelf' }
  suggestOpen.value = false
}

useHotkey((e) => {
  if (!(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== 'f') return false
  e.preventDefault()
  searchEl.value?.focus()
  return true
}, { priority: 20, allowInInput: true })
</script>

<style scoped>
.topbar {
  /* relative 为搜索建议面板的绝对定位提供锚点 */
  position: relative;
  height: 58px; flex: none;
  display: flex; align-items: stretch;
  /* 窗口按钮贴住窗口右缘，不预留右侧空白 */
  border-bottom: 1px solid var(--border);
}
.tb-logo-box {
  flex: none; width: var(--sidebar-w);   /* 固定 228px，与侧栏宽度解耦（顶栏布局不随侧栏收起/拖动变化） */
  display: flex; align-items: center;
  padding-left: 18px;
  user-select: none;
}
.tb-search-box {
  flex: 1; min-width: 0;
  display: flex; align-items: center; gap: 12px;
  padding-left: var(--content-pad);
}
.logo { font-family: Georgia, serif; font-size: 17px; font-weight: 700; letter-spacing: .5px; }
/* 删除中提示：14px 与搜索框文字一致 */
.del-busy {
  display: inline-flex; align-items: center; gap: 5px;
  margin-left: 12px; font-size: 14px; color: var(--text2);
  user-select: none;
}
/* 搜索框：限制最宽 380，同时保底 200——窗口压到最小宽度时被压缩到不可用的程度 */
.search-wrap { position: relative; flex: 1; max-width: 380px; min-width: 200px; }
.search { width: 100%; }
/* 搜索建议面板：悬于搜索框正下方（瑞士扁平：直角、无阴影、强 hairline） */
.suggest-panel {
  position: absolute; top: 100%; left: 0; right: 0; margin-top: 6px; z-index: 60;
  background: var(--card, #fff);
  border: 1px solid var(--border-strong);
  overflow: hidden;
  user-select: none;
}
.suggest-item {
  display: flex; align-items: center; gap: 8px;
  width: 100%; border: none; background: transparent; text-align: left; font: inherit; color: inherit;
  padding: 7px 12px; font-size: 13px; cursor: pointer;
}
.suggest-item:hover { background: var(--chip-bg); }
.suggest-type {
  flex: none; font-size: 11px; padding: 1px 6px;
  background: var(--chip-bg); opacity: .85;
}
.suggest-value { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
/* 明暗切换开关：不可压缩，避免窄窗口时被挤压变形 */
.theme-switch { flex: none; }
.spacer { flex: 1; user-select: none; }
.tb-win-controls { margin-left: 12px; }
</style>
