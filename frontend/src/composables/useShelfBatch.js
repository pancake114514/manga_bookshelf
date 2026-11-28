import { computed, ref, h } from 'vue'
import { NCheckbox } from 'naive-ui'
import { api } from '../api'
import { store, loadLibraryMeta } from '../store'
import { CATS } from '../constants'

/**
 * 书架多选状态与批量打标 / 批量删除逻辑
 * @param {{ shown: import('vue').Ref<any[]>, message: any, dialog: any, onAfterDelete: () => void }} ctx
 */
export function useShelfBatch(ctx) {
  const { shown, message, dialog, onAfterDelete } = ctx
  const selectMode = ref(false)
  const selected = ref(new Set())
  const batchShow = ref(false)
  const batchTags = ref({})
  const batchBusy = ref(false)
  const batchProgress = ref('')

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
        o.tags = tags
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
    let ok = 0
    let fail = 0
    const warns = []
    store.deleting++
    try {
      for (const o of objs) {
        try {
          const res = await api.deleteObject(o.id, deleteFiles)
          if (res?.warnings?.length) warns.push(...res.warnings)
          ok++
        } catch {
          fail++
        }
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
    onAfterDelete()
  }

  const allSelected = computed(() => shown.value.length > 0 && selected.value.size === shown.value.length)

  return {
    selectMode,
    selected,
    allSelected,
    batchShow,
    batchTags,
    batchBusy,
    batchProgress,
    enterSelect,
    exitSelect,
    toggleSelect,
    toggleAll,
    openBatchTag,
    runBatchTag,
    confirmBatchDelete,
  }
}
