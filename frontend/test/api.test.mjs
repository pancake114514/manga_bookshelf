import { ApiError, normalizeIpcError } from '../src/errors.js'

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

// 1. 裸字符串拒绝（Tauri v2 默认 Err(String) 形态）
{
  const err = normalizeIpcError('对象不存在')
  check('string -> ApiError instance', err instanceof ApiError && err instanceof Error)
  check('string -> message preserved', err.message === '对象不存在')
  check('string -> default code INTERNAL', err.code === 'INTERNAL')
}

// 2. 结构化 AppError 对象（{ code, message }）
{
  const err = normalizeIpcError({ code: 'PERMISSION_DENIED', message: '越出图库目录' })
  check('object -> message preserved', err.message === '越出图库目录')
  check('object -> code preserved', err.code === 'PERMISSION_DENIED')
}

// 3. 原生 Error 与 ApiError 透传
{
  const orig = new ApiError('已规范化', 'NOT_FOUND')
  check('ApiError -> identity', normalizeIpcError(orig) === orig)

  const nativeErr = normalizeIpcError(new Error('原生错误'))
  check('Error -> message preserved', nativeErr.message === '原生错误')
  check('Error -> code INTERNAL', nativeErr.code === 'INTERNAL')
}

// 4. 空值兜底
{
  const nullErr = normalizeIpcError(null)
  check('null -> fallback message', nullErr.message === '未知错误')
  const emptyErr = normalizeIpcError('')
  check('empty string -> fallback message', emptyErr.message === '未知错误')
}

// 5. seriesVolumes IPC 参数契约（默认关闭 R18 隔离，显式传 true 时放行）
{
  const prevWin = globalThis.window
  const prevTauri = globalThis.__TAURI_INTERNALS__
  const calls = []
  globalThis.window = globalThis
  globalThis.__TAURI_INTERNALS__ = {
    invoke: async (cmd, args) => {
      calls.push({ cmd, args })
      return []
    },
  }
  try {
    const { api } = await import('../src/api.js')
    await api.seriesVolumes('s1')
    await api.seriesVolumes('s1', true)
    await api.objects('测试', false, { author: ['A'], series: ['S1'] })
    check('seriesVolumes default calls get_series_volumes', calls[0]?.cmd === 'get_series_volumes')
    check('seriesVolumes default passes sid and include_r18=false',
      calls[0]?.args?.sid === 's1' && calls[0]?.args?.include_r18 === false)
    check('seriesVolumes(true) passes sid and include_r18=true',
      calls[1]?.args?.sid === 's1' && calls[1]?.args?.include_r18 === true)
    check('objects passes filters as structured object (no JSON.stringify)',
      calls[2]?.cmd === 'get_objects'
      && calls[2]?.args?.q === '测试'
      && calls[2]?.args?.includeR18 === false
      && typeof calls[2]?.args?.filters === 'object'
      && calls[2]?.args?.filters?.author?.[0] === 'A')
  } finally {
    if (prevTauri === undefined) delete globalThis.__TAURI_INTERNALS__
    else globalThis.__TAURI_INTERNALS__ = prevTauri
    if (prevWin === undefined) delete globalThis.window
    else globalThis.window = prevWin
  }
}

console.log(`${passed} passed, ${failed} failed`)
if (failed) process.exit(1)
console.log('ALL PASS')
