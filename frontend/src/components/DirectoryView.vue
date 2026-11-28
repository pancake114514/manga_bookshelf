<template>
  <main ref="dirViewEl" class="dir-view" v-if="detail" @scroll="onDirScroll">
    <div class="info-bar">
      <n-button size="small" @click="back"><IconBack :size="14" /> 书架</n-button>
      <div class="info-row">
        <!-- 封面加载失败（无封面/文件缺失）时隐藏整块，显示底色空白而非破碎图标 -->
        <div v-if="coverOk" class="cover-wrap">
          <img class="cover" :src="detail.cover_url" alt="" @error="coverOk = false">
        </div>
        <div class="meta">
          <div class="title-row">
            <h2 class="title">{{ detail.name }}</h2>
            <n-button v-if="detail.images?.length" type="primary" @click="continueRead"><IconPlay :size="13" /> 继续阅读</n-button>
          </div>
          <div v-if="detail.series_name" class="series-line">
            {{ detail.series_name }}<template v-if="detail.volume != null"> · 第 {{ detail.volume }} 卷</template>
          </div>
          <div class="rate-row">
            <n-rate size="small" clearable :value="rating" @update:value="rate" />
          </div>
          <div v-for="(vals, cat) in tagRows" :key="cat" class="tag-row">
            <span class="cat">{{ catLabel(cat) }}：</span>
            <span v-for="v in vals" :key="v" class="tag"
                  :class="{ clickable: cat !== 'r18' }"
                  :title="cat !== 'r18' ? '点击筛选含此标签的对象' : ''"
                  @click="cat !== 'r18' && filterTag(cat, v)">{{ v }}</span>
          </div>
          <span v-if="!hasTags" class="no-tag">暂无标签</span>
        </div>
      </div>
    </div>

    <div class="grid-wrap">
      <div class="thumb-grid">
        <div v-for="(img, i) in visibleImages" :key="img.id" class="thumb-card"
             role="button" tabindex="0"
             :aria-label="`打开第 ${i + 1} 页：${img.filename}`"
             @dblclick="openAt(i)"
             @keydown.enter.prevent="openAt(i)"
             @keydown.space.prevent="openAt(i)">
          <!-- 该页书签标记 -->
          <span v-if="bmSet.has(i)" class="bm-badge" title="已加书签"><IconBookmark :size="10" /></span>
          <img :src="img.thumb_url" loading="lazy" alt="">
          <span class="fname">{{ img.filename }}</span>
        </div>
      </div>
      <div ref="dirSentinelEl" class="dir-sentinel" aria-hidden="true" />
    </div>
  </main>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { NButton, NRate, useMessage } from 'naive-ui'
import { api } from '../api'
import { store, loadDirectoryBookmarks } from '../store'
import { catLabel } from '../constants'
import { IconBack, IconPlay, IconBookmark } from './icons'
import { useGridReflow } from '../composables/useGridReflow'

const DIR_RENDER_INITIAL = 120
const DIR_RENDER_BATCH = 120

const props = defineProps({ obj: { type: Object, required: true } })
const message = useMessage()
const detail = computed(() => props.obj)
const dirViewEl = ref(null)
const dirSentinelEl = ref(null)
const dirRenderCount = ref(DIR_RENDER_INITIAL)
const visibleImages = computed(() => (props.obj?.images || []).slice(0, dirRenderCount.value))

// 缩略图网格随窗口/侧栏宽度变化平滑重排
const { sync: syncThumbLayout } = useGridReflow(dirViewEl, '.thumb-card')
watch([() => props.obj?.id, () => props.obj?.images?.length], () => {
  dirRenderCount.value = DIR_RENDER_INITIAL
  syncThumbLayout()
})
watch(dirRenderCount, () => {
  syncThumbLayout({ preserveActive: true })
})

function onDirScroll(e) {
  const totalImgs = props.obj?.images?.length || 0
  if (dirRenderCount.value >= totalImgs) return
  const el = e.currentTarget
  if (el.scrollTop + el.clientHeight >= el.scrollHeight - 600) {
    dirRenderCount.value += DIR_RENDER_BATCH
  }
}

let dirObserver = null
onMounted(() => {
  if (typeof IntersectionObserver !== 'undefined' && dirSentinelEl.value) {
    dirObserver = new IntersectionObserver(entries => {
      const totalImgs = props.obj?.images?.length || 0
      if (entries.some(e => e.isIntersecting) && dirRenderCount.value < totalImgs) {
        dirRenderCount.value += DIR_RENDER_BATCH
      }
    }, { root: dirViewEl.value, rootMargin: '600px' })
    dirObserver.observe(dirSentinelEl.value)
  }
})
onUnmounted(() => {
  dirObserver?.disconnect()
  dirObserver = null
})

// 与 DirectorySidebar 共享同一份书签状态，由 store 代际守卫同步加载
const bmSet = computed(() => new Set(store.directoryBookmarks.map(b => b.page_idx)))
watch(() => props.obj.id, id => loadDirectoryBookmarks(id), { immediate: true })

// 封面可用性：加载失败置 false 隐藏 img；封面 URL 变化（换图）时复位重试
const coverOk = ref(true)
watch(() => props.obj.cover_url, () => { coverOk.value = true })

const rating = computed(() => Number(props.obj.tags?.rating?.[0] || 0))

const tagRows = computed(() => {
  const tags = props.obj.tags || {}
  const rows = {}
  for (const [cat, vals] of Object.entries(tags)) {
    if (cat === 'r18') {
      if (vals) rows.r18 = ['R-18']
    } else if (cat === 'rating') {
      continue                   // 评分用星星组件展示
    } else if (Array.isArray(vals) && vals.length) {
      rows[cat] = vals
    } else if (vals) {
      rows[cat] = [String(vals)]
    }
  }
  return rows
})
const hasTags = computed(() => Object.keys(tagRows.value).length > 0)

async function rate(v) {
  const tags = { ...props.obj.tags }
  if (v) tags.rating = [String(v)]
  else delete tags.rating
  try {
    await api.updateObject(props.obj.id, { tags })
    if (store.directory?.obj?.id === props.obj.id) {
      store.directory.obj.tags = tags        // 就地更新，界面即时生效
    }
  } catch (e) { message.error(`评分保存失败：${e?.message || e}`) }
}

// 点击标签 → 作为筛选条件回到书架
function filterTag(cat, val) {
  store.filters = { ...store.filters, [cat]: [val] }
  store.view = { name: 'shelf' }
}

function back() { store.view = { name: 'shelf' } }
function openAt(idx) {
  store.reader = { obj: props.obj, images: props.obj.images, index: idx, from: 'directory' }
  store.view = { name: 'reader' }
}
function continueRead() {
  openAt(Math.min(props.obj.last_read_idx || 0, props.obj.images.length - 1))
}
</script>

<style scoped>
/* 整页滚动：内容在粘性顶栏下方向下滑入其磨砂区（原 grid-wrap 独立滚动已并入） */
.dir-view { flex: 1; display: flex; flex-direction: column; min-height: 0; overflow-y: auto; }
/* 顶栏：粘性吸附实底栏，hairline 底边分隔（渐熔已移除，扁平纪律） */
.info-bar {
  position: sticky; top: 0; z-index: 20; flex: none;
  padding: 14px 20px 16px;
  background: var(--bg);
  border-bottom: 1px solid var(--border);
}
.info-row { display: flex; gap: 16px; margin-top: 12px; }
/* 封面：等比缩小为 140×196（5:7） */
.cover-wrap {
  position: relative; flex: none;
  width: 140px; aspect-ratio: 5 / 7;
  overflow: hidden;
  background: var(--chip-bg, rgba(128,128,128,.12));
}
.cover { width: 100%; height: 100%; object-fit: cover; display: block; }
.meta { flex: 1; min-width: 0; }
.rate-row { margin-top: 8px; line-height: 1; }
.title-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
.title { font-size: 20px; font-weight: 700; word-break: break-all; }
.series-line { margin-top: 6px; font-size: 13px; opacity: .6; }
.tag-row { display: flex; gap: 6px; margin-top: 8px; align-items: center; flex-wrap: wrap; }
.cat { font-size: 12px; opacity: .55; }
.tag {
  font-size: 11px; padding: 2px 8px;
  background: var(--chip-bg);
}
.tag.clickable { cursor: pointer; transition: background .15s, color .15s; }
.tag.clickable:hover { background: var(--ms-primary); color: #fff; }
.no-tag { font-size: 12px; opacity: .5; }
.grid-wrap { flex: none; padding: 20px; }   /* 滚动已上移至 .dir-view，此处只留内边距 */
.dir-sentinel { height: 1px; pointer-events: none; }
.thumb-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, 150px);   /* 固定列宽，不随窗口伸缩 */
  gap: 12px;
}
.thumb-card {
  border: 1px solid var(--border, rgba(128,128,128,.2));
  overflow: hidden; cursor: pointer;
  transition: border-color .15s;
  position: relative;
}
/* 书签标记：卡片右上角小角标（强调红） */
.bm-badge {
  position: absolute; top: 4px; right: 4px; z-index: 2;
  display: inline-flex; align-items: center; justify-content: center;
  width: 16px; height: 16px;
  background: var(--ms-primary); color: #fff;
  pointer-events: none;
}
.thumb-card:hover { border-color: var(--border-strong); }
.thumb-card img {
  width: 100%; aspect-ratio: 1; object-fit: cover; display: block;
  background: var(--chip-bg, rgba(128,128,128,.12));
}
.fname {
  display: block; padding: 5px 8px; font-size: 10px; opacity: .6;
  font-family: Georgia, serif;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
</style>
