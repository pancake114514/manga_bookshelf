import { computed, ref } from 'vue'
import { api, dialog } from '../api'
import { loadLibraryMeta } from '../store'
import { parseMangaName } from '../naming'
import { CATS } from '../constants'

/**
 * 批量文件夹导入状态机（扫描代际、取消令牌、逐项合并标签与执行队列）
 * @param {{ mode: import('vue').Ref<string | null>, show: import('vue').Ref<boolean>, errMsg: import('vue').Ref<string>, newTags: import('vue').Ref<Record<string, any>>, rating: import('vue').Ref<number>, message: any, onDone: () => void }} ctx
 */
export function useBatchImport(ctx) {
  const { mode, show, errMsg, newTags, rating, message, onDone } = ctx
  const batchEntries = ref([])
  const batchRunning = ref(false)
  const batchCancelled = ref(false)
  const batchResults = ref([])
  const batchIndex = ref(0)
  const batchTotal = ref(0)

  let scanGen = 0
  let batchRunId = 0
  let activeBatchToken = null

  const checkedCount = computed(() => batchEntries.value.filter(e => e.checked).length)
  const batchProgress = computed(() =>
    batchTotal.value ? Math.round((batchIndex.value / batchTotal.value) * 100) : 0)

  function resetBatchScan() {
    scanGen++
    batchEntries.value = []
  }

  function resetBatchState() {
    if (activeBatchToken) activeBatchToken.cancelled = true
    activeBatchToken = null
    batchRunId++
    resetBatchScan()
    batchResults.value = []
    batchIndex.value = 0
    batchTotal.value = 0
    batchRunning.value = false
    batchCancelled.value = false
  }

  function resetBatchProgress() {
    resetBatchScan()
    batchResults.value = []
    batchIndex.value = 0
    batchTotal.value = 0
  }

  async function addEntries(paths) {
    const myScan = ++scanGen
    const existing = new Set(batchEntries.value.map(e => e.path))
    const added = []
    for (const p of paths) {
      if (myScan !== scanGen) return
      if (existing.has(p)) continue
      existing.add(p)
      let count = 0
      let count_error = null
      try {
        count = await api.countImages(p)
      } catch (e) {
        count_error = e.message || String(e)
      }
      if (myScan !== scanGen) return
      const folder = p.split(/[\\/]/).filter(Boolean).pop() || p
      const parsed = parseMangaName(folder)
      added.push({
        path: p,
        folder,
        image_count: count,
        count_error,
        name: parsed.full || folder,
        checked: count > 0,
      })
    }
    if (myScan !== scanGen) return
    if (!added.length) { errMsg.value = '所选文件夹已在清单中'; return }
    batchEntries.value = [...batchEntries.value, ...added]
  }

  async function openBatchPicker() {
    const dirs = await dialog.pickDirs('选择多个漫画文件夹（可按住 Ctrl 多选）')
    if (!dirs.length) {
      if (mode.value === 'batch') mode.value = null
      return
    }
    await addEntries(dirs)
  }

  function mergeBatchTags(entry) {
    const parsed = parseMangaName(entry.folder)
    const tags = {}
    for (const cat of CATS) {
      const merged = new Set()
      if (parsed[cat]) merged.add(parsed[cat])
      for (const v of newTags.value[cat] || []) merged.add(v)
      if (merged.size) tags[cat] = [...merged]
    }
    if (newTags.value.r18 === true) tags.r18 = true
    if (rating.value) tags.rating = [String(rating.value)]
    return tags
  }

  async function runBatch() {
    const items = batchEntries.value.filter(e => e.checked)
    if (!items.length) { errMsg.value = '请至少勾选一个子文件夹'; return }
    const myRun = ++batchRunId
    const token = { cancelled: false }
    activeBatchToken = token
    batchRunning.value = true
    batchCancelled.value = false
    batchResults.value = []
    batchIndex.value = 0
    batchTotal.value = items.length
    for (const e of items) {
      if (token.cancelled || batchCancelled.value || myRun !== batchRunId || !show.value) break
      const displayName = e.name.trim() || e.folder
      try {
        const check = await api.validateName(displayName)
        if (!check.ok) throw new Error(check.error)
        await api.importDirectory({
          source_dir: e.path,
          name: displayName,
          tags: mergeBatchTags(e),
          is_new: true,
        })
        if (token.cancelled || myRun !== batchRunId) return
        batchResults.value.push({ folder: displayName, ok: true })
      } catch (err) {
        if (token.cancelled || myRun !== batchRunId) return
        batchResults.value.push({ folder: displayName, ok: false, error: err.message })
      }
      batchIndex.value++
    }
    if (token.cancelled || myRun !== batchRunId) return
    if (activeBatchToken === token) activeBatchToken = null
    batchRunning.value = false
    loadLibraryMeta()
    onDone()
    const okN = batchResults.value.filter(r => r.ok).length
    const failN = batchResults.value.length - okN
    if (batchCancelled.value) {
      message.info(`已停止：成功 ${okN}，失败 ${failN}，剩余未导入`)
    } else if (failN === 0) {
      message.success(`批量导入完成：${okN} 个全部成功`)
    } else {
      message.warning(`批量导入结束：成功 ${okN}，失败 ${failN}（详见列表）`)
    }
  }

  return {
    batchEntries,
    batchRunning,
    batchCancelled,
    batchResults,
    batchProgress,
    checkedCount,
    openBatchPicker,
    resetBatchScan,
    resetBatchState,
    resetBatchProgress,
    runBatch,
  }
}
