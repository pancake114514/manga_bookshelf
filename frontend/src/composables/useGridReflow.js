import { nextTick, onUnmounted, watch } from 'vue'
import { computeReflowDelta, readTranslate } from '../reflow'

/**
 * 为自适应多列网格提供平滑的 FLIP 重排位移动画（窗口缩放、侧栏折叠/拖动、密度切换、分组折叠、R-18 显隐切换）。
 * 全程只做「单批 DOM 读取 → 单批 WAAPI 合成层动画写入」，避免读写交替触发强制同步回流。
 *
 * @param {import('vue').Ref<HTMLElement | null>} scrollElRef 滚动容器 ref
 * @param {string} selector 参与重排动画的子元素选择器
 * @param {{ isPaused?: () => boolean, duration?: number, easing?: string }} [options]
 */
export function useGridReflow(scrollElRef, selector, options = {}) {
  /** @type {Map<Element, { x: number, y: number }>} */
  let prevLayout = new Map()
  /** @type {Map<Element, Animation>} */
  const activeAnims = new Map()
  /** @type {Map<Element, Animation>} */
  const activeFadeAnims = new Map()
  let lastScroll = { x: 0, y: 0 }
  /** @type {ResizeObserver | null} */
  let resizeObserver = null
  /** @type {HTMLElement | null} */
  let boundEl = null
  let unmounted = false

  function prefersReducedMotion() {
    return typeof window !== 'undefined'
      && typeof window.matchMedia === 'function'
      && window.matchMedia('(prefers-reduced-motion: reduce)').matches
  }

  function cancelAllAnimations() {
    for (const anim of activeAnims.values()) {
      anim.cancel()
    }
    activeAnims.clear()
    for (const anim of activeFadeAnims.values()) {
      anim.cancel()
    }
    activeFadeAnims.clear()
  }

  function onScroll() {
    if (!boundEl) return
    lastScroll = { x: boundEl.scrollLeft, y: boundEl.scrollTop }
  }

  /**
   * 单批读取并可选发起 FLIP 动画。
   * @param {boolean} animate
   * @param {{ enterNew?: boolean, preserveActive?: boolean }} [opts]
   */
  function measureAndApply(animate, opts = {}) {
    const scrollEl = boundEl
    if (!scrollEl || unmounted) return

    const { enterNew = false, preserveActive = false } = opts
    const paused = options.isPaused?.() || prefersReducedMotion()
    const scrollShift = {
      x: scrollEl.scrollLeft - lastScroll.x,
      y: scrollEl.scrollTop - lastScroll.y,
    }
    lastScroll = { x: scrollEl.scrollLeft, y: scrollEl.scrollTop }

    if (paused || (!animate && !preserveActive)) {
      cancelAllAnimations()
    }

    // ── 单批读取：视口、容器滚动原点、各元素几何与即时 transform ──
    const sRect = scrollEl.getBoundingClientRect()
    const originX = sRect.left - scrollEl.scrollLeft
    const originY = sRect.top - scrollEl.scrollTop
    const visMinY = sRect.top - sRect.height
    const visMaxY = sRect.bottom + sRect.height

    const nodes = scrollEl.querySelectorAll(selector)
    /** @type {Map<Element, { x: number, y: number }>} */
    const nextLayout = new Map()
    /** @type {Array<{ el: Element, dx: number, dy: number }>} */
    const toAnimate = []
    /** @type {Element[]} */
    const toFadeIn = []

    for (const el of nodes) {
      const r = el.getBoundingClientRect()
      // 跳过 v-show 隐藏或尚未参与布局的 0×0 节点
      if (r.width <= 0 || r.height <= 0) continue

      const t = activeAnims.has(el)
        ? readTranslate(getComputedStyle(el).transform)
        : { x: 0, y: 0 }

      const newPos = {
        x: (r.left - t.x) - originX,
        y: (r.top - t.y) - originY,
      }
      nextLayout.set(el, newPos)

      if (!animate || paused) continue
      const oldPos = prevLayout.get(el)
      if (!oldPos) {
        if (enterNew && r.bottom >= visMinY && r.top <= visMaxY) {
          toFadeIn.push(el)
        }
        continue
      }

      const { dx, dy, moved } = computeReflowDelta(oldPos, newPos, t, scrollShift)
      if (!moved) continue

      const newTop = r.top - t.y
      const newBottom = r.bottom - t.y
      const oldTop = newTop + dy
      const oldBottom = newBottom + dy
      const nearViewport =
        (newBottom >= visMinY && newTop <= visMaxY)
        || (oldBottom >= visMinY && oldTop <= visMaxY)
      if (!nearViewport) {
        activeAnims.get(el)?.cancel()
        activeAnims.delete(el)
        continue
      }

      toAnimate.push({ el, dx, dy })
    }

    prevLayout = nextLayout

    if (!toAnimate.length && !toFadeIn.length) return

    // ── 单批写入：启动合成层 transform / opacity 补间 ──
    const duration = options.duration ?? 280
    const easing = options.easing ?? 'cubic-bezier(0.22, 1, 0.36, 1)'
    for (const { el, dx, dy } of toAnimate) {
      const prevAnim = activeAnims.get(el)
      if (prevAnim) prevAnim.cancel()
      if (typeof el.animate !== 'function') continue
      const anim = el.animate(
        [
          { transform: `translate3d(${dx}px, ${dy}px, 0)` },
          { transform: 'translate3d(0, 0, 0)' },
        ],
        { duration, easing },
      )
      activeAnims.set(el, anim)
      const cleanup = () => {
        if (activeAnims.get(el) === anim) activeAnims.delete(el)
      }
      anim.onfinish = cleanup
      anim.oncancel = cleanup
    }
    for (const el of toFadeIn) {
      const prevFade = activeFadeAnims.get(el)
      if (prevFade) prevFade.cancel()
      if (typeof el.animate !== 'function') continue
      const anim = el.animate(
        [{ opacity: 0 }, { opacity: 1 }],
        { duration, easing },
      )
      activeFadeAnims.set(el, anim)
      const cleanup = () => {
        if (activeFadeAnims.get(el) === anim) activeFadeAnims.delete(el)
      }
      anim.onfinish = cleanup
      anim.oncancel = cleanup
    }
  }

  function bindElement(el) {
    if (boundEl === el) return
    if (boundEl) {
      boundEl.removeEventListener('scroll', onScroll)
      resizeObserver?.disconnect()
      resizeObserver = null
      cancelAllAnimations()
      prevLayout = new Map()
    }
    boundEl = el
    if (!el) return
    lastScroll = { x: el.scrollLeft, y: el.scrollTop }
    el.addEventListener('scroll', onScroll, { passive: true })
    if (typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(() => {
        measureAndApply(prevLayout.size > 0)
      })
      resizeObserver.observe(el)
    }
    nextTick(() => measureAndApply(false))
  }

  watch(scrollElRef, el => bindElement(el), { immediate: true, flush: 'post' })

  onUnmounted(() => {
    unmounted = true
    bindElement(null)
  })

  /**
   * 列表变更或入场过渡结束时同步基线，不播放重排位移
   * @param {{ enterNew?: boolean, preserveActive?: boolean }} [opts]
   */
  async function sync(opts) {
    await nextTick()
    measureAndApply(false, opts)
  }

  /**
   * 同步抓取当前网格布局基线（不等待 nextTick）
   * @param {{ enterNew?: boolean, preserveActive?: boolean }} [opts]
   */
  function syncNow(opts) {
    measureAndApply(false, opts)
  }

  /**
   * 在不改变容器宽度的布局变更（如切换密度、折叠系列组、切换 R-18）后显式执行一次 FLIP
   * @param {{ enterNew?: boolean, preserveActive?: boolean }} [opts]
   */
  async function animateReflow(opts) {
    await nextTick()
    measureAndApply(prevLayout.size > 0 || Boolean(opts?.enterNew), opts)
  }

  return { sync, syncNow, animateReflow }
}
