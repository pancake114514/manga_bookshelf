import { computed, nextTick, ref } from 'vue'
import { api } from '../api'

export const ZOOMS = ['fit', 'width', 'original']
const CFG_ZOOM = 'ui_reader_zoom'

/**
 * 阅读器缩放（fit/width/original/free）、Ctrl+滚轮锚点缩放、自由拖拽平移与点击/滚轮翻页
 * @param {{ double: import('vue').Ref<boolean>, rtl: import('vue').Ref<boolean>, next: () => void, prev: () => void, onZoomTouched: () => void }} ctx
 */
export function useReaderViewport(ctx) {
  const { double, rtl, next, prev, onZoomTouched } = ctx
  const zoom = ref('fit')
  const zoomPct = ref(100)
  const naturalW = ref(0)
  const naturalLW = ref(0)
  const naturalRW = ref(0)
  const stageEl = ref(null)
  const isPanning = ref(false)

  function setZoom(z) {
    if (!ZOOMS.includes(z)) return
    onZoomTouched()
    zoom.value = z
    api.setConfig(CFG_ZOOM, z).catch(() => {})
  }

  function freeWidth(natural, pct) {
    return natural ? { width: `${Math.round((natural * pct) / 100)}px` } : undefined
  }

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
    const anchor = {
      x: (stage.scrollLeft + cx) / Math.max(1, stage.scrollWidth),
      y: (stage.scrollTop + cy) / Math.max(1, stage.scrollHeight),
    }
    if (zoom.value !== 'free') {
      const img = stage.querySelector('img')
      const base = img && img.naturalWidth ? (img.clientWidth / img.naturalWidth) * 100 : 100
      onZoomTouched()
      zoom.value = 'free'
      zoomPct.value = clampPct(Math.round(base))
    }
    zoomPct.value = clampPct(zoomPct.value + (e.deltaY < 0 ? 10 : -10))
    await nextTick()
    stage.scrollLeft = anchor.x * stage.scrollWidth - cx
    stage.scrollTop = anchor.y * stage.scrollHeight - cy
  }

  let panState = null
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

  let lastWheelNav = 0
  function onWheel(e) {
    if (e.ctrlKey) return ctrlZoom(e)
    if (zoom.value !== 'fit') return
    const now = performance.now()
    if (now - lastWheelNav < 75) return
    if (e.deltaY !== 0) { lastWheelNav = now; e.deltaY > 0 ? next() : prev(); return }
    if (e.deltaX === 0) return
    lastWheelNav = now
    ;(e.deltaX > 0) !== rtl.value ? next() : prev()
  }

  function applySingleNaturalWidth(w) {
    naturalW.value = w
  }

  function applySpreadNaturalWidths(lw, rw) {
    naturalLW.value = lw
    naturalRW.value = rw
    naturalW.value = (rtl.value ? rw : lw) || lw || rw || 0
  }

  return {
    zoom,
    zoomPct,
    double,
    stageEl,
    isPanning,
    freeStyle,
    freeStyleLeft,
    freeStyleRight,
    setZoom,
    onStagePointerDown,
    onStagePointerMove,
    onStagePointerUp,
    onStagePointerCancel,
    onStageDblClick,
    onWheel,
    applySingleNaturalWidth,
    applySpreadNaturalWidths,
  }
}
