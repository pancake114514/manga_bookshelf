import { computed, ref } from 'vue'
import { api } from '../api'
import { store } from '../store'

/**
 * 阅读器书签状态、进度条刻度计算与行内编辑 CRUD
 * @param {{ reader: any, index: import('vue').Ref<number>, double: import('vue').Ref<boolean>, rtl: import('vue').Ref<boolean>, total: number, message: any, isUnmounted: () => boolean }} ctx
 */
export function useReaderBookmarks(ctx) {
  const { reader, index, double, rtl, total, message, isUnmounted } = ctx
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
      if (isUnmounted()) return
      bookmarks.value = list
      syncDirectoryBookmarks()
    } catch {
      if (!isUnmounted()) bookmarks.value = []
    }
  }

  function visibleBookmarkPages() {
    const i = index.value
    return double.value && i > 0 && i + 1 < total ? [i, i + 1] : [i]
  }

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

  function tickStyle(p) {
    const pos = total > 1 ? (p / (total - 1)) * 100 : 0
    return {
      [rtl.value ? 'right' : 'left']: `calc(20px + (100% - 40px) * ${pos / 100})`,
      transform: rtl.value ? 'translateX(50%)' : 'translateX(-50%)',
    }
  }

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
        obj_id: reader.obj.id,
        page_idx: b.page_idx,
        note: editNote.value.trim() || null,
      })
      bookmarks.value = bookmarks.value.map(x => x.page_idx === row.page_idx ? row : x)
      syncDirectoryBookmarks()
    } catch (e) {
      message.error(`保存备注失败：${e?.message || e}`)
    }
    editingId.value = null
    editNote.value = ''
  }

  async function removeBm(b) {
    try {
      await api.removeBookmark(b.id)
      bookmarks.value = bookmarks.value.filter(x => x.id !== b.id)
      syncDirectoryBookmarks()
    } catch (e) {
      message.error(`删除书签失败：${e?.message || e}`)
    }
  }

  return {
    bookmarks,
    editingId,
    editNote,
    currentBookmark,
    loadBookmarks,
    toggleBookmark,
    tickStyle,
    startEdit,
    cancelEdit,
    saveEdit,
    removeBm,
  }
}
