import { ref } from 'vue'
import { win } from './api'

// 最大化与全屏状态共享（供 EdgeResize 隐藏热区、WindowControls 切换图标）
export const maximized = ref(false)
export const fullscreen = ref(false)

export async function syncMaximized() {
  const [isMax, isFs] = await Promise.all([win.isMaximized(), win.isFullscreen()])
  maximized.value = isMax
  fullscreen.value = isFs
}

// 顶栏按下：Tauri 原生 startDragging 替代 pywebview 三段式手动拖动。
// 双击切换最大化由原生处理（Tauri 窗口管理器支持）。
let lastDown = 0
let lastDownX = 0
let lastDownY = 0

export async function barMouseDown(ev) {
  if (ev.button !== 0) return
  const now = Date.now()
  const nearPrev = Math.hypot(ev.clientX - lastDownX, ev.clientY - lastDownY) <= 6
  const isDbl = now - lastDown < 450 && nearPrev
  if (isDbl) {
    lastDown = 0
    maximized.value = await win.toggleMaximize()
    return
  }
  lastDown = now
  lastDownX = ev.clientX
  lastDownY = ev.clientY

  // Tauri startDragging 接管拖动，系统原生 Snap Assist 自动生效
  await win.startDrag()
  // 拖动结束后同步最大化状态（可能通过贴靠改变）
  setTimeout(syncMaximized, 100)
}
