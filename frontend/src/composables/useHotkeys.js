import { onMounted, onUnmounted } from 'vue'

/**
 * 判断事件源是否处于文本输入控件中
 * @param {EventTarget | null} target
 * @returns {boolean}
 */
export function isEditableTarget(target) {
  if (!target || typeof target !== 'object') return false
  const el = /** @type {{ tagName?: string, isContentEditable?: boolean }} */ (target)
  const tag = (el.tagName || '').toUpperCase()
  return tag === 'INPUT' || tag === 'TEXTAREA' || Boolean(el.isContentEditable)
}

/**
 * 按优先级降序排列快捷键处理器；同优先级按注册顺序稳定保持
 * @template {{ priority: number, order?: number }} T
 * @param {T[]} list
 * @returns {T[]}
 */
export function sortHotkeyEntries(list) {
  return [...list].sort((a, b) => {
    const diff = (b.priority || 0) - (a.priority || 0)
    if (diff !== 0) return diff
    return (a.order || 0) - (b.order || 0)
  })
}

/** @type {Array<{ id: number, order: number, priority: number, allowInInput: boolean, allowInModal: boolean, handler: (e: KeyboardEvent) => boolean | void }>} */
let registry = []
let nextId = 0
let listening = false

/** @param {KeyboardEvent} e */
function dispatchKeydown(e) {
  if (!registry.length) return
  const modalOpen = typeof document !== 'undefined'
    && Boolean(document.querySelector('.n-modal-mask, .n-dialog'))
  const editable = isEditableTarget(e.target)
  for (const entry of sortHotkeyEntries(registry)) {
    if (modalOpen && !entry.allowInModal) continue
    if (editable && !entry.allowInInput) continue
    if (entry.handler(e) === true) break
  }
}

/**
 * 注册集中式全局快捷键处理器，按组件生命周期自动挂/卸，避免多处 window 监听相互冲突。
 * handler 返回 `true` 表示事件已消费，停止向下派发给低优先级处理器。
 *
 * @param {(e: KeyboardEvent) => boolean | void} handler
 * @param {{ priority?: number, allowInInput?: boolean, allowInModal?: boolean }} [options]
 */
export function useHotkey(handler, options = {}) {
  const { priority = 0, allowInInput = false, allowInModal = false } = options
  let myId = 0

  onMounted(() => {
    myId = ++nextId
    registry.push({ id: myId, order: myId, priority, allowInInput, allowInModal, handler })
    if (!listening && typeof window !== 'undefined') {
      window.addEventListener('keydown', dispatchKeydown)
      listening = true
    }
  })

  onUnmounted(() => {
    registry = registry.filter(item => item.id !== myId)
    if (!registry.length && listening && typeof window !== 'undefined') {
      window.removeEventListener('keydown', dispatchKeydown)
      listening = false
    }
  })
}
