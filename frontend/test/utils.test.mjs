import { readProgressPct, debounce } from '../src/utils.js'
import { isEditableTarget, sortHotkeyEntries } from '../src/composables/useHotkeys.js'

let passed = 0
let failed = 0

function check(desc, cond) {
  if (cond) {
    passed++
  } else {
    console.error(`FAIL: ${desc}`)
    failed++
  }
}

// 1. readProgressPct（含单页对象 100% 口径统一）
check('readProgressPct image_count=0 -> 0', readProgressPct({ image_count: 0, last_read_idx: 0 }) === 0)
check('readProgressPct image_count=1 -> 100', readProgressPct({ image_count: 1, last_read_idx: 0 }) === 100)
check('readProgressPct image_count=2 idx=0 -> 0', readProgressPct({ image_count: 2, last_read_idx: 0 }) === 0)
check('readProgressPct image_count=2 idx=1 -> 100', readProgressPct({ image_count: 2, last_read_idx: 1 }) === 100)
check('readProgressPct image_count=11 idx=5 -> 50', readProgressPct({ image_count: 11, last_read_idx: 5 }) === 50)
check('readProgressPct clamps idx beyond last page', readProgressPct({ image_count: 5, last_read_idx: 20 }) === 100)

// 2. useHotkeys 纯函数校验
check('isEditableTarget detects INPUT/TEXTAREA/contentEditable',
  isEditableTarget({ tagName: 'INPUT' }) === true
  && isEditableTarget({ tagName: 'textarea' }) === true
  && isEditableTarget({ tagName: 'DIV', isContentEditable: true }) === true
  && isEditableTarget({ tagName: 'DIV', isContentEditable: false }) === false
  && isEditableTarget(null) === false)

const sorted = sortHotkeyEntries([
  { id: 'app', priority: 10, order: 1 },
  { id: 'reader', priority: 50, order: 2 },
  { id: 'shelf', priority: 30, order: 3 },
  { id: 'shelf2', priority: 30, order: 4 },
])
check('sortHotkeyEntries orders high-to-low with stable order tie-break',
  sorted.map(x => x.id).join(',') === 'reader,shelf,shelf2,app')

// 3. debounce 节流合并
let count = 0
let lastArg = null
const debounced = debounce(v => { count++; lastArg = v }, 20)
debounced('a')
debounced('b')
await new Promise(r => setTimeout(r, 45))
check('debounce coalesces rapid calls to latest value', count === 1 && lastArg === 'b')

console.log(`${passed} passed, ${failed} failed`)
if (failed) process.exit(1)
console.log('ALL PASS')
